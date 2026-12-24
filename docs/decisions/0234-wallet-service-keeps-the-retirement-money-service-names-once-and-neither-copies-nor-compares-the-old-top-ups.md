# 0234. wallet-service keeps the retirement money-service names once, and neither copies nor compares the old top-ups

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[#831](https://github.com/chrysaor/jaypay-rs/issues/831) removes the code of the top-ups that money-service started, the sixth step of [#572](https://github.com/chrysaor/jaypay-rs/issues/572). Decision [0233](0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md) made money-service start only on a database whose old top-ups are retired. This record is the part of wallet-service.

Until now every instance of wallet-service copied the top-ups money-service started in rounds, compared the copy every hour with the ledger and with money-service, and certified the copy against the retirement by a comparison, decision [0170](archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md). After the retirement nothing of an old top-up changes any more, so the copy and the comparison read the same rows again and again, and a database made with 0.22.0 holds no old top-up to copy at all. A new top-up asked `GET /money/old-top-ups?requestId=` whether money-service used its `requestId`, a read of the tables the later parts of #831 empty.

## Options

1. Keep the copy and the comparison until the tables are removed in 0.23.0.
2. Remove them and start top-ups without reading the retirement.
3. Remove them, keep the retirement money-service names once, and start no top-up before a retirement is kept.

## Decision

Option 3. Option 1 keeps the machinery the issue removes. Option 2 would start a top-up next to a money-service that still starts or runs its own, and would treat a database whose copy nobody certified like a certified one.

- wallet-service starts a top-up only on a database whose one row of `old_top_up_copy` keeps a `retirement_id` with `certified_at`. Such a database asks money-service nothing about the retirement, also after a restart, and the kept id is not compared with the one money-service names. A comparison would let an instance that runs go on and stop one that restarted, so the answers of the instances would differ, and every restart would wait on that read of money-service. A database `money` that was restored to before its retirement is stopped by the start check of 0233, and a second top-up by the read of the ledger before the charge and by the ledger.
- A database that wallet-service 0.21.0 certified is left exactly as it is.
- A database without a kept retirement takes the one money-service names, at the first top-up, in one transaction that locks the row, so that two instances keep it once. It does so only when `GET /money/old-top-ups` answers a `drain` of `version` 2 with a `retirementId`, does not start top-ups, counts 0 in the ten counts of an old top-up and says `legacyTopUps` 0, and `top_up` holds no copied row. `legacyTopUps` is the number of old top-ups the retirement counted, which money-service sends with the `retirementId` from 0.22.0 on. The list of the answer is not read, because it also holds the direct credits that came after the retirement.
- A retirement of one or more old top-ups is not taken, because the list of a member would miss them, and neither is one named without `legacyTopUps`, as money-service 0.21.0 names it. The top-ups stay closed until money-service 0.22.0 answers, or until wallet-service 0.21.0 copied the old top-ups and certified the copy.
- The kept row names a row of `handover_comparison` asked by `wallet-service` that holds the `drain` as it was read. The counts of what a comparison compared stay empty in it, because nothing was compared. `finished_at`, `drain_version` and `drain_version_finished_at` are set with it, so that wallet-service 0.21.0 reads the row as a finished and certified copy after a rollback.
- A database that holds copied top-ups without a certification is not taken over. Its top-ups stay closed until wallet-service 0.21.0 certified the copy, because only that release compares the copy with what money-service holds.
- While money-service does not answer, answers without a `drain` of `version` 2, or does not say that its top-ups are retired with nothing left, no top-up starts, and the next one asks again.
- `unknown` and `drained` of the `drain` are not read, as the start check of 0233 does not count `unknown`: it counts work that is of no old top-up, and `drained` is false while it is above 0.
- Every refusal of these answers 503 `OLD_TOP_UP_NOT_CONFIRMED` before anything is charged, and the two that need a person are logged at `ERROR`. No state, metric or alert was added for them.
- A new `requestId` is asked of [`GET /ledger/request-ids/{requestId}`](../api-contract.md#get-ledgerrequest-idsrequestid) before the charge. `NONE` and `WALLET_TOP_UP` start, `OTHER_CHANGE` and `LEGACY_TOP_UP` answer 409 `REQUEST_ID_REUSED`, and `UNKNOWN`, `CONTRADICTORY`, a use this release does not know and no answer are 503 `OLD_TOP_UP_NOT_CONFIRMED`.
- The three guards against a second top-up stay: the row of `top_up`, also a copied one, which answers a repeated `requestId` and the list of a member without asking money-service; the read of the ledger before the charge; and the refusal `TOP_UP_OPENED_ELSEWHERE` of the ledger.
- The workers `copy-old-top-ups` and `compare-the-handover`, the routes `GET` and `POST /wallet/handover-comparisons`, the gauges `jaypay_wallet_handover_differences` and `jaypay_wallet_handover_comparison_age_seconds` and the alerts `HandoverTopUpsDiffer` and `HandoverNotCompared` are removed. The tables stay until 0.23.0.

## What we gave up

- Nothing compares the copied top-ups with money-service or the ledger any more. The check of the top-ups against the ledger, see decision [0208](0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md), reads only the top-ups wallet-service started.
- A database with copied top-ups has to be certified with wallet-service 0.21.0 before the upgrade. Its top-ups are closed until then, and a person finds that in the log and not in an alert.
- Every new top-up costs one more read of money-service than before the retirement was kept, and the top-ups are closed while money-service does not answer it.
- The owner check and the page of a review still read `GET /money/old-top-ups?requestId=`, because a `requestId` that wallet-service and money-service both started has no copied row. That read goes with the route in 0.23.0.
- A database `wallet` made anew beside a money-service that retired old top-ups starts no top-up. It is restored, or wallet-service 0.21.0 copies the old top-ups into it and certifies the copy.
- money-service is upgraded first. Beside a money-service 0.21.0, wallet-service 0.22.0 on a database without a kept retirement answers 503 until money-service 0.22.0 ran its migration `0083` and answers, and in a rolling update the pods of wallet-service 0.21.0 serve the top-ups for as long.
- wallet-service does not find a database that was restored once it keeps a retirement, because it does not compare the kept id again.
- A database whose copy wallet-service 0.21.0 cannot certify, such as one with a recharge that failed for want of a registered bank account, which the ledger answers `UNKNOWN` with `KIND_NOT_PROVABLE`, starts no top-up with 0.22.0.
- A certification with wallet-service 0.21.0 after the upgrade has no route for `POST /wallet/handover-comparisons` at the gateway of 0.22.0. The gateway is rolled back too, or the comparison wallet-service 0.21.0 runs every hour certifies.
- The steps `before-post` and `before-removal` of `scripts/release/top_up_retirement.py` do not run against wallet-service 0.22.0. The script goes with the later part of #831.

## When to decide again

When the tables `old_top_up_copy`, `handover_comparison` and `handover_difference` and the route `GET /money/old-top-ups` are removed, which takes the check with it.

## Links

- [#831](https://github.com/chrysaor/jaypay-rs/issues/831), [#572](https://github.com/chrysaor/jaypay-rs/issues/572)
- [0168](archive/0.20.0/0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md), [0170](archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md), [0233](0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md)
