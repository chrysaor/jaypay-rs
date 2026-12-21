# 0077. Actions on money without the bank wait for approval by amount, counted per staff member and day across the services

## Release

0.15.0

## Status

accepted

## Context

#34 asked for an adjustment entry of the ledger that a second person approves. On 2026-12-07, when the closing of a remittance by hand was decided in #298, the owner widened it: an action a person takes on money without the confirmation of the bank is a matter of internal control, its approval depends on its amount, JayPay pays the customer and claims the money from the bank later, and the money paid ahead of the bank is booked on an account of its own so the open claims on the bank are a balance that can be read and reconciled. The sources read that day advise against a second approval only above a high amount, because repeated small actions then pass unseen.

Decided by the owner on 2026-12-07: closing a remittance or a payout by hand and an adjustment of the ledger are the targets. Up to 100,000 one person acts with evidence, above 100,000 up to 1,000,000 a second person approves, and above 1,000,000 a second person and an admin approve. Once one operator has acted alone on more than 1,000,000 in a day, every further action of that operator that day needs the approval, whatever its amount. Nobody approves their own request. The amounts are settings. Also decided by the owner on 2026-12-07: above 1,000,000 the approvals come from two people other than the one who asked, and one of them approves as admin.

#295 had already added `refund_approval` and `AWAITING_APPROVAL` for a refund over the limit of its merchant, with one approver, and decision [0073](0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md) left the bands of amount to #34.

## Options

- Where the total of a day lives, since it is the total of one staff member over remittance-service, payment-service and money-service: money-service keeps it and the other two ask it before they act alone, each service counts only its own actions, or a store shared by the three.
- Whether the refunds of #295 move into the common model or stay apart.

## Decision

- The targets are the routes listed under Approval of an action on money in [services.md](../../../services.md): close as paid and close as not paid of a remittance and of a payout, the refund of a remittance by hand, the resolution of a top-up the bank did not settle, and an adjustment of the ledger. The refund of a remittance and the resolution of a top-up were unclear and are included. Confirming a mismatch or acknowledging money paid twice moves no money and is not a target.
- Every target needs the reference of the evidence at every amount. The rules are pure functions in `jaypay_common::approval`: the tier of an amount, the effect of the total of the day, and who may approve. `APPROVAL_SECOND_PERSON_ABOVE`, `APPROVAL_ADMIN_ABOVE` and `APPROVAL_ALONE_DAILY_LIMIT` are required environment values without a default, set to 100000, 1000000 and 1000000 in `infra/docker/compose.yaml` and `deploy/envs`, so every change of them is a commit.
- Each service keeps its requests in `approval_request` and every decision in `approval_decision` of its own database, through `jaypay_common::approval_book`. A decision row is written in the transaction that changes the request, and a trigger refuses any UPDATE or DELETE of it. A request is `WAITING`, `APPROVED`, `CARRIED_OUT`, `REFUSED`, `CANCELLED`, `EXPIRED` or `OVERTAKEN`. The subject keeps its own state while the request waits, a second action on it answers 409 `APPROVAL_ALREADY_OPEN`, and an answer of the bank that ends it first ends the request as `OVERTAKEN`.
- The action of an approved request writes its row with the id of the approval and marks the request `CARRIED_OUT` in its own transaction. The sweep runs an `APPROVED` request again until that happened, so a process that stops between the approval and the action runs it once.
- money-service keeps the total of the day in `staff_alone_action`. Every action taken alone is counted there before it runs, under a lock of the staff member and the day, Asia/Seoul. remittance-service and payment-service call `POST /ledger/staff-alone-actions`, and an action whose call fails or is not answered waits for a second person. money-service was chosen because the rule is the total of one person over all services, because both other services already call money-service for every action on money, so no new call between workloads is added, and because a failure of one book is one place that fails closed.
- A remittance closed as not paid without an answer of the bank refunds the sender from `PAID_AHEAD_OF_BANK` and opens a `bank_claim`. The sweep asks the bank until it settles, and `POST /ledger/bank-claims/answer` marks the claim `SETTLED`, with an entry that closes `PAID_AHEAD_OF_BANK` against `BANK_TRANSFER_CLEARING`, or `RECOVERABLE` when the bank paid. The reconciliation answers `bankClaimsDifference`, the balance of `PAID_AHEAD_OF_BANK` less the open and recoverable claims, and `BankClaimsDoNotReconcile` fires when it is not 0.
- The refunds of #295 stay apart. They are asked for by a merchant through its key, wait because of a limit of the merchant rather than because a person acts without the bank, and need one approver of any role, while the requests of this decision come from staff and need the approvals of their amount. Moving them would change the states, the table and the routes that decision 0073 made.

## What we gave up

- An action taken alone is counted before it runs, so an action that then fails still counts toward the day.
- The check for an open request and the action are not one transaction. Two staff members acting alone on one subject at the same moment are stopped by the state of the subject, not by the approval book.
- When money-service cannot be reached, every target of remittance-service and payment-service waits for a second person.
- A payout closed as not paid without the bank is not booked in `PAID_AHEAD_OF_BANK`, and a `RECOVERABLE` claim that was claimed back is not marked as recovered, see gap 14 of [flow-states.md](../../../flow-states.md).
- The amounts are environment values, so a change needs a deploy and is recorded by the commit, not by a row.

## When to decide again

- When the amounts must change without a deploy, which moves them into a table with its own change record.
- When the refunds of #295 need bands of amount too.
- When the claims on receivers paid twice are tracked by the system.

## Links

- [#34](https://github.com/chrysaor/jaypay-rs/issues/34)
- [#298](https://github.com/chrysaor/jaypay-rs/issues/298)
- [#279](https://github.com/chrysaor/jaypay-rs/issues/279)
- [#295](https://github.com/chrysaor/jaypay-rs/issues/295)
- [0071](../0.14.0/0071-a-person-closes-a-remittance-the-bank-does-not-settle-with-evidence.md)
- [0073](0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md)
