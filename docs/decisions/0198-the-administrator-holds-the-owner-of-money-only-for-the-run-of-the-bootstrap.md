# 0198. The administrator holds the owner of money only for the run of the bootstrap

## Release

0.22.0

## Status

accepted

## Context

On a PostgreSQL whose administrator is not a superuser, `create-databases.sh` of 0.21.0 granted the administrator `money_owner WITH INHERIT TRUE, SET TRUE` and kept it, so that money-service 0.20.x, which signed in as the administrator, kept its tables during the rollout of 0.21.0 and after a rollback, as decision [0196](archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) describes. Every session of the administrator could then act as the owner of the ledger. Question Q4 of the design of step E of [#679](https://github.com/chrysaor/jaypay-rs/issues/679), which the owner decided on 2026-12-20, takes the membership back in 0.22.0 on one condition: no supported rollback signs in to `money` as the administrator any more. A rollback of 0.22.0 goes to 0.21.x, which signs in as `money_service`. [#804](https://github.com/chrysaor/jaypay-rs/issues/804) carries it out.

## Options

1. Keep the membership until the administrator of the other services changes with [#614](https://github.com/chrysaor/jaypay-rs/issues/614), one change for both roles, at the price of two more releases with the grant.
2. Take it back in 0.22.0. The bootstrap, the one step that has to give objects to `money_owner`, grants the administrator the membership for its run and takes it back at its end.

## Decision

Option 2.

- `create-databases.sh` grants the administrator no membership of `money_owner`. It changes who may connect to a database only while the administrator acts as the owner of that database, so a run after the bootstrap gave `money` away leaves the grants of `money` as the first run made them.
- `money-service bootstrap` grants the administrator `money_owner WITH INHERIT TRUE, SET TRUE`, when it may not act as the owner already, right after it holds the lock of the migrations, so it reads the history of the migrations and gives the objects of `money` away. As soon as `money` belongs to `money_owner`, at once when a release before gave it away, it grants the administrator `CONNECT` on it, which the administrator keeps for the next bootstrap, a failed one included. At its end, also when it fails and still under the lock, it takes back every membership of `money_owner` that the administrator granted itself, the one of 0.21.0 included. A bootstrap that never held the lock takes back nothing, so it cannot take the membership from another that runs. A run that stopped before the end leaves the membership to the next run, which takes it back.
- The bootstrap refuses to give `money` away while who may connect to it is not provisioned, because the script changes it only while the administrator owns the database.
- The script does not take the membership back: it holds no lock that the bootstrap holds, and could take it from a bootstrap that runs.
- A membership that another role granted the administrator, and the option to administer `money_owner` that a role that is not a superuser keeps for the roles it created, stay. The administrator can grant itself the membership again, and the runbook says it does so only for its steps.
- A superuser, as in Compose and in the clusters of this repository, needs no membership and is given none.

## What we gave up

- 0.20.x is no longer a rollback target on a PostgreSQL whose administrator is not a superuser: it signs in as the administrator, which can no longer act as the owner of its tables.
- A rollback to 0.21.x there needs a person to grant the membership again before its bootstrap runs, as the runbook says.
- The administrator keeps the option to administer `money_owner`, so the membership is taken back but cannot be made impossible while the administrator is the role that created `money_owner`.

## When to decide again

- With [#614](https://github.com/chrysaor/jaypay-rs/issues/614), when the administrator of the server changes.
