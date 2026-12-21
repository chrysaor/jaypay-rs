# Message guarantees

The services send messages with two different guarantees. This page says which message has which, what a loss costs, what the receiver does about copies, and which table holds the truth. The services and their tables are in [services.md](services.md).

| Message | Sent by | Guarantee | Where it waits | What a loss costs | What the receiver does about copies | The truth |
| --- | --- | --- | --- | --- | --- | --- |
| A step of the top-up saga, an HTTP call to membership-service or banking-service | money-service | At least once. A call that fails or gets no answer is sent again after 1 second, doubling up to 60 seconds, until the service answers | `outlast_outbox`, written in the transaction that moves the saga | Nothing is lost. A row stays until its call is answered | banking-service charges and refunds once for a request id, and the answer moves the saga once, however many instances got it | `outlast_saga`, `wallet_change` and the ledger of money-service |
| `jaypay.wallet.recharged`, one record for each credited top-up | money-service | At least once | The event `wallet-charged-from-bank` in `outlast_event`, written in the transaction that adds the amount. Four parts of a reader, each with a position and a lease in `outlast_projection`, send the events of their members on in order, decision [0125](decisions/archive/0.17.0/0126-the-notice-of-a-top-up-is-read-from-the-events-of-its-wallet-by-four-parts.md). A notice of the release before, or one that was set aside and is sent again, goes through `outlast_outbox` | Nothing is lost. A record can reach the topic twice, with the same `messageId` | money-query-service records the `messageId` in `outlast_inbox` in the transaction that counts the top-up, so a copy is counted once. A record it does not take is parked in `kafka_parked_record`, see [Parked records](flow-states.md#parked-records) | `wallet_change` and the ledger of money-service |
| A deadline or a wait of the saga | money-service | At least once, by any instance, once it is due. A deadline that fails is run again after 1 second, doubling up to 30 seconds, 10 times. Then it is marked failed and runs when a person runs it again | `outlast_deadline` | Nothing is lost. It runs after every instance restarted | The writes of its handler and the end of the deadline commit together, so they happen once. A call to another service can happen more than once and must be idempotent | `outlast_saga` |
| `jaypay.flow.events`, one record for each step of a flow | money-service, remittance-service, payment-service | Best effort | A queue of 1024 steps in the memory of the process | A step is missing on the Event flow page. No money moves or stops for it | event-flow-service stores a step once. A record it does not take is parked in `kafka_parked_record` | The state tables of each service and the ledger |

## The Event flow page is no audit record

A service drops a flow step instead of waiting for Kafka, so that a Kafka outage never stops or changes the money. A step is dropped when the queue is full, when Kafka does not take the record within 2 seconds, and when the process stops with steps in the queue. The Event flow page of the admin console therefore shows what arrived, not what happened. What happened is in the tables of the last column.

A record that says who did what and why, such as an action of an operator, must not be a flow step. It is written in the transaction of the action it records.

## Dropped flow steps are counted

Each service that sends flow steps counts the steps it dropped in `flow_steps_dropped_total`, labelled `reason`.

| `reason` | When |
| --- | --- |
| `queue_full` | 1024 steps already wait for Kafka |
| `kafka` | Kafka did not take the record |
| `sender_stopped` | The task that sends the steps has ended |

The alert `FlowStepsDropped` fires for 10 minutes after a drop. Each drop also logs a `WARN` with the reason, the step and the flow id. A step that was in the queue when the process stopped is not counted, because the counter stops with the process.

## A message that comes again

At least once means a receiver can get the same message twice, minutes or months apart. This table says, for each receiver, what makes a message a repeat, what refuses it, and for how long.

| Receiver | What it receives | A repeat is | What refuses it | For how long | Moves money |
| --- | --- | --- | --- | --- | --- |
| banking-service | A charge, a refund or a transfer, over HTTP from money-service, remittance-service and payment-service | The same `request_id` | The primary key of `bank_transfer`. The stored answer is given again | Always. No row is deleted | Yes |
| money-service, a change of a balance | A credit, a debit or a refund, over HTTP | The same `request_id` | The primary key of `wallet_change` | Always. No row is deleted | Yes |
| money-service, the top-up saga | An answer of membership-service or banking-service | The same message id | `outlast_inbox` of the saga while the saga is kept, then `wallet_change`, which answers the first result and changes no balance | The inbox 30 days after the saga ended. `wallet_change` always | Yes |
| remittance-service | A request for a remittance | The same `request_id` | The unique key of `remittance`. Each move of it has a request id of its own at money-service and banking-service | Always | Yes |
| payment-service | A request for a payment, a refund | The same request id, the same order number of the merchant, the same idempotency key of the merchant | The unique keys of `payment` and of the refunds | Always | Yes |
| money-query-service | `jaypay.wallet.recharged` | The same `messageId` | `outlast_inbox`, in the transaction that counts the top-up. A top-up that waited for an address or was closed is refused by its row in `recharge_waiting_for_address`, which stays | 30 days, `KEEP_HANDLED_RECHARGES`. The broker keeps a record 7 days, `KAFKA_LOG_RETENTION_HOURS` | No. A total for reading |
| wallet-service | `jaypay.ledger.entries` | The same event id | `outlast_inbox` under `ledger-entries`, in the transaction that moves the top-up, and the stage of the saga in `outlast_saga`, which takes a fact only while it waits for that step and is moved by the answer of the ledger or the fact, whichever comes first | The inbox 30 days, `KEEP_TAKEN_ENTRIES`. The stage as long as the saga is kept | No. It moves the saga of a top-up, and the ledger has already moved the money |
| event-flow-service | `jaypay.flow.events` | The same flow and step | The unique key of `flow_step` | Until the flow is deleted, 30 days after its newest step | No. A copy for reading |

Every receiver that moves money refuses a repeat by a key of its own tables that is never deleted, so a repeat at any age moves nothing. `the_rows_of_a_recharge_that_ended_long_ago_are_deleted_and_its_repeat_is_not_charged_again` in the tests of money-service holds this for the one that also forgets rows.

money-query-service is the only receiver whose only guard is an inbox that forgets. A top-up that came again after 30 days would be counted twice, which a test of the service shows. It cannot come from Kafka, because the broker drops a record after 7 days, and `make verify` fails when a broker of `infra/docker/compose.yaml` or of `deploy/envs/` names no retention or one that is not shorter than the kept period. Two ways around the broker remain, and both take a person:

- A parked record that was counted before it was parked, and that is processed again more than 30 days later, is counted twice.
- A record that is written to the topic again by hand.

A step that comes again after its flow was deleted makes a flow of that one step, which is deleted 30 days later.

## An answer that is lost

A command to money-service can be committed and its answer lost, when the process or the network dies between the commit and the answer. The caller then does not know whether money moved. It asks [`GET /ledger/commands/{scope}/{businessId}`](api-contract.md#get-ledgercommandsscopebusinessid) for the recorded result, and when no record is there it sends the same command again under the same identity, which settles it and moves nothing twice. `a_caller_that_lost_the_answer_after_the_commit_asks_by_the_identity_and_gets_the_posted_result` in the tests of money-service holds this.

## The facts of the ledger

Each entry the ledger posts writes its fact to `outlast_outbox` and the id of the event to `ledger_fact` in the transaction that posts it, decision [0143](decisions/archive/0.19.0/0143-each-posted-entry-of-the-ledger-is-told-as-one-fact-through-the-outbox.md). A command is posted and answered while Kafka is down, and its fact is sent once Kafka is back. A fact can arrive twice with the same id, and `ledger_fact` keeps the id after the outbox row is deleted, for the check of decision 0116. `commands_are_posted_and_answered_while_kafka_is_unreachable_and_their_facts_arrive_once_it_is_back` in the tests of money-service holds this. `postedAt` is when the transaction of the entry began and does not order the facts. An entry that an instance of the previous release posts during a rollout has no fact.

## Choosing a guarantee for a new message

A message goes through `outlast_outbox` when its loss changes money, a balance, a right, or what another service does next. A message is best effort when it only shows what happened and the tables it describes can show it again.

## When a guaranteed message does not get through

At least once means that a message is tried until it is delivered, not that it is delivered soon. The alerts below say when one waits or when the recovery stopped. `GET /money/late-work/messages` and `GET /money/late-work/deadlines`, which the Reviews page of the admin console shows, list the messages published, except the facts of the ledger, and the deadlines first due more than a minute ago, the oldest first and 50 to a page, with the top-up, the kind, the attempts, the last error and the time since when.

| Alert | Fires while |
| --- | --- |
| `OutboxMessageWaits` | The oldest message in `outlast_outbox` was published more than 5 minutes ago |
| `DeadlineOverdue` | A deadline that can still run was first due more than 5 minutes ago: no worker ran it, or it keeps failing. A retry does not reset the time |
| `WalletRechargedSetAside` | A `wallet-recharged` message was set aside more than an hour ago and not sent again |
| `DeadlineFailed` | A deadline of a top-up failed 10 times and does not run by itself. Its top-up is on the Reviews page with the state `DEADLINE_FAILED`, and an operator runs the deadline again there once the cause in its last error is gone, see decision [0061](decisions/archive/0.14.0/0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md) |
| `WorkerPanicked` | A dispatcher, the deadline worker or a periodic round of money-service panicked in the last 10 minutes. The worker went on, and what it worked on is tried again |
| `RechargeRollbackUnconfirmed` | A top-up has a rollback the bank has not confirmed, while the saga still asks the bank and after it stopped |
| `RechargeHeldInSuspense` | The amount of such a top-up has been in `RECHARGE_SUSPENSE` for more than an hour |
| `RechargeNeedsReview` | The bank was asked for the last time, or refused the refund, and a person has to settle the top-up |
| `RemittanceSweepGaveUp`, `PaymentSweepGaveUp` | An unfinished remittance or payment used the 5 attempts of the sweep |
| `MemberAccountNotSettled` | A member whose sign-up stopped before Keycloak confirmed the account was checked 5 times without an answer |
