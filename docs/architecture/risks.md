# Risks

The known limits, what is left open and the issue that closes each. The detail is in [limitations](../limitations.md), the Gaps of [flow states](../flow-states.md#gaps) and of [cluster state](../cluster-state.md#gaps), and the [retrospectives](../retrospectives/README.md).

## Current Architecture

JayPay is not safe to run with real money: the bank is a stand-in inside banking-service, and no bank or card network is connected. The risks below are the ones that would matter first if that changed.

| Risk | What happens | Where it is tracked |
| --- | --- | --- |
| The data volume of PostgreSQL is not copied | Every row and every account is lost with it | [#240](https://github.com/chrysaor/jaypay-rs/issues/240) |
| Records that were published and not read are lost with the volume of Kafka | A read model misses them and nothing says so | [#453](https://github.com/chrysaor/jaypay-rs/issues/453) |
| EKS enforces no NetworkPolicy | A pod reaches a service the policy forbids. The service token still refuses it | [#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| The refusal of a pod that breaks a rule has not run on AWS yet | Until it has, an image without a digest or a root user may start there | [#386](https://github.com/chrysaor/jaypay-rs/issues/386) |
| payment-service and remittance-service reach their memory limit under load | They start again | [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| Payments to one merchant wait for its balance row | 500 a second is not followed | [#488](https://github.com/chrysaor/jaypay-rs/issues/488) |
| Comparisons read a whole table at every run | They slow down as the ledger grows and once stopped the outbox | [#457](https://github.com/chrysaor/jaypay-rs/issues/457), [#465](https://github.com/chrysaor/jaypay-rs/issues/465) |
| Flow steps are best effort | The Event flow page misses steps while Kafka is down. No money depends on it | [#38](https://github.com/chrysaor/jaypay-rs/issues/38) |
| A merchant owes more than it is owed | It waits for new sales, with no action to collect or write off | [#425](https://github.com/chrysaor/jaypay-rs/issues/425) |
| The handover of the payout authority has no way back | A fault after it is fixed forward, and the release before it is not deployed again | [0175](../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) |
| A payout that passed its checks before a stop still reaches the bank | A stop keeps new payouts from starting and recalls none | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| A refund of a payment whose earlier payout the ledger cannot prove waits for a person | The ledger records no side it has to guess, and the payer waits | [0177](../decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md) |
| payment-service holds three concerns | A change of one touches files of several thousand lines | [#483](https://github.com/chrysaor/jaypay-rs/issues/483), [#506](https://github.com/chrysaor/jaypay-rs/issues/506) |
| The release workflow runs only on a release branch | A change of it is first tried at the next release | No issue yet |
| An image of others has an open finding | The daily scan fails | [#479](https://github.com/chrysaor/jaypay-rs/issues/479) |
| One environment and one maintainer | Nothing is tried in a place like production, and nobody is on call | No issue yet |

## Assessment

| Capability | State | Evidence and scope |
| --- | --- | --- |
| The limits of the running services are written down | Implemented | [Limitations](../limitations.md), by audience and by service |
| Every state a flow can stop in is listed with what is missing | Implemented | The Gaps of [flow states](../flow-states.md#gaps) |
| Every volume says what is lost with it | Verified | The `docs` step fails for a volume without a row |
| A bug that passed the gate leaves a record and a test | Implemented | The [retrospectives](../retrospectives/README.md) |
| A risk has a likelihood, an impact and an owner | Not Implemented | The table above orders nothing |
| An accepted finding of a scan expires | Implemented | The exceptions of the image scan carry a date, see [SECURITY](../../SECURITY.md#image-findings) |

## Target Architecture

- Every row of the table above has an issue, and a row leaves when its issue is closed and the view that owns the capability says Verified.
- Proposed, not decided: an order of the risks by likelihood and impact, reviewed at each release.

## Architecture Evolution

This view starts with the release that introduces the eight views. Before it, the limits were kept in [limitations](../limitations.md) and in the two Gaps tables, and their history is in the changelog. Nothing earlier is reconstructed here.

## Next Steps

- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): the data.
- [#202](https://github.com/chrysaor/jaypay-rs/issues/202) and [#386](https://github.com/chrysaor/jaypay-rs/issues/386): the cluster on AWS.
- [#449](https://github.com/chrysaor/jaypay-rs/issues/449), [#488](https://github.com/chrysaor/jaypay-rs/issues/488), [#457](https://github.com/chrysaor/jaypay-rs/issues/457) and [#465](https://github.com/chrysaor/jaypay-rs/issues/465): load.
- [#483](https://github.com/chrysaor/jaypay-rs/issues/483) and [#506](https://github.com/chrysaor/jaypay-rs/issues/506): the size of payment-service.
