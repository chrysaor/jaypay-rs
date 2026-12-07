# Known limitations

JayPay is a study project and is not safe to run with real money or real users. The limits below are those of the services that the stack runs.

**Customers**

- A top-up through the customer site withdraws from the linked bank account, and that bank is a fake inside banking-service that accepts every transfer except one from or to an account number that ends in `-refused`.
- A customer cannot reset a forgotten password, and the email address of an account is not verified.
- A sign-up finds a member of the same email address that waits for its account by opening the email of every `PENDING` member, because the email is sealed with a fresh nonce and no column can be compared. A sign-up that comes after another one went on with that member goes on again with its own values.
- The gateway admits a customer token without a member id, and only the services refuse it. The sign-in pages count their own 300 requests a minute per address, apart from the API ([chrysaor/JayPay#255](https://github.com/chrysaor/JayPay/issues/255)).
- A service port that is reached directly, not through the gateway, trusts the request without a token ([chrysaor/JayPay#100](https://github.com/chrysaor/JayPay/issues/100)).

**Services trust the machine and the network**

- Compose publishes no service port on the host, so a request without the customer site mark reaches a service only from a container in the Compose network. A service still checks no caller; the Rust version designs that check ([chrysaor/JayPay#325](https://github.com/chrysaor/JayPay/issues/325)).
- Health and metrics answer only on the management port 9080, which no host port publishes, but any container in the Compose network reaches it.

**Staff sign-in**

- Keycloak offers an authenticator app to every staff account but does not require one.
- Disabling a staff account in Keycloak stops its next sign-in at once, but an access token it already holds keeps working for up to 3 minutes.
- The local stack runs Keycloak over plain HTTP.

**Bank and settlement**

- The fake bank in banking-service accepts every account and every transfer to an account number that does not end in `-refused`, and forgets its answers when it restarts. A real bank has to deduplicate a transfer by its request id for a repeated request to stay safe.
- A bank transfer, a bank remittance or a payout that the bank does not answer waits until the same request is sent again or the next settlement run. Nothing retries a remittance in the background.
- A remittance to a bank account whose transfer the bank did not answer cannot be refunded by hand until the bank answers a repeat: banking-service cannot say that the transfer never reaches the bank, and no person can end it ([#256](https://github.com/chrysaor/jaypay-rs/issues/256)).
- A payout the bank refuses keeps its payment unsettled until the merchant registers another account, and the next settlement run then pays it to that account.
- A merchant record that was stored with a fee rate of 10000 basis points before the limit of 1000 keeps it. A payment of such a merchant has a payout of 0, which the ledger does not record, so it stays `PAID` and no list shows it. Set the rate of the merchant to 1000 or less: payments taken after that settle, the ones taken before keep the rate they were taken at.
- The reports of the settlement site read copies that ClickHouse makes of the whole of `payment`, `payout`, `ledger_entry` and `ledger_line` every minute, and nothing copies only what changed. That fits tables of thousands of rows. It stops fitting when a copy takes a large part of the minute or a table nears ten million rows: `SettlementCopySlow` fires once a copy has taken more than 20 seconds for 5 minutes, and the change to make then is change data capture over logical replication, see decision 0088. The number of rows itself is not measured.

**Background tasks**

- Three background tasks still end for good when they panic, and only a restart of the process starts them again. Their panics are not counted in `jaypay_worker_panics_total` ([#277](https://github.com/chrysaor/jaypay-rs/issues/277)):
  - The sender of flow steps in `libs/common/src/flow.rs` owns the queue that the services put steps into, so a new start of it would have no queue. After such a panic `flow_steps_dropped_total` counts every later step as dropped with the reason `sender_stopped`, and `FlowStepsDropped` fires.
  - The task of a Kafka consumer in `libs/common/src/consumer.rs` that connects and starts a reader for each partition. A reader that panics is started again by that task already, which itself only connects and lists the partitions.
  - The run of traffic-generator, a load tool that no environment depends on.

**Local dependencies**

- Vault runs in dev mode: it keeps the key in memory, unsealed, and writes it again from `ENCRYPTION_KEY` at every start, and its root token sits in `infra/docker/.env`.
- Grafana lets anyone on the machine view dashboards and query ClickHouse and Prometheus through them without a login.
- Kafka takes any client on its loopback port without credentials.

[SECURITY.md](../SECURITY.md) explains how to report a vulnerability and lists the CodeQL, Trivy, gitleaks and Dependabot checks and when each one runs. [chrysaor/JayPay#53](https://github.com/chrysaor/JayPay/issues/53) tracks the endpoints and fixes that the two sites still need.
