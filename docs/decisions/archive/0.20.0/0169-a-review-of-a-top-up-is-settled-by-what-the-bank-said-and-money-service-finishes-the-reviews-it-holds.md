# 0169. A review of a top-up is settled by what the bank said, and money-service finishes the reviews it holds

## Release

0.20.0

## Status

accepted

## Context

Decision [0147](../0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md) says that the top-ups money-service still holds after the drain are moved to wallet-service, and decision [0168](0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md) left that move, with the reviews, to the second pull request of the handover.

A first version of that pull request moved a top-up in review from money-service to wallet-service while it could still change: a route to move it, a record of the move in both services, the history of its asks carried over, and a refusal of actions during the move. A review from outside the repository, which the owner asked for, read that version and found three faults that could move money twice or settle a top-up on a wrong reading:

- A 4xx of banking-service was read as the refusal of the bank. A 401, 403, 409 or 429 of a route, or a body that cannot be read, says nothing about what the bank did.
- What a review may do was decided in several places, from the last row of the audit, and each path, the direct one, the approved one, the recovery of the saga and the retry, read it its own way.
- A lease or a mark that keeps two workers apart was read as evidence that no refund was on its way.

The owner decided to follow the recommendations of that review, to write the pull request again where needed, and to keep the number of states small, because money moves here.

## Options

- The reviews money-service holds: move each to wallet-service while it is open; leave each with money-service until it is settled, and move nothing.
- Where the rule of a review lives: in each service and each path; in one pure function both services call.
- What a row of the audit is: the state of the review; evidence that is only added to.
- How money-service stops starting top-ups: the environment of each instance; one row in its database that is closed once.
- The time in which both services take top-ups: close it, by cutting new top-ups for a while or by sending the routes back; support it, with the ledger deciding who holds a `requestId`.
- A top-up whose evidence conflicts: an endpoint that forces a result; no endpoint, and an incident.
- A top-up of wallet-service that an earlier build of develop marked as in review at money-service: a migration that clears the marks; queries of money-service that leave out what wallet-service opened, and a condition on the rollout.
- Money the bank moved for a `requestId` both services took with different amounts: an action that settles it; an alert and a read for a person, and no action.

## Decision

