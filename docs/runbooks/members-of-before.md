# Check the members of before

A member that 0.22.0 stored is valid whether the bank ever confirmed an account of it. This check asks banking-service and the bank about every valid member and turns off the ones without a confirmed account, decision [0287](../decisions/archive/0.23.0/0287-staff-check-the-members-of-before-against-the-bank-page-by-page.md). A member that is turned off keeps its balance and cannot top up, send, receive or pay until it registers an account the bank confirms.

Nothing runs it but the requests of this page. The owner approves each run in each environment, because it changes what members may do. It is done once for an environment, and the code is deleted in 0.24.0.

## Before you start

Every line holds, or the check waits.

| What | Why | How to see it |
| --- | --- | --- |
| Every instance of money-service runs 0.23.0 | A money-service of 0.22.0 answers `NO_WALLET_TO_RECEIVE` to the refund of a payment whose payer is not valid, and the refund waits. 0.23.0 records it, decision [0277](../decisions/archive/0.23.0/0277-the-ledger-takes-money-that-comes-back-whatever-the-state-of-the-member.md) | The image of every pod of money-service |
| Every instance of banking-service and membership-service runs 0.23.0 | A banking-service of 0.22.0 registers no account for a member that is not valid, so a member the check turned off could not come back. A membership-service of 0.22.0 stores a new member as valid | The image of every pod of both |
| The job `tell-of-confirmed-bank-accounts` runs | It makes a member valid whose notice was lost | [The notices of banking-service](scheduled-jobs.md#the-notices-of-banking-service): not `PAUSED`, not `OVERDUE`, and the last run ended `DONE` |
| The last instance of banking-service 0.22.0 stopped more than 24 hours ago | It stored accounts without asking the bank, and the job tells of every registration of the last 24 hours. A member the check turned off for such an account would be valid again within 10 minutes | The time the rollout of banking-service ended |
| Nobody plans to take a service back to 0.22.0 | See [Before you take a service back](release-flow.md#the-oldest-release-to-go-back-to) | The release notes of the environment |
| The gateway of the environment routes the two requests for an admin | A gateway of 0.22.0 has no route to them | `GET` answers 200 through the admin console session, and not 404 |
| The owner approved the run for this environment, with the count of the step below | The rule of the repository for a change of what members may do | The issue or the ticket, which goes into `reference` |

## Count

`GET /memberships/members-of-before/bank-account-checks` checks a page and writes nothing. Start without `after`, and send `after` with the `nextAfter` of the answer until `nextAfter` is null. `size` is 50 unless you send one, 200 at most.

Add up the answers:

| Field | Meaning |
| --- | --- |
| `checked` | Valid members of the page |
| `confirmed` | The bank confirms their current account. The check leaves them |
| `withoutABankAccount` | banking-service answers 404 `BANK_ACCOUNT_NOT_FOUND`, or an account with `linkedStatusIsValid` false. The check would turn them off |
| `refusedByTheBank` | The bank knows no such account, has suspended it, or says someone else holds it. The check would turn them off |
| `notAnswered` | banking-service or the bank gave no answer this release reads, which includes a 200 that does not say whether the account is valid or names no account number. The check leaves them, and the next request asks again |
| `members` | Every member that is not `confirmed`, with its `finding` |

Give the owner `withoutABankAccount` plus `refusedByTheBank`, and `notAnswered`. When `notAnswered` is not 0, read the log of membership-service for `banking-service did not answer`, wait until banking-service answers, and count those pages again. The balances of the members to be turned off are on the member page of the admin console. They do not change.

A page asks banking-service twice for each member. While banking-service does not answer, each member takes the timeout of 10 seconds, so use a small `size` then.

## Turn off

1. Send `POST /memberships/members-of-before/bank-account-checks` with `reasonCode`, `reason` and the approval as `reference`, page by page as for the count.
2. Each answer has the fields of the count, and `turnedOff` and `validAgain`. `members` names each member with `valid` as it is after the request.
3. `validAgain` counts the members that registered an account while the request asked about them: the request turned them off, asked again, and turned them on. They are valid.
4. A request that was cut off, or whose answer was lost, is sent again with the same `after`, or from the start. A member that is turned off already is not in the list any more, so it is not counted twice and gets no second row.
5. When `notAnswered` is not 0, send those pages again later. A member the check could not ask about stays valid.
6. At the end, count once more from the start. `withoutABankAccount` and `refusedByTheBank` are 0.

Two staff members, or two instances, that check the same page at once turn each member off once.

## What a member sees

A member that was turned off reads Link a bank account to start on every page of the customer site, and a top-up, a remittance or a payment is refused at the request, see [Sign-up of a member](../flow-states.md#sign-up-of-a-member). It registers an account on the Bank account page and is valid when the bank confirmed it.

Money that was on its way goes on to an end. A remittance to the member that was debited is refunded to the sender. A refund of a payment the member made is added to its wallet. A top-up that has started ends as it would have. A void and an adjustment do not read the flag.

## Who was turned off

`GET /memberships/{membershipId}/changes` shows the `VALID` row of a member: `STAFF`, the staff member, the reason code and the reference of the request, and as the reason the finding, a colon and the reason of the request. A member that was turned on again by the second question has a second row that begins with `BANK_ACCOUNT_CONFIRMED_ON_THE_SECOND_CHECK`. A member that registered an account afterwards has a `SYSTEM` row with `BANK_ACCOUNT_CONFIRMED`.

membership-service logs one line for each page, `A page of the members of before was checked against their bank accounts`, with the staff member and the counts.

## Before you turn members off

Finish the rollout first. No service is taken back to 0.22.0, see [the oldest release to go back to](release-flow.md#the-oldest-release-to-go-back-to), but an instance of 0.22.0 that still runs beside this release treats these members differently.

- Nothing turns the members on again but a confirmed account. 0.22.0 has no notice of one, and an edit never sets the flag.
- A banking-service of 0.22.0 answers 409 `MEMBERSHIP_NOT_VALID` to the registration of a member that is not valid. The member registers again at an instance of this release.
- The balances stay in the ledger. The refund of a payment such a member made is recorded only by a money-service of 0.23.0, and waits as `NO_WALLET_TO_RECEIVE` at one of 0.22.0.
- Do not set `is_valid` by hand to undo the check. The rows of `membership_change` are the record.

So the check is the last step of the upgrade of an environment, and not one of the first.

## When something is wrong

| What you see | What it means | What to do |
| --- | --- | --- |
| 403 `STAFF_NOT_NAMED` | The request did not come through the admin console | Sign in as an admin and send it through the gateway |
| 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN` | `POST` without a reason or a known code | Send them. Nothing was asked and nothing changed |
| 400 `INVALID_QUEUE_PAGE` | `after` is not a `nextAfter`, or `size` is not 1 to 200 | Change the request |
| 404 from the gateway | No route yet | The owner approves the route first |
| Every member of a page is `NOT_ANSWERED` | banking-service is down, or refuses membership-service as a caller | Read the log of membership-service and the NetworkPolicy of banking-service. Nobody was turned off |
| A member that was turned off for a refused account is valid again, with a `SYSTEM` row `BANK_ACCOUNT_CONFIRMED` and no new registration | Its registration was younger than 24 hours, and the job told of it. The check ran too early, or the bank suspended the account after it confirmed it | Wait until the registration is older than 24 hours and count again. An account the bank confirmed at its registration and suspended since does not have to turn a member off |
| A member says it has an account and is not valid | The bank refused that account at the check, or the request was cut off after it turned the member off | Read the row of the member. The member registers the account again: the registration tells membership-service |
