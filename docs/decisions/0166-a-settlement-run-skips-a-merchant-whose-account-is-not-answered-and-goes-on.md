# 0166. A settlement run skips a merchant whose account is not answered and goes on

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

A run of settlement reads the account of each merchant from `GET /banking/account/{membershipId}`, once per merchant, in the order of the payments. [#547](https://github.com/chrysaor/jaypay-rs/issues/547) found a payment of a merchant with a bank account `PAID` for eight minutes on a stack with weeks of data, and the logs were gone. Reading the run for what keeps such a payment back found three paths in the account lookup and the start of a payout:

- payment-service read every answer that was not a success as no account: a 500 or a 503 of banking-service, whose database failed or gave no connection in time, held the payment as `NO_BANK_ACCOUNT` and logged that the merchant has no bank account.
- A lookup banking-service did not answer, or answered with a body that is not JSON, ended the run there. The payments are read in the order of their number, so a merchant whose payments came first, such as the merchant without an account whose 300 payments came first on that stack, kept every merchant after it from being paid.
- The start of a payout waits for the lock of the payouts of its merchant for at most `lock_timeout`, one second. When another run held it longer, the store failed and the run ended there too, and `settle_once` logged nothing about the end of the run.

`tests/settlement.rs` brings each of them about.

## Options

1. Read only 404 as no account, skip a merchant whose account is not answered for this run and go on with the next merchant, and leave a payment whose merchant another run is starting a payout for to the next run.
2. Read only 404 as no account and keep ending the run at a lookup that is not answered.
3. Keep the run as it was and only log and count it.

2 turns each 500 and 503 into the end of the run, which makes the second path more frequent. 3 keeps a merchant with an account held as without one.

## Decision

- Only 404 `BANK_ACCOUNT_NOT_FOUND`, or a success without an account number, means no account and holds the payment as `NO_BANK_ACCOUNT`.
- A success with no body, any other answer, no answer and a body that is not JSON are no answer: no payment of that merchant is paid out or held in this run, the run logs a `WARN` that names the merchant and goes on with the next merchant, and the next run asks again.
- The lookups banking-service does not answer, by an error, a body that cannot be read, a failed connection or a timeout, take at most 30 seconds of one run together. Once they took that long, the run asks about no other account, logs a `WARN` for each merchant it did not ask about and pays none of them, and the next run asks again. The lookup that crosses the 30 seconds still runs to its end, so a banking-service that hangs or answers errors slowly holds a run for 30 seconds and one more request timeout at most, not 10 seconds for every merchant. Lookups that are answered do not count, however many merchants a run asks about, and a few merchants whose lookups fail fast do not stop the merchants after them. The time is counted on a monotonic clock around each lookup.
- The start of a payout takes the lock of the payouts of its merchant with `pg_try_advisory_xact_lock`. When another run holds it, the payment is not paid out in this run and the run goes on.
- `settle_paid_payments` answers how the run ended, `settle_once` counts it in `jaypay_settlement_runs_total` by `outcome` and logs an `ERROR` when the store ended the run.

## What we gave up

- When banking-service does not answer at all, a run waits 30 to 40 seconds on its lookups instead of stopping at the first. A run takes longer while banking-service is down, and pays nothing more for it.
- A run has no bound on lookups that are answered. A banking-service that answers each lookup slowly makes a run take that time for every merchant with a payment to pay, as before #547, and no other run starts meanwhile. Each answered lookup leads to the payout or the hold of its merchant, so such a run moves on, and a bound would leave the merchants after it unpaid while banking-service still answers. `http_client_requests_seconds` of payment-service for `GET /banking/account/{membershipId}` shows it, and `jaypay_settlement_runs_total` stops counting runs meanwhile.
- A payout attempt of a merchant the run did not ask about is not inquired about in that run, because its inquiry goes through the account. Before, a lookup that was not answered ended the run, and no attempt after it was inquired about either.

## When to decide again

When the number of merchants with payments to pay in one run makes a run that asks each of them too long while banking-service is down.

## Links

- [#547](https://github.com/chrysaor/jaypay-rs/issues/547)
- [Runbook of the settlement](../runbooks/settlement.md)
