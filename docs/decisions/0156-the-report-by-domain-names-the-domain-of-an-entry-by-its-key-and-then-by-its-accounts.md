# 0156. The report by domain names the domain of an entry by its key and then by its accounts

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

The owner asked in [#583](https://github.com/chrysaor/jaypay-rs/issues/583) whether the settlement site can read the numbers by domain. Its reports read the payments and the payouts of payment-service, by day and merchant, and nothing showed the top-ups, the refunds, the remittances or the adjustments side by side. `settlement-clickhouse` already copies `ledger_entry` and `ledger_line` every minute, decision [0088](archive/0051-0100/0088-the-reports-of-the-settlement-site-read-copies-that-a-clickhouse-of-their-own-makes-from-postgresql.md). The report written for #583 named three ways, and the owner chose the first and allowed one new endpoint for it.

## Options

1. A report of payment-service over the copy of the ledger in `settlement-clickhouse`, grouped by domain and day.
2. The settlement site calls money-service and remittance-service itself and adds the numbers in the browser.
3. A dashboard of Grafana over the copies.

The owner chose 1. 2 widens what the settlement site may call through the gateway and adds numbers that each service counts as of a different time. 3 is outside the roles, the masking and the exports of the settlement site.

## Decision

- `GET /settlement/reports/by-domain` reads the view `ledger_by_domain_and_day`. A row is a day and a domain, with the entries recorded that day and the sum of their debits, which is the money the entries moved.
- A prefix of the key names the domain where the services that post entries build their keys from fixed prefixes: `adjustment:`, `payout:`, `refund:`, `remittance-`, `payment-` and `hold:`. `opening:` is `OTHER`, the opening balances, even those that credit `MERCHANT_PAYABLES`.
- An entry posted under the request id of its caller, such as a top-up of a wallet, has no prefix, so its accounts name its domain: `TOP_UP` with a line on `DIRECT_TOP_UP_CLEARING` or a debit of `BANK` with a line on `WALLET`, `WITHDRAWAL` with a debit of `WALLET` and a line on `BANK` or `BANK_TRANSFER_CLEARING`, `PAYMENT` with a line on `MERCHANT_PAYABLES`, `ADJUSTMENT` with a line on `ADJUSTMENTS`. The rest is `OTHER`.
- `BANK` is the bank answering for money an earlier entry moved, so the money is not counted twice in its domain: `confirmed:`, `recovered:` and `not-paid:`, the entries that hold or release the money of a top-up in `RECHARGE_SUSPENSE`, `direct-top-up-settlement:` when the bank received the money, and the entries of a remittance after `-decrease`, which pay the receiver or give the money back. A top-up the bank was asked about twice is still one entry in `TOP_UP`, and a remittance one entry in `REMITTANCE`.
- The rules are tried in the order of `docs/api-contract.md`, and the first that matches wins: a credit of a remittance that is a direct top-up is `TOP_UP`, not `BANK`.
- The view filters the days asked on `ledger_entry` before the join, so a report reads the entries of its days and not the whole ledger; a test reads the plan of ClickHouse to keep it so.
- The report sits in the view `reports` of the settlement site, so the groups that read the other reports read it and no group changes.

## What we gave up

- The rule lives in the SQL of a view of ClickHouse and repeats the prefixes that money-service, payment-service and remittance-service build. A new kind of entry with a new prefix is `OTHER` until the view learns it.
- The report says what moved, not who it was owed to: it has no merchant and no member.

## When to decide again

- When an entry is posted under a prefix that the view does not name, or when `OTHER` grows beyond the opening balances.
- When the ledger records the domain of an entry itself, so that the view no longer infers it.
