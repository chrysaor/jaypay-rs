# 0276. The bank confirms an account where it is registered, and each refusal has its own code

## Release

0.23.0

## Status

accepted, the guards for the rows of before removed by [0278](0278-banking-service-chooses-the-account-of-a-payout.md), whose migration marks those rows

## Context

A registration took `valid` from the request and stored it. The fake bank reported every account as valid at the check and decided a transfer by the ending of the account number, so the check and the transfer answered from different facts. An account the bank would refuse at every transfer was registered, and the flows behind it carried the consequence: a payout the bank refuses, a payment held for an account that is not valid, a comparison of accounts at the preparation of a payout. The company account of JayPay could be registered as the account of a member and could stand on both sides of a transfer. A refused registration answered `BANK_ACCOUNT_REFUSED` for every reason.

## Options

- Keep the registration as it is and handle each account the bank refuses where its transfer fails.
- Check the account once at the registration, with the facts a transfer reads, and store only what the bank confirmed.
- For the refusal, one code `BANK_ACCOUNT_REFUSED` with a field that names the reason, or one code for each reason.

## Decision

The bank, and not the request, says whether an account is valid. banking-service stores an account only after the bank confirmed it, and no longer reads `valid` of the request. The check of an account and a transfer read one interpretation of the account at the fake bank. The check refuses what a transfer is refused for when the reason is the account itself: no such account, a suspended account, another holder. A limit, a fault of the bank and a refusal without a reason belong to one transfer and pass the check. An ending of its own stands for an account the bank suspends after the check, because a registration cannot rule that out.

Each reason has its own code, `BANK_ACCOUNT_UNKNOWN_TO_THE_BANK`, `BANK_ACCOUNT_SUSPENDED` and `BANK_ACCOUNT_HOLDER_MISMATCH`. A body is `error` and `message` and [errors.md](../../../errors.md) fixes the meaning and the action of the caller for each code, and these differ: a suspended account can be registered later, another holder never. `BANK_ACCOUNT_REFUSED` and `VALID_REQUIRED` are gone.

A check the bank did not answer confirms nothing. The registration stores nothing and answers 503 `BANK_ACCOUNT_NOT_CONFIRMED`, and `POST /banking/info` answers the same, which its two callers already read as no answer.

The company account is refused as the account of a member, as the receiving account of a firm banking request and as the sending account of a charge, with 400 `INVALID_BANK_ACCOUNT`. wallet-service and remittance-service of 0.22.0 read that code, or any 400 of a transfer, as an account that is not valid, so a running top-up or remittance ends and is not asked again without end. A request id that already has a transfer answers that transfer.

`POST /banking/info` keeps `valid` and adds `refusalCode`. It answers 200 for a refused account, also the company account, because remittance-service of 0.22.0 reads only a 200.

## What we gave up

The name of the member is not sent to the bank, so `HOLDER_MISMATCH` is an answer only an ending of the fake bank gives. The port takes the bank name and the account number. A real bank needs the name of the holder and a proof of ownership such as a deposit of 1 won, and that changes the port then.

Rows registered before this release keep their `linked_status_is_valid`, and a company account registered as the account of a member stays. The conditions that guard a payout against both stay until those rows are settled.

The customer site of 0.22.0 shows the message of a code it does not know, and reads nothing from the code itself.

## When to decide again

When a real bank is connected, or when the rows registered before 0.23.0 are judged and the guards behind the registration are removed.

## Links

- [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087)
- [Registration](../../../api-contract.md#post-bankingaccountregister) and [the check](../../../api-contract.md#post-bankinginfo)
- [The endings of the fake bank](../../../flow-states.md#bank-transfer)
