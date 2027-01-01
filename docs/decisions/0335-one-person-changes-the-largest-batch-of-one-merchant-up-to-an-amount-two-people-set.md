# 0335. One person changes the largest batch of one merchant, up to an amount two people set

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

Since [0244](archive/0.23.0/0244-two-logins-for-a-payout-limit.md) every limit of the payouts is changed by two personal database logins, under a stop of every payout. A merchant whose sales grow waits with `OVER_THE_MAXIMUM` until two people, a database administrator and a stop are arranged, and every other merchant is stopped for it, see [#1231](https://github.com/chrysaor/jaypay-rs/issues/1231).

0244 gives four reasons against a write by the service. For the limit of one merchant they hold as follows.

| Reason of 0244 | For the limit of one merchant |
| --- | --- |
| A direct write races a grant | One lock decides it: the request for a batch, the seal of its draft and the grant read the limit once, under the lock of the merchant |
| The reason of a change is lost | The change and its reason are written in one transaction |
| A round can be rolled back | The limit of a merchant touches neither `payout_usage` nor a round |
| A service that sets amounts widens every instance | This stays, and the decision narrows it |

## Options

How the login of the service may write:

- Grant it writes on `payout_merchant_limit`. The default of all merchants is a row of the same table and would be open too.
- Move the limits of the merchants to a new table. 0.23.0 reads the old one only, so two versions would judge by different limits while both run.
- One `SECURITY DEFINER` function that checks and keeps the history. A stolen login could not skip the checks, but the rule would live in plpgsql and in Rust.
- Row security on the table. It works, and every login that reads the table then needs a policy.
- A view of the rows of the merchants only, with the writes granted on the view.

What keeps one person within bounds:

- An amount that one person cannot exceed, in a setting of the deployment or in the database under the two logins.
- A wait after a large raise. It adds a pending change with its cancel and its expiry, and the limit does not decide where money goes.
- A count of the changes of a day, or a largest step. The largest amount bounds the result already.

## Decision

money-service answers three requests of payment-service alone: [read the limit of a merchant](../api-contract.md#get-ledgerpayout-limitsmerchantsmerchantid), [change it](../api-contract.md#post-ledgerpayout-limitsmerchantsmerchantid) and [list the changes](../api-contract.md#get-ledgerpayout-limitschanges). The Payout limits page of the settlement site reaches them through payment-service.

- Migration `0118` adds the view `payout_limit_of_one_merchant` over the rows of `payout_merchant_limit` with a merchant, `WITH CHECK OPTION`, and grants `money_service` select, insert, delete and the update of `maximum` on it. The login still has no write on the table, on the default or on `payout_total_limit`. The table `payout_merchant_limit_change` keeps each change, and the login may insert and read it and nothing else.
- `payout_total_limit.largest_by_one_person` is the most one person may set. It starts at zero, so a new database lets one person set nothing, and the two logins change it under the scope `ONE_PERSON`, as they change a total. A limit above it still takes the two logins and the scope `MERCHANT`: a small amount takes one person and a large one two.
- The change runs in one `READ COMMITTED` transaction. It takes the lock `payout-budget`, which the two logins take first, then the lock of the merchant, reads the four amounts, lets one function of the domain judge, writes the row through the view and inserts the change. It waits five seconds for both locks together and then answers 503 without a write.
- The function refuses a change when the own limit is no longer what the caller read, when it would change nothing, when the new limit is above `largest_by_one_person` and when it is above the smaller total. Back to the default is always allowed, because two people approved the default.
- A grant is therefore judged by one limit: the one before the change when it held the lock first, and the one after it otherwise. A change touches no reservation, no usage, no round and no row of the control, so no stop is needed and no other merchant waits.
- A batch that waits with `OVER_THE_MAXIMUM` leaves with the next request of the day after the raise. A lower limit leaves a granted batch with its grant and refuses the next.
- No trigger and no function of the database judges. The migration only adds.

### A raise needs a fresh sign-in

payment-service sends a change that raises the limit only for a sign-in of the last 5 minutes, and answers 403 `FRESH_SIGN_IN_REQUIRED` otherwise, before anything reaches the ledger. A lowering is never asked, because it is what a person does in an incident.

- The token of the realm `staff` carries `auth_time` without a change of the realm: the mapper of the default client scope `basic` of Keycloak 26 writes it, as a number. It is the second the person last gave the password, it stays through a refresh and through a sign-in that the session answers without a form, and a request with `max_age=0` makes Keycloak ask for the password again and moves it for the whole session. The gateway writes the claim as digits into `X-JayPay-Staff-Auth-Time` the way it writes the name of the staff member, removes what the client sent, and writes no header for a token without the claim. A service refuses the header from any caller but the gateway, with the other staff headers. This was observed on Keycloak 26.8.4 and Envoy Gateway 1.10.1 with the configuration of this repository before the code was written.
- Fresh is an age of 0 to 300 seconds by the clock of payment-service. A second up to 5 ahead of that clock is fresh as well: Keycloak and payment-service cut the time to whole seconds on two hosts that keep their clocks with NTP, which differ by less than a second, so 5 covers it with room, and a larger difference fails closed, as no header, two headers and a value that is not only digits do.
- A raise is judged by what the request expects and not by what applies at that moment: the new limit, or the default, is larger than the `expectedMaximum`, or the default without one. The ledger makes a change only while the own limit is the `expectedMaximum`, under its lock, so whatever changed between the read of payment-service and the change, a change that is made was judged against the limit it replaces. Judging by the limit that payment-service read would let a request with an old sign-in and an `expectedMaximum` of `null` wait for the moment someone takes the merchant back to the default. Only the default is read, and only when the sign-in is not fresh.
- Therefore a body with an old `expectedMaximum` answers `FRESH_SIGN_IN_REQUIRED` when it is a raise from what it names, and goes to the ledger otherwise, which answers `PAYOUT_LIMIT_CHANGED_MEANWHILE` or, for a `commandKey` it kept, what it kept. payment-service cannot tell the two apart without the ledger, and a refusal of its own would tell a person whose change was kept that nothing changed. A kept raise is answered again only after a fresh sign-in, which costs one sign-in and shows nothing to an old one.
- The Payout limits page does not sign in by itself and sends nothing by itself after it. It keeps the change, its key, the limit it was entered against and whether an earlier send got no clear answer in the session storage of the tab, for 10 minutes, for the same staff member and without a token, and a person sends it after the return.

`tests/privileges.rs` holds what the login may write, and `tests/payout_batches/limit_changes.rs` holds both orders of a change and a grant, and of a change and an approval of a lower total, each with one side stopped while it holds its lock.

## What we gave up

One person now decides an amount alone. What bounds it is the largest amount, the history that cannot be rewritten by the service and the list of the changes, all of which work after the fact.

A stolen login `money_service` writes the limit of any merchant up to what one transfer carries, without a row of the history. The login could already insert a reservation and lower the usage, so the wall was never one against theft. It keeps a fault of the code from a limit and keeps the evidence of a person.

payment-service names the staff member, as it does for a stop of the payouts, so a stolen payment-service can invent the name.

The two logins still change the limit of a merchant. Such a change is in the request and the receipt and not in `payout_merchant_limit_change`, and the list reads both.

A change that answered 503 and is sent again after another change of the same merchant is refused with `PAYOUT_LIMIT_CHANGED_MEANWHILE`.

The fresh sign-in is the password once more, because the realm `staff` requires no second factor. It stops a tab that was left open, and not someone who knows the password or holds payment-service. The ledger does not ask for it. A change back to the default is judged by the default payment-service read, so when two people raise the default between that read and the change, the merchant reaches it without a sign-in. A person whose sign-in is not fresh and who lowers a limit costs one more read of the ledger.

## When to decide again

When the owner wants a fresh sign-in before a raise at the ledger as well as at payment-service, when the realm `staff` requires a second factor and the sign-in before a raise should ask for it, when the first limit of a merchant is to follow from what it declared at onboarding, and when the login of the service is narrowed for the ledger as a whole.

## Links

- [#1231](https://github.com/chrysaor/jaypay-rs/issues/1231)
- [0244](archive/0.23.0/0244-two-logins-for-a-payout-limit.md), [0291](archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)
- [Change the limits of the payouts](../runbooks/payout-budget-limits.md), [the states of the limit](../flow-states.md#the-largest-batch-of-one-merchant)
