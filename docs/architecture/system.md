# System

Which services there are, where their boundaries are and how a request moves through them. The detail is in the [system reference](../system-reference.md), the [profile of each service](../services.md) and the [states of each flow](../flow-states.md).

## Current Architecture

```mermaid
flowchart LR
  browser[Browser] --> gateway[Gateway]
  merchant[Server of a merchant] --> gateway
  gateway --> keycloak[Keycloak]
  gateway --> flows[payment, remittance, money]
  flows -->|HTTP with a request id| parties[membership, banking]
  flows -->|events| kafka[(Kafka)]
  kafka --> readers[money-query, event-flow]
  flows --> db[(PostgreSQL, one database for each service)]
```

Current. The generated pictures of every call, topic and store are in the [system reference](../system-reference.md).

- **Entry**: one gateway, Envoy Gateway, serves six sites, each on its own port, and forwards `/api/<service>/...` to the services. It checks the token and the role before it forwards. Keycloak signs customers, staff and partners in.
- **Services**: nine Rust services, each with its own PostgreSQL database except money-aggregation-service, which stores nothing.

| Service | Owns |
| --- | --- |
| membership-service | Members and their accounts in Keycloak |
| banking-service | Registered bank accounts and every transfer to the bank, which is a stand-in |
| money-service | Wallets and the double-entry ledger. It has no code of the top-ups it started before the handover, only the record of their retirement until 0.25.0 |
| wallet-service | The top-up saga on its own database: the gateway sends the top-ups of customers to it, it sends their steps to the ledger, it lists them next to the ones money-service started, and staff settle there the ones of its own that wait for a person, [#360](https://github.com/chrysaor/jaypay-rs/issues/360) |
| remittance-service | Remittances to a member or to a bank account |
| payment-service | Payments, merchants, refunds, settlement and payouts |
| money-aggregation-service | The sum of the wallets at one address, computed on request |
| money-query-service | The total of the top-ups of each address, read from events |
| event-flow-service | The steps of each flow, for the admin console |

- **Calls**: a flow that moves money calls the other services over HTTP, and every call that changes something carries a request id, so a repeat changes nothing. No transaction is open during a call.
- **Events**: Kafka carries what happened to readers that build their own tables. It carries no command.
- **Inside a service**: `domain` ← `application` ← `adapter`. `domain` imports neither of the others, and `application` reaches the outside through its ports.
- **Inside payment-service**: payments, merchants, settlement and the check against the ledger are four boundaries on one database. Each table has one boundary that writes it, and `payment` and `merchant` are owned column by column, decision [0334](../decisions/0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md).
- **Limits of every service**: 64 requests at once, a pool of ten connections, one second for a lock and ten for a statement. A request over a limit is answered with 503 and `Retry-After`.
- **Processes of a service**: wallet-service, remittance-service and payment-service each run their check against the ledger in a second process, the same image started with the command `jobs`, with a pool of two connections and no port for requests. It is no service of its own: it shares the database, the migrations and the identity of its service, and the service answers every request about the check, decision [0267](../decisions/archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). money-service has such a process too, which posts the payments of a payout batch, [0291](../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). The job that pays the merchants runs in payment-service, and a setting moves it to the second process until one place is chosen, [0336](../decisions/0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md). One job is started by a CronJob: every hour a pod of the image of money-query-service runs `forget-handled-recharges` once with one connection and ends, and the service starts that job itself where no CronJob runs, decision [0268](../decisions/archive/0.23.0/0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md).

## Assessment

| Capability | State | Evidence and scope |
| --- | --- | --- |
| The documents name the calls, topics and stores the code has | Verified | The `docs` step of `make verify` draws the pictures from Compose, the call list and the code, and fails on a difference |
| A request that is sent again moves money once | Verified | `tests/repeated_requests.rs` of money-service, `tests/first_request.rs` of remittance-service and payment-service, see [testing](../testing.md) |
| A process that dies between two writes or around a call ends its flow as it would have | Verified | `tests/failpoints.rs` of four services, at the fail points [testing](../testing.md) lists |
| A service refuses work over its limit instead of holding it | Verified | The measurement of 2026-12-11 in [load](../load.md): one instance of each service on Compose |
| Several instances of a service run at once | Implemented | Leases, advisory locks and `SKIP LOCKED` in the code, and tests that run workers at once. Every load measurement used one instance |
| The direction of the dependencies inside a service | Implemented | No check of the gate holds it. [#506](https://github.com/chrysaor/jaypay-rs/issues/506) inspects it |
| A caller stops calling a service that fails | Planned | [#220](https://github.com/chrysaor/jaypay-rs/issues/220) |
| A stop of the payouts holds where the payout is written and where it is sent | Verified | money-service decides. Under a stop it records no new payout, [`recording.rs`](../../backend/services/money-service/tests/payout_batches/recording.rs), and grants no batch, [`grants.rs`](../../backend/services/money-service/tests/payout_batches/grants.rs). A batch whose grant committed before the stop can still leave |
| payment-service holds payments, merchants and settlement in one service | Partial | It works and is large. [#483](https://github.com/chrysaor/jaypay-rs/issues/483) decides what leaves it |
| A boundary of payment-service writes only its own tables and columns | Partial | [`architecture.rs`](../../backend/services/payment-service/tests/architecture.rs) reads every statement of the source that writes, and fails on a new crossing, on a table without an owner and on a statement it cannot read. The statements that still cross are listed there. Reads are not separated |

## Target Architecture

Decided in [0087](../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md): the ledger is the centre. A flow asks the ledger over HTTP with the identity of its command, the ledger answers the same result to the same command, and it publishes each posting as a fact that independent readers follow. It is the centre of [the target we build toward](README.md#the-target-we-build-toward).

- money-service becomes the ledger service. The top-up saga has moved to wallet-service, [#360](https://github.com/chrysaor/jaypay-rs/issues/360).
- One function of the service is the only writer of the ledger and takes only an entry that was checked, [#357](https://github.com/chrysaor/jaypay-rs/issues/357).
- A hold sets money aside before it is captured or released, [#358](https://github.com/chrysaor/jaypay-rs/issues/358).
- money-service permits a payout at its entry in the ledger and again at the permission to send, banking-service sends only on that permission, and a payout the bank did not answer for is not sent again, [0172](../decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md).
- Proposed, not decided: what leaves payment-service, [#483](https://github.com/chrysaor/jaypay-rs/issues/483), and one reporting service in place of the two read services, [#25](https://github.com/chrysaor/jaypay-rs/issues/25).

## Architecture Evolution

| Release | Change | Record |
| --- | --- | --- |
| 0.10.0 | Every service runs from the Rust images, without Axon Server or DynamoDB Local | [0015](../decisions/archive/0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md) |
| 0.10.0 | The steps of a saga call other services over HTTP | [0010](../decisions/archive/0.10.0/0010-saga-steps-call-other-services-over-http.md) |
| 0.14.0 | A merchant takes a payment through a checkout session and an API key | [0044](../decisions/archive/0.14.0/0044-a-merchant-takes-a-payment-through-a-checkout-session.md) |
| 0.15.0 | Settlement runs on a site of its own | [0075](../decisions/archive/0.15.0/0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md) |
| 0.16.0 | money-service becomes the ledger, and the journal is the authority | [0087](../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) |
| 0.17.0 | A service works on 64 requests at once and refuses the rest | [0125](../decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md) |
| 0.24.0 (unreleased) | Each table of payment-service has one boundary that writes it | [0334](../decisions/0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md) |
| 0.24.0 (unreleased) | A setting says which process of payment-service pays the merchants, until both places are measured | [0336](../decisions/0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md) |

## Next Steps

- [#357](https://github.com/chrysaor/jaypay-rs/issues/357), [#358](https://github.com/chrysaor/jaypay-rs/issues/358), [#359](https://github.com/chrysaor/jaypay-rs/issues/359) and [#360](https://github.com/chrysaor/jaypay-rs/issues/360): the steps to the ledger service.
- [#275](https://github.com/chrysaor/jaypay-rs/issues/275): payments, remittances and bank transfers run on the same library as the top-up saga.
- [#220](https://github.com/chrysaor/jaypay-rs/issues/220): a circuit breaker and a limit on the calls in flight.
- [#506](https://github.com/chrysaor/jaypay-rs/issues/506): the refactoring of 0.19.0, which also checks the layers of each service.
- [#728](https://github.com/chrysaor/jaypay-rs/issues/728), [#729](https://github.com/chrysaor/jaypay-rs/issues/729) and [#730](https://github.com/chrysaor/jaypay-rs/issues/730) in 0.21.0, then [#731](https://github.com/chrysaor/jaypay-rs/issues/731) to [#735](https://github.com/chrysaor/jaypay-rs/issues/735) in 0.22.0: the settlement gate of decision 0172.
- [#483](https://github.com/chrysaor/jaypay-rs/issues/483): the decision on payment-service.
