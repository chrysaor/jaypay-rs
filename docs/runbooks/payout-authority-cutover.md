# Handover of the payout authority

The stops of the payouts moved from payment-service to money-service with 0.21.0, once in each environment, decision [0175](../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). This release holds no request of that handover. It is done with 0.21.0, by [the page of 0.21.0](https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md), before the upgrade to 0.22.0.

Read this page before that upgrade, or when payment-service ended with `NOT_HANDED_OVER` or `HANDOVER_NOT_ENDED`, decision [0211](../decisions/archive/0.22.0/0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md).

## Does this environment need it

In the database of payment-service:

```sql
SELECT state,
       EXISTS (SELECT 1 FROM payout_stop) OR EXISTS (SELECT 1 FROM payout_effect_permit)
         OR EXISTS (SELECT 1 FROM payout_authority_change) OR EXISTS (SELECT 1 FROM payout) AS decided_a_payout
FROM payout_authority;
```

| `state` | `decided_a_payout` | What to do |
| --- | --- | --- |
| `MONEY` | any | Nothing. Upgrade |
| `LEGACY` | false | Nothing when the database of money-service is new too: payment-service adopts its control by itself, see [the payout control](payout-control-incarnation.md#a-database-of-payment-service-that-adopted-nothing) for a money-service that was used before |
| `LEGACY` | true | Hand it over with 0.21.0. This release ends with `NOT_HANDED_OVER` |
| `CUTOVER` | any | A handover is paused and no new payout starts. End it with 0.21.0. This release ends with `HANDOVER_NOT_ENDED` |

## Hand it over with 0.21.0

1. A refused start changed nothing of the authority, and 0.21.0 runs on the schema of this release. Put every instance of payment-service and money-service, the gateway and the alerts back to 0.21.0. The gateway of this release does not route the requests of the handover, and an instance of this release answers them 404.
2. Read `GET /ledger/payout-control` on money-service. When `enforcedSince` is set and `activation` is null, the database of money-service was new with 0.22.0 and every activation is refused with 409 `ACTIVATED_FOR_ANOTHER_HANDOVER`. Do not pause, because no request ends that pause, see [limitations](../limitations.md#payment-service).
3. Follow [the page of 0.21.0](https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md) to its end, until `GET /settlement/payout-authority` answers `MONEY`.
4. Upgrade again. Nothing turns the authority back.

## A local stack

A stack made with this release starts as `MONEY` and needs no handover. When payment-service ends with one of the two states, the volumes are from before. To keep their data, run the stack at the tag `v0.21.0`, run its command `payout-handover` there, and come back. `make seed` empties the databases instead.