- No top-up in review is moved. money-service settles the reviews of the top-ups it started, to the end, and wallet-service settles the reviews of the top-ups it opened on the ledger. The sixth step of [#572](https://github.com/chrysaor/jaypay-rs/issues/572) may remove the saga of money-service once money-service has nothing left to do: no saga that runs, no review, no message or deadline that waits, no approval that waits, and `top_up_admission` closed. This changes the sentence of decision 0147 that the top-ups left after the drain are moved, for the reasons of the review above.
- One top-up has one owner of its money. The ledger says who: a top-up wallet-service opened is in `ledger_top_up_opened`, and any other is of money-service. The service that is not the owner allows no action on it, no credit, no refund, no resolution and no approved action: the ledger refuses the steps of wallet-service on a top-up of money-service with `TOP_UP_OPENED_ELSEWHERE`, and money-service refuses a resolution or an ask about a top-up of wallet-service with `TOP_UP_OWNED_ELSEWHERE`.
- What a review may do is decided by one pure crate, `jaypay-top-up-review`, which holds types and rules and no database, no HTTP and no clock. It reads every answer kept about the refund as one of `NeverRequested`, `Unknown`, `TerminalNoRefund`, `RollbackCompleted` and `Conflict`. An answer that the refund finished is never taken back by a later answer. A value the crate does not know reads as `Unknown`. A `REFUSED` row money-service kept before it kept what the bank answered stays as it is and reads as `Unknown`, because it does not record an answer of the bank. `Unknown` allows no resolution, neither as charged nor as refunded, and is left only by an answer of the bank under the refund id of the top-up.
- A resolution as charged needs five things, in the same function for every path: the bank confirms that the charge moved, with the amount of the top-up; the refund ended without moving money, or was never requested; no other action on the top-up is unfinished; the top-up is owned here, is in review, and has the approval it needs; and the ledger holds the amount. They are read again in the transaction that settles the top-up, after the answer of the bank, on the direct path and on the approved one.
- A lease, a mark and the last row of the audit are not evidence. An ask keeps a row that says a refund is requested before it calls the bank, and keeps the answer after it, also when the review was settled meanwhile. A row is never changed. An ask whose instance died leaves the outcome `Unknown`, and the next ask sends the same refund id, which the bank takes once. No transaction is open while the bank is called.
- Only the answers banking-service gives as a result are read as the bank's. A rollback is refused by the bank only when banking-service answers 200 with the refund id of the top-up and `REFUSED`. A charge is refused only by a 200 that says so, or by one of the four rejections banking-service makes before it takes a transfer. Every other 4xx, a body that cannot be read, another id and a value that is not known are no answer.
- money-service stops starting top-ups in its database, not in its environment. `MONEY_TOP_UPS_CLOSED` closes the one row of `top_up_admission` when an instance starts, a new top-up reads that row `FOR SHARE` in the transaction that claims its `requestId`, and nothing opens the row again. A `requestId` money-service already holds is still answered and finished by it. The closing is done when its statement commits, and it is not taken back by a rollback of the deployment.
- The time in which both services take top-ups is supported on purpose. The routes of the gateway are not sent back, and new top-ups are not cut for a while. What must hold is that one top-up has one owner, not that one service takes every top-up. It rests on three things, which the tests of this pull request check with the number of charges at the bank, of credits on the ledger and of refunds: the ledger gives a `requestId` to one service in one transaction; both services charge the bank under the same id `recharge-<requestId>`, which banking-service sends once, also when both ask at once, when an answer is lost and when a request is sent again, and which it refuses with `REQUEST_ID_REUSED` for another amount or account; and the service that does not hold the `requestId` ends its top-up without a refund.
- That time ends in an environment when `top_up_admission` is closed. It is closed only once every instance of money-service runs a release that reads the row, and once the gateway sends the top-ups to wallet-service, see the [runbook](../../../runbooks/wallet-top-ups.md#the-handover).
- A top-up about whose refund the bank said both finished and refused is settled by no action and forced by no endpoint. Both resolutions and the ask are refused, the rows stay, and the runbook treats it as an incident. Each service counts them in a gauge with a critical alert and shows the rows on a route that only reads, `GET /money/reviews/{requestId}` and `GET /wallet/reviews/{requestId}`.
- wallet-service settles its reviews with the same crate. `top_up_review_action` holds what was done and what the bank answered: the code only adds rows, no trigger guards it, and a test holds that no statement of the service updates or deletes it. `top_up_review_pending` holds one row for a top-up while an action on it began and has not ended, with a lease of 5 minutes. While the lease holds, every action is refused. After it, only the same action takes the row and finishes what the first began, another is refused, and the instance that lost the lease changes nothing. The row is not evidence: what was asked and answered is in `top_up_review_action`.
- The sixth step reads what money-service has left from one statement, the `drain` of `GET /money/old-top-ups`: the sagas that run, the reviews, the messages, the deadlines and the approvals of the top-ups it started, and whether it starts top-ups. The copy of wallet-service is finished only by a round that reads it as drained, so it does not finish against a money-service that does not send it.
- wallet-service compares the top-ups it keeps with the ones it opened on the ledger and with the ones money-service started, every hour, once more after the copy finished, and when a person asks, one instance at a time. It keeps each comparison and each difference, changes nothing, and alerts on a difference and on a comparison that is two hours old.
- An earlier build of develop marked a top-up of wallet-service whose refused charge moved as in review at money-service. No migration clears the marks. The list, the gauges and the drain of money-service leave out every top-up in `ledger_top_up_opened`, and its actions refuse a marked one with `TOP_UP_OWNED_ELSEWHERE`. An environment that ran such a build is rolled out only once no top-up of wallet-service carries the mark, and no instance of this release runs next to one of that build, see the [runbook](../../../runbooks/wallet-top-ups.md#the-handover).
- Money the bank moved for a `requestId` that both services took with different amounts, and that the ledger keeps for neither with that amount, is found and not settled: wallet-service counts the top-ups the ledger refused whose charge moved and that neither service keeps with the amount that moved, alerts on them as critical, and shows each on `GET /wallet/reviews/{requestId}`. No action settles it, and the runbook says what a person does.
- No endpoint settles a review on the evidence of a person where the bank gives none. When that is needed, it gets an endpoint of its own with its own record, and not an exception in this decision.

## What we gave up

- A top-up in review stays where it started, so staff settle the reviews of money-service there until the last is closed, and the sixth step waits for them.
- A review whose refund the bank never answers for good stays open. Before, a person could settle it as charged or as refunded on a reference alone.
- A `REFUSED` row from before settles nothing, so each such top-up needs one more ask of the bank.
- In the time both services take top-ups, the service that loses a `requestId` on the ledger leaves a top-up that is `LEDGER_REFUSED` for a person. When the two requests name another amount or account, the bank takes the first, and the money it moved stays credited to nobody until a person settles it outside JayPay: `WalletTopUpMovedWithoutAnOwner` fires and nothing in JayPay moves it, see [limitations.md](../../../limitations.md#wallet-service).
- After `top_up_admission` is closed, money-service cannot start top-ups again without a change of the database by hand, and a release before 0.20.0 must not run on it.
- A conflict waits for a person outside JayPay, with the amount in `RECHARGE_SUSPENSE`.
- A resolution as charged asks banking-service once more, and is refused while banking-service does not answer.
- An action on a review of wallet-service that its instance did not finish blocks every other action on that top-up until the same action is sent again.
- The copy of the old top-ups does not finish while money-service runs a release that sends no `drain`.
- An environment that ran a build of develop from before this release is checked by hand before the rollout.

## When to decide again

When a top-up stays in review because the bank gives no final answer and a person holds evidence: that is the endpoint this decision leaves out. When money the bank moved stays without an owner more than once: that is the action this decision leaves out. When the sixth step removes the saga of money-service: `top_up_admission`, `MONEY_TOP_UPS_CLOSED` and the review routes of money-service go with it.

## Links

- [#572](https://github.com/chrysaor/jaypay-rs/issues/572)
- Decision [0147](../0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md)
- Decision [0168](0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md)
- [Runbook of the top-ups of wallet-service](../../../runbooks/wallet-top-ups.md)
