# 0117. A hold has an authorized, a captured and a released amount from its first release, and only whole captures are allowed at first

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

[#358](https://github.com/chrysaor/jaypay-rs/issues/358) adds holds to the ledger and left open whether a part of a hold can be captured, until the design of the card payment, [#237](https://github.com/chrysaor/jaypay-rs/issues/237). The review of the ledger plan of 2026-12-09 answered: model it now and open the feature when the card design needs it, and do not build an identity that allows one capture only into the schema. A schema change here only goes forward and takes two releases when a column changes its meaning.

## Options

- **One amount and a state.** The least to build. A capture of a part later changes the table and moves the rows that exist.
- **Three amounts, and only a whole capture and a whole release at first.** The table stays when a capture of a part is opened. Columns and a check that nothing uses yet.
- **Three amounts, and captures of a part now.** Nothing left for the ledger when cards arrive. A feature without a caller, built before the rules of a card scheme are known.

## Decision

Three amounts. What remains of a hold is the authorized amount less the captured and the released amount, and the database keeps the two together at or below the authorized amount. [#358](https://github.com/chrysaor/jaypay-rs/issues/358) allows a capture and a release of the whole hold only. Opening a capture of a part is decided with [#237](https://github.com/chrysaor/jaypay-rs/issues/237). The owner accepted this on 2026-12-09.

## What we gave up

- Two columns and a constraint that are not needed for whole captures.

## When to decide again

With the design of the card payment, [#237](https://github.com/chrysaor/jaypay-rs/issues/237).

## Links

- [#358](https://github.com/chrysaor/jaypay-rs/issues/358)
- [#237](https://github.com/chrysaor/jaypay-rs/issues/237)
- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
