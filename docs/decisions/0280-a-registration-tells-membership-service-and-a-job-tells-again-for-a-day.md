# 0280. A registration tells membership-service, and a job tells again for a day

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A member becomes valid when banking-service tells membership-service of a bank account the bank confirmed, decision [0279](0279-a-member-becomes-valid-by-a-notice-of-a-confirmed-bank-account-and-by-no-edit.md). banking-service registered an account only for a member that was valid already and answered 409 `MEMBERSHIP_NOT_VALID` otherwise, so the member who needs the registration could not make it, [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095).

The store of the account and the notice are in two databases. The notice can be refused, its answer can be lost, and the process can end between the two. banking-service runs as two instances.

## Options

- Tell first and store afterwards. A member would be valid without a stored account when the store fails.
- Store the account with a mark that the notice is owed, and clear the mark when it was taken. It is one more state of an account, and a row that says "not told" beside a member that is valid already needs its own repair.
- Store the account, tell, and let a scheduled job tell again of every registration of the last 24 hours, with no mark.
- Publish an event of the registration to Kafka for membership-service.

## Decision

`POST /banking/account/register` asks that the member exists and no longer that it is valid. `MEMBERSHIP_NOT_VALID` is gone. The order is: read the member, ask the bank, store the account, tell membership-service, read the member again. The answer is 200 when the member is valid at the second read, whatever the notice was answered, and 503 `MEMBER_NOT_VALID_YET` otherwise, with the account stored. No branch reads a version: a membership-service of 0.22.0 answers 404 to the notice, which is logged, and its members are valid at the second read.

A registration that names the current account of the member stores nothing and answers that account. It is decided under the lock of the member that a registration already takes, so two instances store one row. This keeps the repeat after a 503 from adding a row and a line of `bank_account_change` each time, without a key or a table. The same account after another one is stored again, as before.

The job `tell-of-confirmed-bank-accounts` runs every 10 minutes on the common contract of scheduled jobs, decision [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md), started by the service itself as in [0268](0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md). A run reads the members with a line of `bank_account_change` in the last 24 hours whose current account is stored as valid, 100 at a time in the order of their id, and sends each the notice. The notice changes nothing for a member that is valid, so the job keeps no mark of what it told and two instances that tell of the same member do no harm. One slot has one run, and one instance holds its lease, which it renews before each notice, so slow answers of membership-service do not end it. A notice that is refused is counted and the run goes on. A notice without an answer ends the run. Both end `FAILED`, and the run of the next slot starts again from the first member. A 404 is logged and is no failure.

The job tells only of the current account of a member, as decision [0278](0278-banking-service-chooses-the-account-of-a-payout.md) defines it, and a registration compares with the same one. It does not tell of a change that migration 0024 wrote, because the bank confirmed none of those accounts. Since 0.23.0 only an account the bank confirmed is stored as valid. An account that 0.22.0 stored without asking the bank belongs to a member that was valid then, so its notice changes nothing, and after a day it is outside the window.

Migration `0025` adds `scheduled_job`, `scheduled_job_change` and `scheduled_job_run` to the database of banking-service, the row of the job, and an index on `bank_account_change (changed_at)`.

## What we gave up

A member whose notice membership-service did not take for 24 hours is not told by the job. The same registration sent again tells again.

The job sends one request every 10 minutes for each member who registered in the last day, and writes 144 rows of `scheduled_job_run` a day that nothing deletes yet. A member whose notice was lost waits up to 10 minutes for the job, or sends the registration again at once.

The job does not ask the bank again, so it trusts `linked_status_is_valid` of the stored account.

A registration answers 503 although the account is stored. The message says so, and the repeat is safe.

The Scheduled jobs page of the admin console does not list the job in this change, because the gateway has no rule for `/banking/jobs` yet.

## When to decide again

When the registrations of a day make the requests of a run a load, the job needs a mark of what was taken. When an account can be stored as valid without the bank, or can lose that state while it is the current one, the job has to read more than the flag.

## Links

- [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095)
- [`POST /banking/account/register`](../api-contract.md#post-bankingaccountregister)
- [`GET /banking/jobs`](../api-contract.md#get-bankingjobs)
- [The notices of banking-service](../runbooks/scheduled-jobs.md#the-notices-of-banking-service)
- [Limitations](../limitations.md#banking-service)
