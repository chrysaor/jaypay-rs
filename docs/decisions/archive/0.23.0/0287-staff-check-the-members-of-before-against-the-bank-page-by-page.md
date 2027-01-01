# 0287. Staff check the members of before against the bank, page by page

## Release

0.23.0

## Status

accepted

## Context

Since 0.23.0 a member is valid only after the bank confirmed an account it registered, decisions [0279](0279-a-member-becomes-valid-by-a-notice-of-a-confirmed-bank-account-and-by-no-edit.md) and [0281](0281-a-sign-up-stores-a-member-that-is-not-valid-until-it-registers-a-bank-account.md). Every member that 0.22.0 stored is valid whether it registered an account or not, and 0.22.0 stored an account without asking the bank. No migration changes those rows, because turning a member off stops it from sending, receiving and paying, and the owner approves that for the members of an environment each time, [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095).

membership-service knows the flag and banking-service knows the accounts. membership-service runs as two instances, and it has no table of scheduled jobs.

## Options

- A migration that sets `is_valid` false where no account is registered. It cannot read the database of banking-service, cannot ask the bank, and runs at the start of the service without anyone asking.
- A scheduled job on the common contract of decision [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). The timer of that contract starts a job that never ran, so the service would begin by itself, and membership-service would get three tables for a job that is deleted one release later.
- A background task that a staff request starts and that walks every member. It needs a record of the run and a lease to be followed across two instances, which is the same three tables.
- A request of staff that checks one page of members and answers what it found, with the place to go on from in the answer.

## Decision

`GET /memberships/members-of-before/bank-account-checks` and `POST` on the same path check one page of the valid members in the order of their id, `after` and `size` as in every list. For each member membership-service asks banking-service what [the admission of a merchant](0282-a-merchant-is-a-member-that-was-admitted-with-a-checked-account.md) asks: the current account, `GET /banking/account/{membershipId}`, and then the bank about that account, `POST /banking/info`.

| Finding | When | `POST` |
| --- | --- | --- |
| `CONFIRMED` | The bank confirms the current account | nothing |
| `NO_BANK_ACCOUNT` | banking-service answers 404 `BANK_ACCOUNT_NOT_FOUND`, or 200 with `linkedStatusIsValid` false | turns the member off |
| `NO_SUCH_ACCOUNT`, `ACCOUNT_SUSPENDED`, `HOLDER_MISMATCH`, `COMPANY_ACCOUNT` | The bank refuses the account with that code | turns the member off |
| `NOT_ANSWERED` | No answer, another status, a 404 without that error, a 200 that does not say `linkedStatusIsValid` or says true without an account number, or a refusal code this release does not know | nothing, the next request asks again |

`GET` only counts and writes nothing. `POST` needs the staff member, `reasonCode`, `reason` and an optional `reference`. It turns a member off with `UPDATE membership SET is_valid = false WHERE membership_id = $1 AND is_valid` and one `VALID` row of `membership_change` by `STAFF` in the same transaction, whose reason is the finding, a colon and the reason of the request. A second request, or a second instance at the same moment, finds the member not valid and writes nothing.

After it turned a member off, the request asks banking-service about that member once more. When the bank confirms the account now, it turns the member on again with a second row, `BANK_ACCOUNT_CONFIRMED_ON_THE_SECOND_CHECK`. This closes the one order of events in which a member loses the flag wrongly: the member registered an account between the first question and the write. The notice of that registration found the member valid and changed nothing, and the write after it would have left a member with a confirmed account turned off. A registration that is stored after the second question tells membership-service after the write and turns the member on by decision [0280](0280-a-registration-tells-membership-service-and-a-job-tells-again-for-a-day.md). So the check does not depend on the job `tell-of-confirmed-bank-accounts` and its 24 hours, and an account that was registered longer ago is read as it is at both questions.

