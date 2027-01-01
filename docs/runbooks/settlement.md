# Settlement

payment-service pays each merchant once a banking day with one batch, and since 0.23.0 with nothing else, decision [0323](../decisions/archive/0.23.0/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md). The job `pay-merchants-by-batch` runs every 5 minutes in the instance that holds its lease. [Its steps and states](../flow-states.md#batches-of-the-payouts-in-payment-service) are in the flow states, and how a payment waits before a batch takes it in [Settlement and payout](../flow-states.md#settlement-and-payout).

The run of 0.22.0 that sent one transfer for each payment every 30 seconds, with its twelve steps and the rows of `payout`, is described in [the page of 0.22.0](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/runbooks/settlement.md). Nothing of it runs any more.

What an operator reads when a payment is not paid out:

- The Unpaid payments page of the settlement site, with the reason of each payment, see [the unpaid payments](payout-stop.md#the-unpaid-payments-and-the-actions-on-a-payout). A settlement manager settles again there a payment the ledger refused, which takes its hold away and moves no money.
- The Payout batches page, with each batch and [why a merchant waits](payouts-by-batch.md#why-a-merchant-waits), [how far a merchant is](payouts-by-batch.md#how-far-a-merchant-is) and [the held batches](payouts-by-batch.md#held-batches).
- The job itself, see [the scheduled jobs](scheduled-jobs.md), and [the stop of the payouts](payout-stop.md).
- The payouts the old sender left, which are records in `old_payout`, see [the old payouts before 0.23.0](old-payouts-before-0-23-0.md).

The amounts are whole won. payment-service computes the fee and the payout when it takes the payment, so a batch does no arithmetic and pays out the sum of the stored `payout` of its payments.
