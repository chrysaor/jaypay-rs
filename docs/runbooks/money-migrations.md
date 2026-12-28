# Migrations of money-service

money-service does not change its schema. Two steps run once before it, and it refuses to start when they did not end or when it signs in with more than it may hold. Decisions [0194](../decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md) and [0196](../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) say why.

| Step | Signs in as | What it does | Compose | Cluster |
| --- | --- | --- | --- | --- |
| `money-service bootstrap` | The administrator, `jaypay` | Applies the migrations up to `0020` when they are not applied, and gives the database `money` and every object of its schema to `money_owner` | `money-bootstrap` | Job `money-bootstrap-<hash>`, sync wave -2 |
| `money-service migrate` | `money_migrator`, which becomes `money_owner` | Applies every other migration under the lock of the migrations | `money-migrate` | Job `money-migrate-<hash>`, sync wave -1 |
| money-service | `money_service` | Checks who it is and that the schema is the one it was built for, then serves | `money-service` | Deployment, wave 0 |

## money-service does not start

Its log names the failed check and exits. The pod restarts and stays out of traffic.

| The log says | Cause | Action |
| --- | --- | --- |
| `holds more than the service may` | The service signs in with a role that is a superuser, owns an object, is a member of a role, may create in the schema or the database, or may rewrite the journal. The manifest names another user, or someone granted the role more by hand | Make `DATABASE_URL` name `money_service` and `DATABASE_PASSWORD` read `MONEY_DATABASE_PASSWORD`. Take back what was granted by hand: `REVOKE money_owner FROM money_service`, `REVOKE CREATE ON SCHEMA public FROM money_service`, or the grant the log names. No setting turns the check off |
| `is not at the migrations of this release` and `is not applied` | The migration step did not run or did not end | Read the log of `money-migrate`, below |
| `failed` or `was applied with another checksum` | A migration failed half way, or one was changed after it ran | Stop. A person compares `_sqlx_migrations` with the files of the release before anything runs again |
| `OLD_TOP_UPS_NOT_RETIRED` | The database holds top-ups that money-service started and that were not retired, so 0.22.0 never started on it. The schema is as it should be | See [wallet-top-ups.md](wallet-top-ups.md#before-the-upgrade-to-0220). No setting turns the check off |
| `is unknown to this release and older than its newest` | The database holds a migration that no release made | Stop. A person finds where it came from |

A migration of a release after this one, newer than every one this release knows, is allowed: that is the release before running after a rollback.

## A step did not end

- **Compose.** `docker compose ps -a money-bootstrap money-migrate` shows the exit code, and `docker compose logs money-bootstrap money-migrate` the message. `make up` runs both again.
- **Cluster.** `kubectl -n <namespace> get jobs -l app.kubernetes.io/component=migration` and `kubectl -n <namespace> logs job/money-migrate-<hash>`. A Job tries 4 times within 15 minutes. While it has not completed, Argo CD does not reach wave 0, so the Deployment of the release before keeps serving.

| The log says | Action |
| --- | --- |
| `the role money_owner does not exist` | The roles are made by `create-databases.sh`: the `postStart` hook of `postgres`, or the Job `databases` outside the cluster. Run that first |
| `access to money is not provisioned yet` | The bootstrap found missing or excessive database grants. Follow [Repair database access after a restore](#repair-database-access-after-a-restore), then rerun the bootstrap |
| `migration 20 is not applied; run money-service bootstrap` | `money-migrate` ran without the bootstrap. Run the bootstrap |
| `objects of money do not belong to money_owner yet` | A bootstrap stopped half way, or a pod of the release before created an object after it. Run the bootstrap again: it goes on from what it finds |
| `belong to a role that is neither the administrator nor money_owner` or `belong to an extension` | Nobody decided who owns such an object. A person gives it to `money_owner` or removes it, then runs the bootstrap again |
| `the role money_owner has CREATEROLE` | Run `ALTER ROLE money_owner NOCREATEROLE` as the administrator |
| `password authentication failed` | The Secret and the database disagree. Run `create-databases.sh` again with the password of the Secret, which sets it |

To run both Jobs again in a cluster, raise `migration.runGeneration` in `deploy/envs/<env>/service/money-service.yaml` of the environment and let Argo CD sync. A Job keeps the spec it was created with, so deleting it alone runs the same spec, and a new `runGeneration` gives both Jobs new names.

## After a restore of the database

A Job that completed before the restore does not run again by itself. Raise `migration.runGeneration`, so the bootstrap gives what the restore brought back to `money_owner` and the migration applies what the restored database lacks. Then follow [payout-control-incarnation.md](payout-control-incarnation.md).

A backup taken before 0.22.0 does not give `jaypay` `CONNECT` on `money`. Where `jaypay` is not a superuser, grant it the membership of `money_owner` as the rollback section shows before the Jobs run again, so the bootstrap can sign in; the bootstrap takes it back.

### Repair database access after a restore

A restore without database grants can leave `PUBLIC` with PostgreSQL's default `CONNECT` and `TEMPORARY` privileges. Keep money traffic and writers stopped while repairing access.

1. As the database administrator, check the owner, the administrator's existing access and any current `money_owner` membership. Use the [membership check below](#who-may-use-the-administrator). Preserve access that was in place before the repair.
2. Run the existing `create-databases.sh` provisioning step. Outside the cluster this is the Job `databases`. The script repairs access only when the administrator has the database owner's privileges. If `money_owner` already owns the database and the administrator needs temporary membership, grant it as shown in the [rollback section](#rollback) for this repair.
3. Rerun the bootstrap. After an interruption, check membership and retry the failed step. Let the bootstrap establish independent access and remove its own grant. Never revoke that grant by hand. If another role granted temporary membership for the repair, have that role revoke it only after verifying independent access. Confirm the administrator can reconnect without temporary membership. Keep traffic stopped until the bootstrap and migration succeed and the restore checks are complete.

### The walk of the new entries

[`GET /ledger/payment-entries`](../api-contract.md#get-ledgerpayment-entries) goes on from a transaction id, so a restore makes every place a caller kept worthless. Replacing the incarnation, as above, is what tells a caller so, also when no page answers 409 `LEDGER_WENT_BACK`. Do it after every restore, and after a failover that may have lost commits. The caller, the [check of the payments](payments-against-the-ledger.md#the-walk-of-the-journal-stopped), then compares from the start.

When a walk without `after` answers 409 too, the journal holds ids this server never gave. That is so after a dump was loaded into another server. See how far it is, in the database `money`:

```sql
SELECT (SELECT posting_xid FROM ledger_entry WHERE posting_xid IS NOT NULL ORDER BY posting_xid DESC LIMIT 1) AS last_of_the_journal,
       pg_snapshot_xmax(pg_current_snapshot()) AS next_of_the_server;
```

The walk answers again, from the start, once `next_of_the_server` is larger. Until then:

- Do not change `posting_xid`: the checkpoint of the bank balance reads it too, see [its runbook](bank-balance-checkpoint.md).
- There is no tried way to raise the ids of the server. Do not try one on this database first.
- The [reconciliation of the merchants](merchant-reconciliation.md) and that [of the ledger](ledger-reconciliation.md) do not read `posting_xid` and go on. [`POST /ledger/payment-records`](../api-contract.md#post-ledgerpayment-records) answers for payments by their ids. An entry of no payment is not looked for one by one in that time, [#899](https://github.com/chrysaor/jaypay-rs/issues/899): write that down with the incident.

Where there is a choice, restore a physical backup and not a dump: it keeps the counter of the ids of the time it was taken at.

## Rollback

A rollback goes to 0.21.x, whose Jobs and service sign in as `money_migrator` and `money_service`. Where `jaypay` is not a superuser, the bootstrap of 0.21.x needs the membership of `money_owner` that the bootstrap of 0.22.0 took back, so grant it as `jaypay` before the Jobs of 0.21.x run, whether or not the Job `databases` rolls back with them:

```sql
GRANT money_owner TO CURRENT_USER WITH INHERIT TRUE, SET TRUE;
```

The next bootstrap of 0.22.0 or later takes it back. 0.20.x is no rollback target: it signs in as `jaypay`, which no longer acts as `money_owner` on a server where it is not a superuser, see decision [0198](../decisions/archive/0.22.0/0198-the-administrator-holds-the-owner-of-money-only-for-the-run-of-the-bootstrap.md).

## Who may use the administrator

`jaypay` stays in the Secret for the bootstrap, the Job `databases` and the other seven services, which still sign in with it. Use it on the database `money` only for the steps of this page. A change by hand is made as `money_migrator` after `SET ROLE money_owner`, so its objects belong to the owner.

Where `jaypay` is not a superuser it holds no membership of `money_owner`, and `CONNECT` on `money` of its own so that it can sign in for the next bootstrap. The bootstrap grants it the membership for its run and takes back every membership `jaypay` granted itself at the end, also after a failure. `create-databases.sh` grants it none, and changes who may connect to a database only while `jaypay` acts as its owner: what it granted on `money` before the bootstrap gave the database away stays with it. To find a membership left behind:

```sql
SELECT grantor::regrole, inherit_option, set_option FROM pg_auth_members
WHERE roleid = 'money_owner'::regrole AND member = current_user::regrole AND (inherit_option OR set_option);
```

A row that `jaypay` granted itself is taken back by the next bootstrap, which first makes sure `jaypay` may connect to `money` without it. Do not take it back by hand: `jaypay` may have no other way to connect. A row another role granted is taken back by that role.

On every run the bootstrap refuses to complete while `PUBLIC` can connect or create temporary tables, or any of `clickhouse_money`, `money_migrator` and `money_service` cannot connect. This applies after ownership has transferred to `money_owner`. See [Repair database access after a restore](#repair-database-access-after-a-restore).
