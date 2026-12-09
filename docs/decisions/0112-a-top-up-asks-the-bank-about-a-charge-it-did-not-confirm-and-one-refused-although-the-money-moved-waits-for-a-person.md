# 0112. A top-up asks the bank about a charge it did not confirm, and one refused although the money moved waits for a person

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

banking-service names a transfer the bank refused although its money moved `REFUSED_BUT_MOVED`, and only an inquiry finds it, decision 0062. A remittance and a payout ask and list it. A top-up never asked: at its deadline it sent the rollback of a charge the bank had not confirmed. Once any inquiry had found the charge `REFUSED_BUT_MOVED`, the charge sent again answered `status` `0`, the same as a confirmed one, so the saga added the amount to the balance on the word of a bank that had refused. Issue #424 asks that the top-up asks the bank, that such a charge is listed, that a person settles it once, and that the ledger says where the money is until then.

## Decision

- The answer of `POST /banking/firmbanking/recharge` carries `bankDecision`, `moneyMoved`, `refusalCode` and `refusalMessage`. `status` stays `0` for `REFUSED_BUT_MOVED`, and money-service reads `bankDecision` `REFUSED` with `moneyMoved` `true` as a charge it does not add to the balance.
- At the deadline of a top-up whose charge was sent, the saga asks `POST /banking/firmbanking/inquire` once, in the new state `AskingAboutCharge` with the new call `inquire-firm-banking`. `APPLIED` adds the amount to the balance. Any other answer, or none within 30 seconds, fails the top-up and sends the rollback as before.
- `REFUSED_BUT_MOVED`, from the inquiry or from the charge, ends the saga: the wallet change is stored as `CHARGE_REFUSED_BUT_MOVED`, answered as `5`, its amount is recorded as debit `BANK`, credit `RECHARGE_SUSPENSE` of that top-up, and it is listed for review at once. No rollback is sent and the balance does not change.
- No new action: the Reviews page resolves it as charged or as refunded and asks the bank again, with the reason, the evidence and the approval by amount those actions already have.

## What we gave up

- The money of the member is with the company and not in the wallet until a person acts. A remittance and a payout count such a transfer as arrived and only ask for a confirmation. The issue asks for a person here.
- The previous release does not know the status `CHARGE_REFUSED_BUT_MOVED` or the saga state `AskingAboutCharge`. Run on this schema it cannot read such a wallet change or continue such a saga. That was read in the code and not run.
- A top-up whose charge the bank does not confirm ends up to 30 seconds later than before, because the inquiry comes before the rollback.
- A charge that the rollback of a failed top-up finds refused although the money moved is not listed. The rollback sends it back through the bank, as before.
