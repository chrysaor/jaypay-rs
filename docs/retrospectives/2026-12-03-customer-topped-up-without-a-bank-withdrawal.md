# A customer topped their own wallet up without a bank withdrawal

## What happened

Up to 0.11.0 the gateway routed `POST /api/money/money/increase` for the customer site. A signed-in customer who named their own member number got up to 10000000 added to their wallet per request id, with a ledger entry against the direct top-up clearing and no withdrawal from a bank account. The wallet page of the customer site topped up this way. The source check before 0.11.0 found it, [#113](https://github.com/chrysaor/jaypay-rs/issues/113).

## Cause

The wallet page came from the Java version, where it called the direct top-up because the saga top-up could not tell which member had signed in. `docs/services.md` listed it under the limits of money-service and said that moving the page to the saga needed the member from the token first. The gateway has set `X-JayPay-Member-Id` from the token since then, and nobody went back to the limit.

`POST /money/increase-eda` did not check the signed-in member, because the gateway did not route it and the Java 0.9.0 image, which the Rust service is compared with, does not check it either.

## Why the checks missed it

- `scripts/smoke.sh` sent the direct top-up through the customer site and required it to succeed, so the gate held the behaviour in place.
- A limit in a document is not a test. Nothing fails when the reason a limit gives no longer holds.

## Fix

- The gateway routes `POST /api/money/money/increase-eda` for the customer site and no longer `POST /api/money/money/increase`.
- `POST /money/increase-eda` answers 403 `NOT_YOUR_MEMBERSHIP` when the signed-in member names another member.
- The wallet page asks for the saga top-up, reads the top-ups until this one has left `PENDING` and says what the bank did. `scripts/seed.py` tops up the same way.

## What changed so it is caught next time

- `scripts/smoke.sh` requires 404 for `POST /api/money/money/increase` through the customer site and 403 for a saga top-up of another member.
- `a_customer_does_not_start_a_top_up_from_the_bank_of_another_member` in `backend/services/money-service/tests/wallets.rs` holds the member check.
- The comparison with the Java image in `tests/java_schema.rs` sends the saga top-up through the customer site only for the member's own wallet, where both answer alike.