The job tells of a registration of the last 24 hours without asking the bank again, because banking-service of 0.23.0 stores only what the bank confirmed. A registration that 0.22.0 stored less than 24 hours before has no such proof, and the job would turn its member on again after the check turned it off. So the check runs only when the last banking-service of 0.22.0 stopped more than 24 hours ago, which the runbook asks for. Asking the bank in the job as well would ask about every new account 144 times, and a mark on the rows of 0.22.0 would be one more thing to delete.

Nothing starts the check but a request of staff. No worker, no timer and no migration runs it, it keeps no table and no mark of where it got to, and the gateway routes the two requests for an admin only, which the owner approved on 2026-12-29. A run in an environment needs an approval of its own. A run that stops in the middle is asked again from the start or from the last `nextAfter`: the members it turned off are no longer in the list.

membership-service calls banking-service for this alone. `SERVICE_BANKING_URL`, the two entries of `callers.json` and the NetworkPolicy allow it.

The ledger keeps the balance of a member that is turned off, and takes the money that comes back to it, decision [0277](0277-the-ledger-takes-money-that-comes-back-whatever-the-state-of-the-member.md). The check runs only when that ledger is on every instance, see the [runbook](../../../runbooks/members-of-before.md).

### To delete in 0.24.0

- `backend/services/membership-service/src/application/members_of_before.rs`, `src/adapter/members_of_before.rs`, `src/adapter/banking.rs`, `tests/members_of_before.rs`, their lines in `src/lib.rs`, `src/application.rs`, `src/adapter/mod.rs` and `tests/architecture.rs`, and `pub(super)` of `record` and `failed` in `src/adapter/persistence.rs`.
- `SERVICE_BANKING_URL` of membership-service in `infra/docker/compose.yaml` and `deploy/envs/*/service/membership-service.yaml`, `membership-service` in the two routes of banking-service in `backend/libs/common/callers.json`, and the lines `make network-policy` then removes from `deploy/envs/*/network-policy/calls.yaml`.
- The two routes of the gateway in `deploy/charts/gateway/values.yaml`, their lines in `frontend/apps/admin/src/api/gateway-routes.test.ts`, and what `make gateway-config` then removes.
- The line of `CALL_PURPOSES` in `scripts/verify/check-docs.py`, and `docs/diagrams/service-calls.svg` and the count of callers in `docs/system-reference.md` that `make diagrams` and the check then ask for.
- The two sections of `docs/api-contract.md`, the runbook and its line in the index, and the lines about the check in `docs/flow-states.md`, `docs/limitations.md`, `docs/services.md` and `docs/testing.md`.

## What we gave up

The run is recorded member by member in `membership_change` and in the log of the service, and nowhere as a whole: no row says that staff checked every page. The staff member who runs it keeps the answers.

A request that is cut off between the write and the second question leaves the member turned off without the second question. The registration that raced it is younger than a day, so the job tells of it within 10 minutes. Only a member that registered the account it already had gets no line of `bank_account_change`, and that member stays turned off until it registers again.

A member is turned off for an account the bank has suspended. After the check a suspended account turns nobody off, so two members with the same account differ by when the bank suspended it.

A page asks banking-service twice for each member, one after the other, and four times for a member it turns off. While banking-service does not answer, a page of 200 members takes 200 times the timeout of 10 seconds.

The rows the check turned off are not turned on again by going back to 0.22.0, and a banking-service of 0.22.0 registers no account for a member that is not valid. Nothing restores the flags of before.

membership-service and banking-service call each other for one release.

## When to decide again

When a member has to lose the flag again after the check, for an account the bank closed, it is a rule of its own with its own events, and not this request. When the members of an environment are more than staff can page through, the walk needs a record of the run.

## Links

- [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095)
- [`GET /memberships/members-of-before/bank-account-checks`](../../../api-contract.md#get-membershipsmembers-of-beforebank-account-checks)
- [`POST /memberships/members-of-before/bank-account-checks`](../../../api-contract.md#post-membershipsmembers-of-beforebank-account-checks)
- [Check the members of before](../../../runbooks/members-of-before.md)
- [Limitations](../../../limitations.md#membership-service)
