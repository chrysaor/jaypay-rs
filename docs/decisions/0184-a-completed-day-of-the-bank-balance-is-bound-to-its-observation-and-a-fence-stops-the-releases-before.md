# 0184. A completed day of the bank balance is bound to its observation, and a fence stops the releases before

## Release

0.21.0

## Status

accepted

## Context

[Decision 0182](0182-the-comparison-of-the-bank-balance-keeps-a-checkpoint-of-finished-transaction-ids-beside-its-sums.md) keeps an observation of each day beside its comparison, and [decision 0183](0183-the-checkpoint-of-the-bank-balance-is-verified-at-its-own-boundary-and-lines-added-later-are-findings.md) verifies the checkpoint. Before the checkpoint can decide a day, the reviewed design of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) asks for three things. Each completed day names the one observation it was completed with, its original. A release that writes no original can no longer complete a day. An activation of the checkpoint by a later release stops every background write of a release that does not know it. This is C1a of the PRs the design lists, and the owner approved its decisions D1 to D7 on 2026-12-19.

## Options

1. Leave the rows written before the fence as they are, add the new rules as `NOT VALID`, and validate them in a later release.
2. Mark every day completed before the fence in the migration that adds the rules, so that every rule holds for every row when it is added.

We chose 2. The owner asked that nothing of the transition stays in the schema or the code once the release before is gone. A day completed before the fence has no original, so the rule that a completed day has one could never be validated under option 1, and the code would keep telling such a day by a null.

## Decision

- Money migration `0060` takes the advisory lock `bank_balance_comparison` and both tables within 5 seconds, or fails whole and runs again at the next start. It adds `completion_mode` and `observation_id` to `bank_balance_comparison`, and a completed day must name an observation of its own day, cut-off and mode. Each day completed before it gets the mode `BEFORE_THE_FENCE` and no observation, and only a row it marked can carry that mode, by its `comparison_id`: a day pending then cannot be completed with it later. A completion by a release before is refused by `bank_balance_comparison_completed_with_its_evidence`, and the attempt it records instead is kept. Every rule on both tables is validated when it is added.
- A comparison writes the day and its observation in one transaction under the lock. When the observation cannot be written the day is not completed, is kept as `LEDGER_NOT_READ`, and is tried again.
- `0060` adds `bank_balance_checkpoint_activation`, one row at most, which the activation of a later PR writes. Every background write takes the lock of the comparison and then reads that table. Once a row exists the instance writes nothing more, the comparison and the verifications included, and `jaypay_bank_balance_superseded` is 1. A person's action on a difference is not fenced.
- A verification of the checkpoint that waits too long for the lock of the comparison writes nothing and is counted by `jaypay_bank_balance_checkpoint_verifications_not_recorded_total`, decision D7 of the design. It runs again at the next look, because whether it is due is read from the rows.
- The original trusts its generation only when it read the generation of the head and its watermark is not behind the last trusted original. `revisable` of the list of days says the original has a watermark and a trusted generation.
- `BANK_BALANCE_COMPARISON` false keeps an instance from starting the comparison and the verification of the sums. It is on unless it is false, and any other value refuses the start. `BankBalanceComparisonOff` fires after a day off.
- `jaypay_bank_balance_last_compared_seconds` is the age of the cut-off of the last completed day, of the first attempt while none is completed, or of the last count while no day was tried. It grows from the last count to each scrape, so an instance whose count fails does not hold it still. `BankBalanceComparisonBehind` fires when the freshest age of an environment is above 54 hours, and `BankBalanceComparisonNotReported` when no instance of an environment whose money-service is scraped reports it for 30 minutes, as when only releases before the fence run.
- The gauges of the shadow read the original of each day.
- A migration in a transaction that loses a deadlock runs again. A migration without one, such as a concurrent index build, keeps its handling.

## What we gave up

- `0060` scans both tables while it holds them, to validate the rules. Both keep one row a day, so the lock is short.
- Days compared before the fence leave the gauges of the shadow, which count only originals. They fall out of the 35 days the gauges count in any case.
- The 54 hours of `BankBalanceComparisonBehind` are provisional until PR F measures the schedule of the bank.
- The tests of a release before running beside this one stay until that release no longer runs, in `tests/support/previous_release.rs` and the tests that use it, and are deleted then. So is `observed_since` of `bank_balance_checkpoint_state`, which nothing reads any more.

## When to decide again

- When PR C2 brings the activation and the checkpoint decides a day.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [Decision 0182](0182-the-comparison-of-the-bank-balance-keeps-a-checkpoint-of-finished-transaction-ids-beside-its-sums.md)
- [Decision 0183](0183-the-checkpoint-of-the-bank-balance-is-verified-at-its-own-boundary-and-lines-added-later-are-findings.md)
