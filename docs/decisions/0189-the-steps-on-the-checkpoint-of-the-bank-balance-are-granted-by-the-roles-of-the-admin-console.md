# 0189. The steps on the checkpoint of the bank balance are granted by the roles of the admin console

## Release

0.21.0

## Status

accepted

## Context

Decision [0187](0187-a-person-takes-each-step-on-the-checkpoint-of-the-bank-balance-once-under-its-lock-and-the-revision-they-read.md) gave the five steps on the checkpoint of the bank balance to the settlement roles, `settlement-manager` for an approval and `settlement-admin` for the others, in the group `finance` or `risk`, because D-Q6 of the design of PR D of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) took `settlement-manager` to be who resolves a difference today. PR D-3 adds the screen of those steps, and the screen had to go on the admin console or on the settlement site. The difference of the bank balance is resolved by an `operator` of the admin console, and the screens of the bank balance, the ledger and the revisions of the statement are all on the admin console. The token of the admin console carries no groups, and the settlement site has none of those screens.

## Options

1. Put the screen on the settlement site and keep the settlement roles and the groups.
2. Put the screen on the admin console and keep the settlement roles, by giving its client the settlement roles and the groups.
3. Put the screen on the admin console and grant the steps by its roles: `operator` or `admin` for an approval, `admin` for the others.

We chose 3. The owner put the screen next to the comparison it repairs, and said the roles of staff belong to the admin console, which will also manage the tokens it issues, [#780](https://github.com/chrysaor/jaypay-rs/issues/780). The premise of D-Q6 was wrong: no settlement role resolves a difference of the bank balance.

## Decision

- The approval of a candidate needs the role `operator` or `admin` of the admin console, and the four other steps need `admin`. money-service no longer reads `X-JayPay-Staff-Groups` for a step.
- money-service checks the role again, from `X-JayPay-Staff-Roles`, and refuses a call that does not come from the admin console, so a route of the gateway with a wider role cannot widen the grant.
- The gateway routes each step for the role it needs and writes `realm_access.roles` into `X-JayPay-Staff-Roles` only on those routes, which carry `roles: true` in `adminConsole.routes` and go through a SecurityPolicy of their own, `admin-<role>-with-roles`.
- The admin console shows the state of the checkpoint on the screen of the bank statement, under the balance of the bank, and shows a step only to the role that may take it. A step refused with `STATE_MOVED` reads the state again.

## What we gave up

- An `operator` replaces the head alone, as one `settlement-manager` did in decision 0187, with no second approver.
- A settlement manager who is not staff of the admin console no longer takes a step.

## When to decide again

When the admin console manages the tokens it issues in [#780](https://github.com/chrysaor/jaypay-rs/issues/780), and at the activation in C2.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [Decision 0187](0187-a-person-takes-each-step-on-the-checkpoint-of-the-bank-balance-once-under-its-lock-and-the-revision-they-read.md)
- [#780](https://github.com/chrysaor/jaypay-rs/issues/780)
