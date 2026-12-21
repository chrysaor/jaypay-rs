# The ledger decides the side of a refund

A refund is recorded before or after the payout of its payment. An environment starts as `LEGACY`: payment-service chooses the side and money-service records it as asked. This page turns an environment to `LEDGER`, once: money-service then decides under the lock of the debit, and payment-service follows its answer. Decision [0177](../decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md) has the reasons.

Nothing here turns back. After the activation the environment is `LEDGER` for good, **no binary of 0.20.x of payment-service or money-service is run in it again**, and a recovery goes forward with a later build.

payment-service is down from the stop to the start, for minutes. Payments, refunds and settlement runs are refused meanwhile. Plan it for a time when that is acceptable.

## Before

1. Every instance of payment-service and money-service, and every job of them, runs 0.21.0 or later with `PAYMENT_REFUND_LINE_BY_LEDGER` false or unset, and no rollout is in progress.
2. `RefundLineUnproven`, `PayoutObligationUnproven`, `RefundNotRecorded`, `RefundHasNoWalletToReceiveIt` and `LedgerNotReconciled` do not fire.
3. `jaypay_refund_line_by_ledger` is 0 on every instance of payment-service. An instance that shows 1 means the environment is `LEDGER` already, and only the variable is left to set.
4. Let the sweep of the refunds conclude what is open. Read the two lists in the database of payment-service until both are empty, or as short as they get:

```sql
SELECT refund_id, payment_id, refund_status, ledger_attempts, line_mode
FROM refund
WHERE refund_status IN ('REQUESTED', 'NO_WALLET_TO_RECEIVE') AND ledger_attempts > 0
  AND line_mode IS DISTINCT FROM 'LEDGER'
ORDER BY refund_id;

SELECT payment_id, payout_quote, payout_owed
FROM payment
WHERE payment_status = 'PAID' AND payout_owed IS NOT NULL AND payout_posted_at IS NULL
  AND NOT EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id)
  AND EXISTS (SELECT 1 FROM refund WHERE refund.payment_id = payment.payment_id
                AND refund.after_payout AND refund.ledger_attempts > 0
                AND refund.line_mode IS DISTINCT FROM 'LEDGER'
                AND refund.refund_status IN ('REQUESTED', 'SUCCEEDED', 'NO_WALLET_TO_RECEIVE'))
ORDER BY payment_id;
```

The first lists the refunds that were sent with the side payment-service chose and are not concluded. The second lists the payments that count such a refund after a payout the ledger did not answer as recorded. See [What waits](#what-waits) for each.

## Stop, check, start

1. Stop every instance of payment-service: scale its Deployment to 0 replicas, or `docker compose stop payment-service` in a Compose stack. Wait until no pod or container of it is left.
2. Run the two queries again. Both are empty. When one is not, start payment-service as it was, see [What waits](#what-waits), and come back later.
3. Set `PAYMENT_REFUND_LINE_BY_LEDGER` to `true` in the values of the environment, `deploy/envs/<environment>/service/payment-service.yaml`, or in `infra/docker/.env` for a Compose stack.
4. Start payment-service with every replica on that configuration.

The first instance that starts checks the two lists once more, in the transaction that turns the row, and logs `The ledger decides whether a refund is before or after the payout from now on`. Stopping payment-service is what keeps an instance of an earlier configuration, and a request under way, out of that moment. The row itself is turned under a lock, so two instances that start at once turn it once.

## Check

1. `SELECT mode, activated_at FROM refund_line_authority` in the database of payment-service answers `LEDGER` with the time.
2. `jaypay_refund_line_by_ledger` is 1 and `jaypay_refund_line_activation_waits` is 0 on every instance.
3. Ask for a refund of a paid payment. Its row keeps `line_mode = 'LEDGER'`, and `SELECT by_ledger_since FROM refund_line_authority` in the database of money-service answers a time from then on.
4. Keep the answers of the queries and the log line with the change ticket.

## What waits

When the instance logs `The ledger does not decide the side of a refund yet`, it lists up to 20 refunds and 20 payments, `jaypay_refund_line_activation_waits` counts them, `RefundLineActivationWaits` fires, and the instance goes on as `LEGACY`. Nothing is lost: put right what is listed and start payment-service again, which tries once at each start.

- A refund that is `REQUESTED` with attempts: the sweep asks the ledger again every 30 seconds, on `POST /ledger/refunds` and with the side it was first asked with, and `RefundNotRecorded` fires after 15 minutes. One with `ledger_defect_at` is left by the sweep until the defect is fixed, and staff then asks again from `GET /settlement/refunds?status=REQUESTED`, see [the states of a refund](../flow-states.md#refund).
- A refund that is `NO_WALLET_TO_RECEIVE`: the payer has no wallet. Staff asks again once the payer has one, or closes it with a reason and the evidence, from `GET /settlement/refunds?status=NO_WALLET_TO_RECEIVE`.
- A payment of the second list: its payout started, the ledger did not answer the payout entry as recorded, and a refund counts as one after that payout. The next settlement run asks the ledger for the entry, and the payment leaves the list once the ledger answers it as recorded or a transfer exists. A payment that is held is asked again with `POST /settlement/unpaid-payments/{paymentId}/settle-again`, see [settlement.md](settlement.md).

## Afterwards

- An instance started without the variable still sends by the ledger, and logs a warning that says so. Set the variable anyway, so that the configuration says what runs.
- A refund the ledger decides otherwise than it was asked is counted by `jaypay_refund_lines_asked_otherwise`, see [payout-obligation-unproven.md](payout-obligation-unproven.md#a-refund-recorded-on-the-other-side).
- A refund whose answer does not prove what was recorded keeps `ledger_defect_at` and is neither refused nor given back. Read the entry `refund:<paymentId>:<refundId>` in the ledger before anything else.
- money-service of a release before 0.21.0 answers 404 to `POST /ledger/refund-decisions`. payment-service keeps such a refund `REQUESTED` and asks again. Deploy money-service 0.21.0 or later: it is not put right by going back.
- `POST /ledger/refunds` answers 503 `REFUNDS_DECIDED_BY_THE_LEDGER` once money-service took a request on the other route, also one it refused. A caller that gets it is an instance of an earlier release. Stop that instance.

## A database that was restored

- The database of payment-service from before the activation: `refund_line_authority` is `LEGACY` again while the ledger holds refunds it decided. Do not let payment-service take requests. Start it with the variable set after the two lists are empty. A refund whose row lost its mode and that the ledger already recorded is answered by money-service with 503 on the old route, stays `REQUESTED` and is reported with its entry.
- The database of money-service from before the activation: `by_ledger_since` is empty until the next refund on the route of the ledger. Keep every instance of an earlier release stopped, as above.

## Before the activation

Nothing but a payment-service of an environment that is `LEDGER` calls `POST /ledger/refund-decisions`. Do not send a request to it by hand in an environment that is `LEGACY`: the first request sets `by_ledger_since`, even when the refund is refused, and every refund on `POST /ledger/refunds` then answers 503 until payment-service is turned by this page.

## A local stack

Set `PAYMENT_REFUND_LINE_BY_LEDGER=true` in `infra/docker/.env` and run `docker compose up -d payment-service` from `infra/docker` after `docker compose stop payment-service`. To see `LEGACY` again, start the stack from empty volumes.
