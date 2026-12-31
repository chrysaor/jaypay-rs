# 0324. The value files switch the payouts by batch on

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The payouts by batch were built behind nine switches that every value file left off: `MONEY_PAYOUT_DISPATCH_GRANTS` and `PAYOUT_DECIDING_ROUNDS` of money-service, `BANKING_PAYOUT_ACCOUNTS`, `BANKING_PREPARE_PAYOUTS`, `BANKING_SIMULATE_PAYOUTS` and `BANKING_DELIVER_PAYOUT_EVIDENCE` of banking-service, `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS` and `PAYMENT_PREPARE_PAYOUTS` of payment-service and `REMITTANCE_TRANSFER_PROOFS` of remittance-service. The owner decided that 0.23.0 ends the cutover of the payout sender ([#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)) and deletes the old sender, and that an environment on 0.23.0 does not go back to it, [0320](0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md). The two things that held the values back are done: the default Compose stack proves the names of its services, [0321](0321-the-default-compose-stack-proves-service-identity.md), and the rehearsal walks the whole cutover on a stack with two instances.

The switches cannot be half on. banking-service with preparation on asks remittance-service for the proof of every transfer of a member, payment-service with preparation on starts no payout of one payment, and the routes of all of them take a caller by its token alone.

## Options

- Leave the values off until the old sender is deleted, and turn the batches on in the same change that deletes it. The deletion would then be the first time the stack of `make up`, the smoke test and the traffic run on the batches.
- Turn them on in `infra/docker/compose.yaml` only. `make verify STEPS=charts` compares the keys of Compose with `deploy/envs/local`, and a cluster would go on paying each payment by itself with a sender that is about to be deleted.
- Turn all nine on in Compose and in `deploy/envs/local`, `dev` and `prod`, and let the smoke test, the traffic and the rehearsal run on that.

## Decision

The third.

- All nine are `true` in the four places. `scripts/verify/payout_switches.py`, part of `make verify STEPS=charts`, fails on a file that sets one of them for a service whose name is only declared, and on a set that leaves out one another needs.
- `prod` sets `BANKING_SIMULATE_PAYOUTS` as well. banking-service has one bank, the simulated one, and a granted batch has no other sender: with preparation on and simulation off a batch takes its grant and is sent nowhere. The value says where a batch goes, and it is the first one to change when a real bank is connected. Until then no environment of this repository moves real money.
- A new database starts held. banking-service designates no payout account before the old sender is closed, so a merchant waits for its account and every paid payment stays `PAID`. The smoke test and the seed ask for no closure and approve no limit. The hold ends when the check of the closure is deleted together with the old sender, and the limits stay at 0 after that until two people approve them.
- An environment that holds payments takes the values only under the stop of every payout and with the closure, the handovers and the seed, [the runbook](https://github.com/chrysaor/jaypay-rs/blob/1ceeb1e299e4f437cca88adb03437e3cadacbb28/docs/runbooks/payout-sender-cutover.md#where-the-switches-are-on). On a Compose stack with one instance of each service the values were also rolled out without the stop, on purpose: no transfer left, no payment was paid twice, and what was open stayed open. Setting the values back before the closure turned the old sender on again, and it paid what had waited once.
- The rehearsal writes every switch as `false` into its overlay and switches each on at its step. `SWITCHES` of `scripts/stack/rehearsal/stack.py` names them, a test compares the list with what `compose.yaml` sets, and the stack refuses to switch on one it did not start without.
- `make smoke` checks what a new stack does: the payment stays `PAID`, `switchedOn` and `paysByBatch` are true, the merchant waits for its payout account, the payment has no settlement flow, and a direct transfer to a bank is refused with 403. `make traffic` takes a paid payment out of its leftovers only when its payout day has not come or its merchant waits for its payout account, counts those by reason, and fails on any other.

## What we gave up

- A local stack no longer shows a merchant being paid. Only the rehearsal does, on a database it makes and deletes.
- `PaidPaymentNotPaidOut` fires on every stack that is older than a banking day and stays until the cutover was done there. The alert is true and was not changed, and it is one more alert that an operator of a new environment learns to read past.
- The smoke test no longer sends a transfer to a bank by itself, a repeat of it, a reuse of its id and a refused account, and no longer follows a payment to `SETTLED` and its flow. The tests of banking-service hold the first four, `tests/transfers.rs`, `tests/pretend_bank.rs` and `tests/transfer_boundary`. The flow of a batch on a running stack is checked by the rehearsal only.
- The traffic knows the weekdays and not the holidays of the bank, so a run that waits over 09:00 of a holiday reports the payments of the day before as unexplained. Its scenarios that put a fault into the payout of one payment still run and reach nothing, until they are rewritten for the batches or deleted with the old sender.
- The values of `prod` say `SIMULATE`. A reader has to know that it names the only bank there is.

## When to decide again

When a real bank is connected: `BANKING_SIMULATE_PAYOUTS` then decides whether a merchant gets money, and it must not stay a value that every file sets. When the old sender and the check of its closure are deleted, the switches have one value left and are deleted with them.

## Links

- [Issue #1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [Decision 0320](0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md)
- [Decision 0321](0321-the-default-compose-stack-proves-service-identity.md)
- [Where the switches are on](https://github.com/chrysaor/jaypay-rs/blob/1ceeb1e299e4f437cca88adb03437e3cadacbb28/docs/runbooks/payout-sender-cutover.md#where-the-switches-are-on)
- [Paid payments held for a batch](../traffic.md#paid-payments-held-for-a-batch)
