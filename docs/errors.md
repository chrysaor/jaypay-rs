# Error codes

Every refusal of a service is a JSON body with `error`, the code, and `message`, a sentence for a person. This page has one row per code. [api-contract.md](api-contract.md) names the codes of each endpoint and says only what differs there.

`make verify` fails when a service answers a code this page does not list, when this page lists a code no service answers, and when the contract names a code next to a status that this page does not list.

Send a request that moves money again under the same request id. A repeat then moves nothing twice, whatever the first answer was.

## Codes of the services

| Code | Status | Answered by | Meaning | What the caller does |
| --- | --- | --- | --- | --- |
| `ACCOUNTS_NOT_AVAILABLE` | 503 | membership-service | The sign-in service could not be reached, so nothing changed. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `ACCOUNTS_REFUSE_THE_SERVICE` | 500 | membership-service | The sign-in service refused membership-service, so nothing changed. An operator has to fix the client of membership-service in Keycloak first. | Report it. The request fails until an operator changes the service. |
| `ACCOUNT_BALANCE_NOT_DIFFERENT` | 409 | money-service | The balance row of that account is equal to the sum of its lines, and it reserves what its open holds set aside. Nothing was changed. | Read the record again before another attempt. Nothing changed. |
| `ACCOUNT_NOT_CONFIRMED` | 503 | membership-service | The sign-in service did not answer in time, so it is not known whether it took the request. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `ACCOUNT_REFUSED` | 400 | membership-service | The account was refused. Check the email address. | Change the request. The same request gets the same answer. |
| `ACTION_DOES_NOT_FIT` | 409 | remittance-service | This action does not fit why the remittance waits for review, so nothing changed. A remittance the bank refused although its money moved is only confirmed, and only such a remittance is. Only a transfer the bank still processes or that the inquiry does not reach is closed as paid or as not paid. A refunded remittance the bank paid after a person closed it is only acknowledged. Only a refund that money-service refuses is closed as a refused refund. | Read the record again before another attempt. Nothing changed. |
| `ACTIVATION_NEEDS_A_CURRENT_RECONCILIATION` | 409 | money-service | The run named is not a reconciliation of the ledger that this handover asked for, that saw the payout control as it is now and that is young enough (…). Nothing changed. Ask for a new reconciliation of the handover and send its runId. | Read the record again before another attempt. Nothing changed. |
| `ACTIVATION_NOT_IN_FORCE` | 409 | money-service | This handover enforced the payout control, and the control is not enforced now or has another incarnation, so the activation that was kept is not answered as done. Nothing changed. Follow the recovery of the payout control. | Read the record again before another attempt. Nothing changed. |
| `ADDRESS_REQUIRED` | 400 | membership-service | Send an address that is not blank. | Change the request. The same request gets the same answer. |
| `ADDRESS_TOO_LONG` | 400 | membership-service | Send an address of at most 255 characters. | Change the request. The same request gets the same answer. |
| `ALREADY_APPROVED` | 409 | every service | You already approved this request. It needs the approval of another staff member. | Read the record again before another attempt. Nothing changed. |
| `API_KEY_NOT_FOUND` | 404 | payment-service | The merchant has no API key with this keyId. | Check the id. |
| `API_KEY_SCOPE_MISSING` | 403 | payment-service | The API key may not do this. Issue a key whose scopes name it. | Do not send it again as the same caller. |
| `APPROVAL_ALREADY_OPEN` | 409 | every service | An action on this subject already waits for approval or is approved and not carried out yet. Approve, refuse or cancel it first. | Read the record again before another attempt. Nothing changed. |
| `APPROVAL_MISSING` | 409 | money-service, wallet-service | This action needs an approval it does not have, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `APPROVAL_NOT_FOUND` | 404 | every service | No approval request has this id. | Check the id. |
| `APPROVAL_NOT_WAITING` | 409 | every service | This request no longer waits for approval, so nothing changed. Read it again to see how it ended. | Read the record again before another attempt. Nothing changed. |
| `APPROVAL_OF_OWN_REQUEST` | 403 | every service | Nobody approves or refuses their own request. Ask another staff member, or cancel it. | Do not send it again as the same caller. |
| `BANK_ACCOUNT_NOT_CONFIRMED` | 503 | remittance-service | The bank account could not be checked, so nothing changed. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `BANK_ACCOUNT_NOT_FOUND` | 404 | banking-service | No bank account is registered for the member …. | Check the id. |
| `BANK_ACCOUNT_REFUSED` | 400 | banking-service | The bank does not know this account, so nothing was registered. | Change the request. The same request gets the same answer. |
| `BANK_ANSWERED` | 409 | payment-service | The bank answered the inquiry made before the close, so the payout follows the bank and nothing was closed. | Read the record again before another attempt. Nothing changed. |
| `BANK_ANSWER_UNKNOWN` | 409 | remittance-service | The bank still processes the transfer, or the inquiry did not reach it, so the sender is not refunded. The sweep asks the bank again, and the review list says what it answered. | Read the record again before another attempt. Nothing changed. |
| `BANK_CLAIM_ANSWERED_OTHERWISE` | 409 | money-service | The claim was already answered as …, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `BANK_CLAIM_NOT_RECOVERABLE` | 409 | money-service | The claim is …, and only a claim the bank paid can be recovered. | Read the record again before another attempt. Nothing changed. |
| `BANK_CLAIM_NOT_RECOVERED` | 503 | payment-service, remittance-service | The ledger did not record the claim … as recovered, so the … is not acknowledged. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `CALLER_NOT_ALLOWED` | 403 | every service | The calling service may not call this route. | Do not send it again as the same caller. |
| `CANCEL_BY_ANOTHER` | 403 | every service | Only the staff member who made the request cancels it. Refuse it instead. | Do not send it again as the same caller. |
| `CHARGE_NOT_CONFIRMED` | 409 | money-service, wallet-service | The bank did not confirm that the charge moved the money, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `CHARGE_OF_ANOTHER_AMOUNT` | 409 | money-service, wallet-service | The bank moved another amount than this top-up asks for, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `CHECKOUT_NOT_OPENED` | 502 | shop-server | JayPay did not open a checkout for the order. Nothing was ordered, try again. | Send the request again. |
| `CLEARING_ITEM_NOT_OPEN` | 409 | money-service | No direct top-up with that request id is open in the clearing account. It was settled, or it never was a direct top-up. | Read the record again before another attempt. Nothing changed. |
| `COMMAND_KEY_REUSED` | 409 | money-service | This commandKey was used for a command with another content. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `COMMANDS_NOT_FOR_THIS_SERVICE` | 403 | money-service | Only a service that sends commands to the ledger asks for their results. | Do not send it again as the same caller. |
| `COMMAND_OF_ANOTHER_CALLER` | 403 | money-service | Another caller sent this command. A service asks only for the results of its own commands. | Do not send it again as the same caller. |
| `COPY_NOT_READY` | 503 | payment-service | ClickHouse has not copied a table of this report from PostgreSQL yet. The state of the copies says why. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `CORPORATE_BY_STAFF` | 403 | membership-service | Sign up without the corporate flag. The staff makes a member corporate. | Do not send it again as the same caller. |
| `DATABASE_BUSY` | 503 | every service | Every database connection of the service was in use. Send the request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `DATABASE_UNAVAILABLE` | 503 | every service | The database gave the service no connection in time. Send the request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `DEADLINE_NAMES_NO_TOP_UP` | 409 | money-service | This deadline names no top-up, so another run would fail the same way. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `DEADLINE_NOT_FAILED` | 409 | money-service | No deadline with this id is failed, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `DEBIT_NOT_CONFIRMED` | 409 | remittance-service | Nobody knows whether the sender was debited, so there is nothing to refund yet. Try the remittance again instead. | Read the record again before another attempt. Nothing changed. |
| `DIFFERENCE_NOT_FOUND` | 404 | banking-service, money-service | No difference between the statement of the bank and the transfers has this id. | Check the id. |
| `DIFFERENCE_STATE_CONFLICT` | 409 | banking-service, money-service | The difference is …, and … is not allowed from it. | Read the record again before another attempt. Nothing changed. |
| `EMAIL_MALFORMED` | 400 | membership-service | Send an email address of the form name@example.com. | Change the request. The same request gets the same answer. |
| `EMAIL_REQUIRED` | 400 | membership-service | Send an email address that is not blank. | Change the request. The same request gets the same answer. |
| `EMAIL_TAKEN` | 409 | membership-service | An account with this email address exists. Sign in with it. | Read the record again before another attempt. Nothing changed. |
| `ENTRY_NOT_POSTABLE` | 500, 503 | money-service, remittance-service | money-service with 500: the entry … cannot be posted: …. Nothing was recorded, and the same request fails the same way. The answer carries `entryKey`, when the entry has one, and `reason`. remittance-service with 503: closing a refused refund met the same answer from money-service, so nothing changed. | Do not send it again. It is a defect of the service, or with `KEY_OF_ANOTHER_ENTRY` an entry under the same key that another request posted: report the entry key. A debit or a credit of payment-service or remittance-service is voided under its request id and the void decides how it ends. A payout, a refund of a payment and a refund of a remittance wait for a person, see [flow-states](flow-states.md). Close the refused refund again once the defect is fixed. |
| `ENTRY_NOT_POSTED_CLOSED` | 409 | money-service | A staff member closed it before. Nothing was changed. | Read the record again before another attempt. Nothing changed. |
| `ENTRY_NOT_POSTED_NOT_FOUND` | 404 | money-service | No entry that was not posted has that id. | Check the id. |
| `EVIDENCE_REQUIRED` | 400 | banking-service, money-service | Send in reference where the evidence of this resolution is kept, 1 to 200 characters. | Change the request. The same request gets the same answer. |
| `EXPORT_TOO_LARGE` | 400 | payment-service | The filter selects … rows and an export holds at most …. Narrow the filter and export again. | Change the request. The same request gets the same answer. |
| `FLOW_NOT_FOUND` | 404 | event-flow-service | No flow has this type and id. | Check the id. |
| `HANDOVER_NOT_COVERED` | 409 | money-service | The imported stop … is not covered by an open block of the same scope and cause that the list names. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `HOLDS_NOT_FOR_THIS_SERVICE` | 403 | money-service | Only a service that may hold money opens, captures or releases a hold. | Do not send it again as the same caller. |
| `HOLDS_NOT_OPEN` | 409 | money-service | This service does not open holds yet. Every instance must first run a release that leaves held money alone. | Read the record again before another attempt. Nothing changed. |
| `HOLD_KEY_REUSED` | 409 | money-service | This holdKey was already used for a different hold. | Read the record again before another attempt. Nothing changed. |
| `HOLD_NOT_CAPTURABLE` | 409 | money-service | A hold on … is released or expires and is not captured. | Read the record again before another attempt. Nothing changed. |
| `HOLD_NOT_FOUND` | 404 | money-service | No hold has that key. | Check the id. |
| `HOLD_NOT_OPEN` | 409 | money-service | The hold is … and is not …. | Read the record again before another attempt. Nothing changed. |
| `HOLD_NOT_PAST_ITS_TIME` | 409 | money-service | The hold expires at … and its service can still capture it. It is not released. | Read the record again before another attempt. Nothing changed. |
| `HOLD_PAST_ITS_TIME` | 409 | money-service | The hold expired at … and is not captured. Hold the money again. | Read the record again before another attempt. Nothing changed. |
| `IDEMPOTENCY_KEY_REQUIRED` | 400 | payment-service | Send an Idempotency-Key header of 1 to 255 visible characters, the same for each try of one refund. | Change the request. The same request gets the same answer. |
| `IDEMPOTENCY_KEY_REUSED` | 409 | payment-service | This Idempotency-Key was sent with another refund. Send a new key for a new refund. | Read the record again before another attempt. Nothing changed. |
| `INVALID_ACCOUNT_OF_OPEN_ITEMS` | 400 | money-service | Send account once, as BANK_TRANSFER_CLEARING, DIRECT_TOP_UP_CLEARING or RECHARGE_SUSPENSE. | Change the request. The same request gets the same answer. |
| `INVALID_ACCOUNT_TO_RECOUNT` | 400 | money-service | Send the accountType MERCHANT_PAYABLES, the accountOwner, and the currency as three capital letters or not at all. Only an account with a balance row is counted again. | Change the request. The same request gets the same answer. |
| `INVALID_ADJUSTMENT` | 400 | money-service | Send the incident, 1 to 200 characters, and 2 to 20 lines of accountType, accountOwner and a whole amount other than 0 that add up to 0. A debit is positive. | Change the request. The same request gets the same answer. |
| `INVALID_AGE` | 400 | money-service | Send olderThanSeconds once, as a whole number of seconds from 0. | Change the request. The same request gets the same answer. |
| `INVALID_ALONE_ACTION` | 400 | money-service | Send the staff, service, action, subject, amount and limit of the action taken alone. | Change the request. The same request gets the same answer. |
| `INVALID_AMOUNT` | 400 | banking-service, money-service, payment-service, remittance-service, wallet-service | Send a moneyAmount that is a whole number from 1 to …. | Change the request. The same request gets the same answer. |
| `INVALID_API_KEY` | 401 | payment-service | Send an API key of the merchant that is not revoked as Authorization: Bearer <key>. | Send a valid key or sign in again. |
| `INVALID_APPROVAL_STATUS` | 400 | every service, payment-service | Send the status WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED or OVERTAKEN, or none for the open requests. | Change the request. The same request gets the same answer. |
| `INVALID_BANK_ACCOUNT` | 400 | banking-service, remittance-service, wallet-service | Send the bank name and account number of the … account. | Change the request. The same request gets the same answer. |
| `INVALID_BANK_ANSWER` | 400 | money-service | Send bankPaid true when the bank paid the transfer, false when it did not. | Change the request. The same request gets the same answer. |
| `INVALID_BLOCK_ID` | 400 | money-service | Send the blockId as the number of the block. | Change the request. The same request gets the same answer. |
| `INVALID_COMMAND_IDENTITY` | 400 | money-service | Send the scope of a command of the ledger, such as CHANGE, PAYOUT or PAYMENT_REFUND, and its business id of 1 to … letters, digits, '-', '_' or ':'. | Change the request. The same request gets the same answer. |
| `INVALID_COMMAND_KEY` | 400 | money-service | Send a commandKey of 1 to 64 letters, digits, '-' or '_'. | Change the request. The same request gets the same answer. |
| `INVALID_CONTROL_SEEN` | 400 | money-service | Send the revision and the incarnation of the payout control as they were read for this lift. | Change the request. The same request gets the same answer. |
| `INVALID_DAY` | 400 | banking-service | Send the day as YYYY-MM-DD. | Change the request. The same request gets the same answer. |
| `INVALID_DELIVERY_STATUS` | 400 | payment-service | Send status as PENDING, SUCCEEDED or FAILED. | Change the request. The same request gets the same answer. |
| `INVALID_DOMAIN` | 400 | payment-service | domain is one of TOP_UP, PAYMENT, REFUND, PAYOUT, REMITTANCE, WITHDRAWAL, ADJUSTMENT, BANK and OTHER, and only the report by domain takes it. | Change the request. The same request gets the same answer. |
| `INVALID_EVIDENCE_MAX_AGE` | 400 | money-service | Send evidenceMaxAgeSeconds from … to …. | Change the request. The same request gets the same answer. |
| `INVALID_EXPECTED_REFUNDABLE_AMOUNT` | 400 | payment-service | Send the expectedRefundableAmount as a whole number from 0 to …. | Change the request. The same request gets the same answer. |
| `INVALID_FEE` | 400 | money-service | Send a fee that is a whole number from 0 to …, or no fee. | Change the request. The same request gets the same answer. |
| `INVALID_FEE_RATE` | 400 | payment-service | Send a feeRateBasisPoints that is a whole number from 0 to 1000. | Change the request. The same request gets the same answer. |
| `INVALID_FLOW_TYPE` | 400 | event-flow-service | Ask for one of the flow types [RECHARGE, REMITTANCE, PAYMENT, SETTLEMENT], or for none. | Change the request. The same request gets the same answer. |
| `INVALID_HANDOVER` | 400 | money-service | Send a well-formed … of the handover. | Change the request. The same request gets the same answer. |
| `INVALID_HOLD` | 400 | money-service | Send a holdKey of 1 to … letters, digits, '-' or '_', the accountType WALLET with the member number or MERCHANT_PAYABLES with the merchant number as accountOwner, without leading zeros, an amount from 1 to …, expiresInSeconds from 1 to …, and for a WALLET counterLines on MERCHANT_PAYABLES or FEE_REVENUE, each with an amount from 1, that add up to the amount. A hold on MERCHANT_PAYABLES has no counterLines. | Change the request. The same request gets the same answer. |
| `INVALID_MEMBERSHIP_ID` | 400 | banking-service, money-service, payment-service, remittance-service, wallet-service | Send the … as a member number. | Change the request. The same request gets the same answer. |
| `INVALID_MEMO` | 400 | payment-service | Send a memo of at most 500 characters. | Change the request. The same request gets the same answer. |
| `INVALID_MERCHANT` | 400 | payment-service | merchantId is the whole member number of a merchant. | Change the request. The same request gets the same answer. |
| `INVALID_MERCHANT_ID` | 400 | payment-service | Send the merchantId as the member number of a corporate member. | Change the request. The same request gets the same answer. |
| `INVALID_MERCHANT_IDS` | 400 | membership-service | Send ids as 1 to 200 membership ids separated by commas, without name, size or before. | Change the request. The same request gets the same answer. |
| `INVALID_MERCHANT_STATUS` | 400 | payment-service | Send a merchantStatus of ACTIVE or SUSPENDED. | Change the request. The same request gets the same answer. |
| `INVALID_OFFSET` | 400 | money-service | Send the offset kept for what the merchant owes as a whole number from 0 to the amount, or no offset. | Change the request. The same request gets the same answer. |
| `INVALID_ORDER` | 400 | shop-server | An order holds products of the shop, each once, in a quantity from 1 to 20. | Change the request. The same request gets the same answer. |
| `INVALID_ORDER_ID` | 400 | payment-service | Send an orderId of 1 to 64 letters, digits, '-' or '_'. | Change the request. The same request gets the same answer. |
| `INVALID_ORDER_NAME` | 400 | payment-service | Send an orderName of 1 to 100 characters. | Change the request. The same request gets the same answer. |
| `INVALID_OUTCOME` | 400 | wallet-service | Send the outcome REFUNDED or CHARGED. | Change the request. The same request gets the same answer. |
| `INVALID_OWNER_OF_HOLDS` | 400 | money-service | Send accountOwner once, as the number of a member or of a merchant, or not at all. / Send accountType once, as WALLET or MERCHANT_PAYABLES, or not at all. | Change the request. The same request gets the same answer. |
| `INVALID_PAGE` | 400 | every service, money-service, payment-service, remittance-service, wallet-service | Send size as a whole number from 1 to 200 and before as the nextBefore of the page before. | Change the request. The same request gets the same answer. |
| `INVALID_PAYER` | 400 | payment-service | Send the membershipId as a member number. | Change the request. The same request gets the same answer. |
| `INVALID_PAYMENT_ID` | 400 | money-service, payment-service | Send the paymentId as a payment number. | Change the request. The same request gets the same answer. |
| `INVALID_PERIOD` | 400 | payment-service | Send from and to as RFC 3339 instants, from before to. | Change the request. The same request gets the same answer. |
| `INVALID_PUBLIC_ID` | 400 | payment-service | Send the publicId of a payment once, as pay_ and 32 lowercase hex digits. | Change the request. The same request gets the same answer. |
| `INVALID_QUEUE_PAGE` | 400 | event-flow-service, membership-service, money-query-service, money-service, payment-service, remittance-service | Send size as a whole number from 1 to 200 and after as the nextAfter of the page before. | Change the request. The same request gets the same answer. |
| `INVALID_RANGE` | 400 | payment-service | from and to are days as YYYY-MM-DD in UTC, from not after to and at most 366 days apart. | Change the request. The same request gets the same answer. |
| `INVALID_RECEIVER` | 400 | remittance-service | The receiving member does not exist or is not valid. | Change the request. The same request gets the same answer. |
| `INVALID_RECONCILIATION_REQUEST` | 400 | money-service | Send freshness as strict or leave it out, at most once, and x-jaypay-deadline-ms as a whole number of milliseconds that leaves the time of a read of the ledger and two seconds more, or leave it out. | Change the request. The same request gets the same answer. |
| `INVALID_REFERENCE` | 400 | payment-service | Send a reference of at most 200 characters. | Change the request. The same request gets the same answer. |
| `INVALID_REFUND_CONTROLS` | 400 | payment-service | Send refundsEnabled as true or false, dailyAmountLimit as null or a whole number from 0 to …, and dailyCountLimit as null or a whole number from 0 to …. | Change the request. The same request gets the same answer. |
| `INVALID_REFUND_ID` | 400 | money-service | Send the refundId as the number of the refund. | Change the request. The same request gets the same answer. |
| `INVALID_REMITTANCE_TYPE` | 400 | remittance-service | Send a remittanceType of 0 for a member or 1 for a bank account. | Change the request. The same request gets the same answer. |
| `INVALID_REQUEST` | 400 | banking-service, money-service, payment-service, remittance-service | Send a JSON body with requestId, both bank accounts and moneyAmount. | Change the request. The same request gets the same answer. |
| `INVALID_REQUEST_ID` | 400 | banking-service, money-service, payment-service, remittance-service, wallet-service | Send a requestId of 1 to 64 letters, digits, '-' or '_'. | Change the request. The same request gets the same answer. |
| `INVALID_RETIREMENT` | 400 | money-service | `noticesExpected` is not a count of 0 or more, a digest is not 64 small hex digits, or `noticeEvidenceReference` is empty or longer than 500 characters. | Change the request. Nothing changed. |
| `INVALID_RETURN_URL` | 400 | payment-service | Send a returnUrl that starts with https://, or with http://localhost or http://127.0.0.1 for development. | Change the request. The same request gets the same answer. |
| `INVALID_SCOPES` | 400 | payment-service | Send scopes as a list of one or more of CHECKOUT, READ, REFUND and WEBHOOK, or leave scopes out for CHECKOUT, READ and REFUND. | Change the request. The same request gets the same answer. |
| `INVALID_SENDER` | 400 | remittance-service | The sending member does not exist or is not valid. | Change the request. The same request gets the same answer. |
| `INVALID_STATE` | 400 | banking-service, money-service | Send state as unresolved, the default, or all. | Change the request. The same request gets the same answer. |
| `INVALID_STATUS` | 400 | event-flow-service | Ask for the status IN_PROGRESS, SUCCEEDED or FAILED, or for none. | Change the request. The same request gets the same answer. |
| `INVALID_TOP_UP_STEP` | 400 | money-service | Send held as REFUSED_CHARGE or REFUND_UNCONFIRMED to hold, to release, or to credit from a hold, and no held to credit or to void a pending top-up. | Fix the body and send it again. |
| `INVALID_WALLET_TO_RECOUNT` | 400 | money-service | Send the membershipId of the wallet, as a string of digits without leading zeros. | Change the request. The same request gets the same answer. |
| `INVALID_WEBHOOK_URL` | 400 | payment-service | Send url as an https URL of at most 2048 characters without a user name or password. | Change the request. The same request gets the same answer. |
| `LEDGER_MISMATCH_FOUND` | 409 | money-service | The reconciliation of the ledger for this lift found a mismatch, so the block stays. Read the run, correct the ledger and send a new command. | Read the run of the answer in `GET /ledger/reconciliation/runs/{runId}`, correct the ledger, and send a new command under a new key. |
| `LEDGER_NOT_CONFIRMED` | 503 | remittance-service | The ledger did not confirm the transfer, so the remittance is not closed as paid. Close it again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `LEDGER_NOT_READ` | 503 | payment-service | The reconciliation of the ledger could not be read, so nothing was sent to the bank. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `LEDGER_NOT_READ_FOR_THE_LIFT` | 503 | money-service | The ledger was not read for this lift, so nothing was lifted. Send a new command under a new commandKey. | Send a new command under a new key. |
| `LEDGER_RECONCILIATION_BUSY` | 503 | money-service | Every connection money-service keeps for the reconciliation of the ledger was in use, so the ledger was not read. Send the request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `LEDGER_RECONCILIATION_TIMED_OUT` | 503 | money-service | The reconciliation of the ledger did not end within its time, so it gives no result. The run is kept as `TIMED_OUT`. Send the request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `MEMBERSHIP_ID_MISMATCH` | 400 | membership-service | The body names another membership than the path. Send the id of the path, or none. | Change the request. The same request gets the same answer. |
| `MEMBERSHIP_ID_REQUIRED` | 400 | membership-service | Send the id of the membership to change. | Change the request. The same request gets the same answer. |
| `MEMBERSHIP_MUST_STAY_VALID` | 400 | membership-service | A membership cannot be made invalid, so nothing changed. | Change the request. The same request gets the same answer. |
| `MEMBERSHIP_NOT_CONFIRMED` | 503 | banking-service, money-service, payment-service, remittance-service | The member could not be checked, so nothing was registered. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `MEMBERSHIP_NOT_FOUND` | 404 | banking-service, membership-service | No membership has the id …. | Check the id. |
| `MEMBERSHIP_NOT_VALID` | 409 | banking-service | The member is not valid, so nothing was registered. | Read the record again before another attempt. Nothing changed. |
| `MERCHANT_MONEY_HELD` | 409 | money-service | The payout takes what an open hold set aside of what the merchant is owed, so it was not recorded. / The refund takes what an open hold set aside of what the merchant is owed, so it was not recorded. / The adjustment takes what an open hold set aside of what the merchant is owed, so it was not recorded. | Read the record again before another attempt. Nothing changed. |
| `MERCHANT_NOT_FOUND` | 404 | payment-service | The merchantId names no merchant. | Check the id. |
| `MERCHANT_SUSPENDED` | 400 | payment-service | The merchant is switched off and takes no payments. | Change the request. The same request gets the same answer. |
| `MESSAGE_BEING_SENT` | 409 | money-service | A sender has this message right now, so it was not cancelled. Send the request again in a minute. | Read the record again before another attempt. Nothing changed. |
| `MESSAGE_ID_INVALID` | 400 | money-query-service | A message id is a UUID. | Change the request. |
| `MESSAGE_IS_NO_NOTICE` | 409 | money-service | Only the notice of a credited top-up on its way to Kafka is set aside. Cancel a call of a top-up instead. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `MESSAGE_NOT_SET_ASIDE` | 409 | money-service | No notice with this id is set aside, or it waits to be sent again already, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `MESSAGE_IS_NO_CALL` | 409 | money-service | Only a call of a top-up to membership-service or banking-service is cancelled, because the deadline of the top-up finishes its work. Nothing else would tell what this message tells, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `MESSAGE_NOT_WAITING` | 409 | money-service | No message with this id waits to be sent, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `MONEY_SUM_NOT_CONFIRMED` | 503 | money-aggregation-service | A service the sum is read from did not answer. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `NAME_REQUIRED` | 400 | membership-service | Send a name that is not blank. | Change the request. The same request gets the same answer. |
| `NAME_TOO_LONG` | 400 | membership-service | Send a name of at most 255 characters. | Change the request. The same request gets the same answer. |
| `NOTICES_CHANGED` | 409 | money-service | The notices sent again are not the set the evidence was checked against: their count or digest changed. Nothing changed. | Read `GET /money/top-up-retirement/notices` again, check their evidence again and send the new count and digests. |
| `NOT_CONFIRMED` | 503 | wallet-service | Another service did not answer, so the action is not confirmed. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `NOT_ENOUGH_AVAILABLE` | 409 | money-service | The account has less available than the amount: its balance less what its open holds set aside. | Read the record again before another attempt. Nothing changed. |
| `NOT_HELD_ON_THE_LEDGER` | 409 | money-service, wallet-service | The ledger does not hold the amount of this top-up, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `NOT_IN_REVIEW` | 409 | money-service, payment-service, remittance-service, wallet-service | No top-up with this requestId waits for review, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `NOT_REFUNDABLE` | 409 | money-service | The refundedRequestId names no decrease that succeeded and is not refunded under another requestId, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `NOT_THE_AMOUNT_OF_THE_PAYOUT` | 409 | money-service | The amount is not what the payout of this payment sent to the bank. | Read the record again before another attempt. Nothing changed. |
| `NOT_THE_MERCHANT_OF_THE_PAYOUT` | 409 | money-service | The payout of this payment went to another merchant. | Read the record again before another attempt. Nothing changed. |
| `NOT_YOUR_MEMBERSHIP` | 403 | every service | You are signed in as another member. | Do not send it again as the same caller. |
| `NOT_YOUR_MERCHANT` | 403 | payment-service | The API key belongs to another merchant. | Do not send it again as the same caller. |
| `NO_BANK_CLAIM` | 409 | money-service | No refund ahead of the bank waits for the answer of this transfer. | Read the record again before another attempt. Nothing changed. |
| `NO_WALLET_TO_RECEIVE` | 409 | money-service | The member who paid cannot receive money any more, so the refund was not recorded. | Read the record again before another attempt. Nothing changed. |
| `OFFSET_OVER_THE_RECEIVABLE` | 409 | money-service | The merchant owes less than the offset, so the payout was not recorded. | Read the record again before another attempt. Nothing changed. |
| `OLD_TOP_UP_NOT_CONFIRMED` | 503 | wallet-service | Whether money-service used this requestId could not be checked, so nothing changed. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `ORDER_ID_REUSED` | 409 | payment-service | This orderId already has a checkout session with another amount, orderName or returnUrl. | Read the record again before another attempt. Nothing changed. |
| `ORDER_NOT_FOUND` | 404 | shop-server | The shop holds no order with this id. | Check the id. |
| `PASSWORD_REFUSED` | 400 | membership-service | Keycloak refused the password, with the reason of its password policy as the message. | Change the request. The same request gets the same answer. |
| `PASSWORD_REQUIRED` | 400 | membership-service | Send a password. | Change the request. The same request gets the same answer. |
| `PAYMENT_BEING_CLOSED` | 409 | payment-service | A staff member started to close this payment and the close did not finish, so the request does not debit. Read the payment again later. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT` | 409 | money-service | The debit under this debitRequestId paid another merchant, so the payout was not recorded. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_DEBIT_NOT_IN_LEDGER` | 409 | money-service | The ledger holds no debit of a payment under this debitRequestId, so the payout was not recorded. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` | 409 | money-service | The debit under this debitRequestId owes the merchant another amount, so the payout was not recorded. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_DEBIT_OF_ANOTHER_FEE` | 409 | money-service | The debit under this debitRequestId took another fee, so the payout was not recorded. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_DEBIT_OF_ANOTHER_PAYER` | 409 | money-service | The debit under this debitRequestId took the money of another member, so the refund was not recorded. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_NOT_CONFIRMED` | 503 | payment-service, shop-server | The wallet did not confirm the payment. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `PAYMENT_NOT_FOUND` | 404 | payment-service | No payment of the merchant has this paymentId. | Check the id. |
| `PAYMENT_NOT_HELD_BY_THE_LEDGER` | 409 | payment-service | No paid payment with this id of a merchant that is switched on waits because the ledger refused its payout, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_NOT_PAID` | 409 | payment-service | Only a paid payment can be settled. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_REFUNDED_OTHERWISE` | 409 | money-service | The debit of this payment was given back whole through /money/refund, so the refund was not recorded. | Read the record again before another attempt. Nothing changed. |
| `PAYMENT_STATUS_UNKNOWN` | 400 | payment-service | Send the status REQUESTED, PAID, FAILED or SETTLED. | Change the request. The same request gets the same answer. |
| `PAYOUT_BLOCK_HELD_FOR_THE_HANDOVER` | 409 | money-service | The block came from a stop that is handed over, and the payout control is not enforced yet, so it is not lifted before the handover ends. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_BLOCK_NOT_FOUND` | 404 | money-service | No block of the payouts has this blockId. | Check the id. |
| `PAYOUT_BLOCK_NOT_OF_STAFF` | 409 | money-service | Staff lift only a block that staff opened. A block of the ledger or of missing evidence is lifted by a reconciliation of the ledger. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_BLOCK_NOT_OF_THE_LEDGER` | 409 | money-service | A reconciliation of the ledger lifts only a block that a mismatch of the ledger opened. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_BLOCK_NOT_OPEN` | 409 | money-service | The block was lifted before. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_COMMAND_NOT_COMMITTED` | 503 | money-service | The control row of the payouts was not given in time, so the command was not committed and nothing changed. Send it again under the same commandKey. | Send the same request again. |
| `PAYOUT_COMMAND_NOT_FOUND` | 404 | money-service | No command of the payout control was kept under this commandKey. | Check the id. |
| `PAYOUT_CONTROL_ALREADY_ENFORCED` | 409 | money-service | The payout control is enforced already, so nothing is imported and no other handover activates it. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_CONTROL_NOT_FOR_THIS_SERVICE` | 403 | money-service | Only the service that pays merchants out reads the payout control and stops or lifts payouts. | Do not send it again as the same caller. |
| `PAYOUT_CONTROL_NOT_READ` | 503 | money-service | The control row of the payouts was not read, so no payout was recorded. Send the same request again. An adjustment of the ledger, the settlement of a direct top-up and the recount of a balance row answer it too when the row was not held within 5 seconds, and then nothing was changed. | Send the same request again. |
| `PAYOUT_LIFT_IN_PROGRESS` | 429 | money-service | Another lift of a block of the ledger reads the ledger on this instance, so this command was not recorded and nothing changed. Send it again after the seconds of Retry-After. | Send the same request again after the seconds of `Retry-After`. |
| `PAYOUT_LIFT_NOT_ENDED` | 409 | money-service | The reconciliation of the ledger for this lift has not ended, so nothing is lifted yet. Send the same commandKey again shortly to read its answer. | Send the same request again shortly. |
| `PAYOUTS_ALREADY_STOPPED` | 409 | payment-service | A stop of these payouts is in force, so nothing changed. Lift it first to stop them for another reason. | Read the record again before another attempt. Nothing changed. |
| `PAYOUTS_BLOCKED` | 409 | money-service | A block of the payouts of this merchant or of every payout is open, so the payout was not recorded. Send the same request again after the block is lifted. | Read `GET /ledger/payout-control` for the open blocks. Send the same request again after they are lifted. |
| `PAYOUTS_NOT_STOPPED` | 409 | payment-service | Settlement pays out, so there is no stop to lift. | Read the record again before another attempt. Nothing changed. |
| `PAYOUTS_STOPPED` | 409 | payment-service | Settlement pays nothing out until a settlement manager lifts the payout stop, so nothing was sent to the bank. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_NOT_CONFIRMED` | 409 | money-service | The ledger holds no confirmed payout of this payment, so a second transfer is not booked yet. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_NOT_PAID` | 409 | payment-service | The bank has not paid this payment out, so only the settlement run settles it. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_NOT_RECORDED` | 409, 503 | money-service, payment-service | The payout of this paymentId was not recorded, so nothing was confirmed. Record it first. | Read the record again on 409. Send the same request again on 503. |
| `PAYOUT_NOT_WAITING` | 409 | payment-service | No payout with this id waits in the state this action takes, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_RECORDED` | 409 | money-service | The payout of this payment is recorded, so the refund was not recorded. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_RECORDED_OTHERWISE` | 409 | money-service | The payout of this paymentId was already recorded for another merchant or amount. | Read the record again before another attempt. Nothing changed. |
| `PAYOUT_STATUS_UNKNOWN` | 400 | payment-service | Send the status UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID or CLOSED_BUT_PAID as a query parameter. | Change the request. The same request gets the same answer. |
| `PENDING_ACCOUNT_NOT_FOUND` | 404 | membership-service | No member with this id waits for its account. Its sign-up finished or was undone. | Check the id. |
| `READ_MODEL_NOT_ANSWERING` | 503 | payment-service | ClickHouse, which holds the copies the reports read, did not answer. Nothing in PostgreSQL is affected. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `REASON_CODE_UNKNOWN` | 400 | payment-service | Send the reasonCode SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST or OTHER. | Change the request. The same request gets the same answer. |
| `REASON_REQUIRED` | 400 | payment-service | Send the reason for this change, 1 to 1000 characters. | Change the request. The same request gets the same answer. |
| `RECONCILE_EVERY_OUT_OF_RANGE` | 400 | payment-service | Send everySeconds as a whole number of seconds from … to …. | Change the request. The same request gets the same answer. |
| `RECONCILE_EVERY_UNCHANGED` | 409 | payment-service | The reconciliation of each merchant already runs on this schedule, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `RECONCILIATION_ALGORITHM_NOT_SUPPORTED` | 409 | money-service | This instance reconciles the ledger with an algorithm that the payout control does not accept, so nothing was lifted. Send a new command once every instance runs the same release. | Send a new command under a new key once every instance runs the same release. |
| `RECONCILIATION_BUSY` | 429 | money-service | Too many reconciliations of the ledger are asked for, or none can start before the deadline of this request. Ask again after the seconds of Retry-After. | Send the same request again after the seconds of `Retry-After`. |
| `RECONCILIATION_NOT_A_PROOF` | 409 | money-service | The reconciliation of the ledger for this lift did not both pass and find nothing, so it lifts nothing. The block stays. | Read the run of the answer. Nothing changed. |
| `RECONCILIATION_RUN_NOT_FOUND` | 404 | money-service | No reconciliation of the ledger has this id. | Check the id. |
| `RECORD_NOT_OPEN` | 409 | money-query-service, event-flow-service | This parked record was processed again or closed before. | Do not send it again. |
| `RECORD_NOT_PARKED` | 404 | money-query-service, event-flow-service | No record of this partition and offset was parked. | Do not send it again. Read the list for the topic, the partition and the offset. |
| `RECORD_STILL_REFUSED` | 409 | money-query-service, event-flow-service | The handler still does not take this record. Its row holds the new error. | Fix the cause the row names and send it again, or close the record. |
| `RECHARGE_NOT_KEPT` | 404 | money-query-service | No recharge with this message id was kept to wait for an address. | Do not send it again. Read the list for the message id. |
| `RECHARGE_NOT_WAITING` | 409 | money-query-service | This recharge no longer waits: it was added to the region total or closed before. | Do not send it again. |
| `RECORD_BUSY` | 503 | every service | Another request was changing the same record. Send the request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `REFUNDED_BY_THE_BANK` | 409 | money-service, wallet-service | The bank refunded this top-up, so it cannot be settled as charged and nothing changed. | Read the record again before another attempt. Nothing changed. |
| `REFUND_APPROVER_IS_REQUESTER` | 409 | payment-service | Another operator approves a refund than the one who asked for it. | Read the record again before another attempt. Nothing changed. |
| `REFUND_EVIDENCE_CONFLICTS` | 409 | money-service, wallet-service | The bank said both that the refund finished and that it was refused, so nothing changed and no action settles this top-up. | Read the record again before another attempt. Nothing changed. |
| `REFUND_EVIDENCE_REQUIRED` | 409 | payment-service | A refund to a payer without a wallet is acted on with a reference to its evidence. | Read the record again before another attempt. Nothing changed. |
| `REFUND_IN_PROGRESS` | 409 | payment-service | A refund of the payment is open or the payment is refunded in full, so it is not settled. | Read the record again before another attempt. Nothing changed. |
| `REFUND_MEMO_REQUIRED` | 400 | payment-service | A staff member sends the reason for the refund as its memo. | Change the request. The same request gets the same answer. |
| `REFUND_NOT_CONFIRMED` | 503 | remittance-service | money-service did not answer whether it still refuses the refund, so the refused refund is not closed. Close it again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `REFUND_NOT_RELEASED` | 409 | wallet-service | The bank finished the refund and the ledger did not release what it holds. The answer of the bank is recorded, and this top-up is resolved as CHARGED no more. Ask again once the ledger can release it. | Ask again once money-service answers. The answer of the bank is kept. |
| `REFUND_NOT_SETTLED` | 409 | money-service, wallet-service | The bank has not said for good what became of the refund, so nothing changed. Ask the bank again. | Read the record again before another attempt. Nothing changed. |
| `REFUND_NOT_WAITING` | 409 | payment-service | No refund with this id waits for staff in a state that takes this action, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `REFUND_OVER_THE_FEE` | 409 | money-service | The refunds of this payment would give back more fee than its debit took, so the refund was not recorded. | Read the record again before another attempt. Nothing changed. |
| `REFUND_OVER_THE_PAYMENT` | 409 | money-service | The refunds of this payment would give back more than its debit took, so the refund was not recorded. | Read the record again before another attempt. Nothing changed. |
| `REFUND_REASON_UNKNOWN` | 400 | payment-service | Send the reason REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT or MERCHANT_REQUEST. | Change the request. The same request gets the same answer. |
| `REFUND_RECORDED_OTHERWISE` | 409 | money-service | The refund of this paymentId and refundId was already recorded with other fields. | Read the record again before another attempt. Nothing changed. |
| `REFUND_STATUS_UNKNOWN` | 400 | payment-service | Send the status REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED or NO_WALLET_TO_RECEIVE as a query parameter. | Change the request. The same request gets the same answer. |
| `REGISTERED_ACCOUNT_NOT_CONFIRMED` | 503 | money-service, wallet-service | The registered bank account could not be checked, so nothing changed. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `REMITTANCE_ARRIVED` | 409 | remittance-service | The money already arrived at the receiver, so the sender is not refunded. The remittance is completed now. | Read the record again before another attempt. Nothing changed. |
| `REMITTANCE_NOT_CONFIRMED` | 503 | remittance-service | The wallet did not confirm the remittance. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `REQUEST_ID_REUSED` | 409 | banking-service, money-service, payment-service, remittance-service, wallet-service | This requestId was already used for a different transfer. | Read the record again before another attempt. Nothing changed. |
| `RESERVED_LESS_THAN_THE_HOLD` | 409 | money-service | The wallet reserves … and the hold sets aside …. Count what the wallet reserves again, then release the hold. / The account reserves … and the hold sets aside …. Count the balance row of the account again, then release the hold. | Read the record again before another attempt. Nothing changed. |
| `RESERVED_NOT_DIFFERENT` | 409 | money-service | The wallet reserves what its open holds set aside. Nothing was changed. | Read the record again before another attempt. Nothing changed. |
| `RETIREMENT_UNREADABLE` | 503 | money-service | The retirement of the old top-ups and what is left of them could not be read. | Read it again later. Take no step that needs it until it answers. |
| `REVIEW_ACTION_NOT_FINISHED` | 409 | money-service, wallet-service | Another action on this top-up has not finished, so nothing changed. | Read the record again before another attempt. Nothing changed. |
| `REVIEW_ACTION_RUNNING` | 409 | wallet-service | Another action on this top-up has not ended, so nothing changed. Send the request again in five minutes. | Read the record again before another attempt. Nothing changed. |
| `REVIEW_OUTCOME_UNKNOWN` | 400 | money-service | Send the outcome REFUNDED, when the bank refunded the charge or never made it, or CHARGED, when the bank kept it. | Change the request. The same request gets the same answer. |
| `REVIEW_REASON_CODE_UNKNOWN` | 400 | every service | Send the reasonCode SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST or OTHER. | Change the request. The same request gets the same answer. |
| `REVIEW_REASON_REQUIRED` | 400 | every service | Send the reason for this action, 1 to 1000 characters. | Change the request. The same request gets the same answer. |
| `REVIEW_REFERENCE_REQUIRED` | 400 | every service, payment-service, remittance-service | Send the reference of the evidence, 1 to 200 characters. An action on money without the bank needs it at every amount. | Change the request. The same request gets the same answer. |
| `SERVICE_BUSY` | 503 | every service | The service works on as many requests as it does at once. Send the request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `SERVICE_KEYS_NOT_READ` | 503 | every service | This service could not read the signing keys of the cluster. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `SERVICE_NAME_MISMATCH` | 403 | every service | X-JayPay-Service names another service than the token of the caller. | Do not send it again as the same caller. |
| `SERVICE_NOT_NAMED` | 403 | every service | Name the calling service in X-JayPay-Service, or act through the admin console, the settlement site or the customer site. | Do not send it again as the same caller. |
| `SERVICE_TOKEN_INVALID` | 401 | every service | The token of the calling service is not signed by the cluster for this service, or it expired. | Send a valid key or sign in again. |
| `SERVICE_TOKEN_MISSING` | 401 | every service | Send the token of the calling service in X-JayPay-Service-Token. | Send a valid key or sign in again. |
| `SESSION_ALREADY_APPROVED` | 409 | payment-service | Another payment already took this checkout session. | Read the record again before another attempt. Nothing changed. |
| `SESSION_EXPIRED` | 409 | payment-service | The checkout session expired before it was approved. The merchant opens another one. | Read the record again before another attempt. Nothing changed. |
| `SESSION_MISMATCH` | 409 | shop-server | This is not the checkout session of the order. The order is not completed. | Read the record again before another attempt. Nothing changed. |
| `SESSION_NOT_FOUND` | 404 | payment-service | No checkout session has this id. | Check the id. |
| `SETTLEMENT_OUTCOME_UNKNOWN` | 400 | money-service | Send the outcome RECEIVED_BY_THE_BANK, when the statement of the bank shows the money, or WRITTEN_OFF, when the money never came. | Change the request. The same request gets the same answer. |
| `SIGN_UP_IN_PROGRESS` | 409 | membership-service | Another sign-up with this email address went on at the same moment. Sign in, or send the request again. | Read the record again before another attempt. Nothing changed. |
| `SITE_HEADER_NOT_FROM_GATEWAY` | 403 | every service | Only the gateway marks a request of the customer site and names its member. | Do not send it again as the same caller. |
| `STAFF_HEADER_NOT_FROM_GATEWAY` | 403 | every service | Only the gateway names a staff member, their roles and their groups. | Do not send it again as the same caller. |
| `STAFF_NOT_NAMED` | 403 | every service, payment-service | Act through the admin console or the settlement site, which name the staff member who acts. | Do not send it again as the same caller. |
| `STALE_EVIDENCE` | 409 | money-service | The payout control changed since it was read for this lift, so nothing was lifted. Read it again and send a new command. | Read `GET /ledger/payout-control` again and send a new command under a new key. |
| `STATEMENT_NOT_FOUND` | 404 | banking-service | No statement of the bank is kept for this day. | Check the id. |
| `STATEMENT_PERIOD_REQUIRED` | 400 | payment-service | Send from and to, at most … days apart. | Change the request. The same request gets the same answer. |
| `STATEMENT_PERIOD_TOO_LONG` | 400 | payment-service | Send from and to at most … days apart. | Change the request. The same request gets the same answer. |
| `STATEMENT_TOO_LONG` | 400 | payment-service | The period holds more than … lines. Ask for a shorter period. | Change the request. The same request gets the same answer. |
| `STATISTICS_PERIOD_REQUIRED` | 400 | payment-service | Send from and to, at most … days apart. | Change the request. The same request gets the same answer. |
| `STATISTICS_PERIOD_TOO_LONG` | 400 | payment-service | Send from and to at most … days apart. | Change the request. The same request gets the same answer. |
| `STATISTICS_UNIT_UNKNOWN` | 400 | payment-service | Send unit once, as DAY, WEEK or MONTH. | Change the request. The same request gets the same answer. |
| `TIME_ZONE_UNKNOWN` | 400 | payment-service | Send timeZone once, as an IANA time zone name such as Asia/Seoul or UTC. | Change the request. The same request gets the same answer. |
| `TOO_MANY_WEBHOOK_ENDPOINTS` | 409 | payment-service | A merchant has at most … enabled webhook endpoints. Disable one first. | Read the record again before another attempt. Nothing changed. |
| `TOP_UPS_MOVED` | 409 | money-service | wallet-service starts the top-ups now. money-service only finishes the ones it started, and nothing changed. | Do not send it again to money-service. Send the top-up through the gateway, which reaches wallet-service. |
| `TOP_UPS_NOT_CLOSED` | 409 | money-service | money-service still starts top-ups, so its old top-ups are not retired. Nothing changed. | Close the admission, step 6 of the handover, then ask again. |
| `TOP_UPS_NOT_DRAINED` | 409 | money-service | Work of the old top-ups is left, which `drain` of the answer counts. Nothing changed. | Finish that work, then ask again. |
| `TOP_UPS_NOT_FOR_THIS_SERVICE` | 403 | money-service | Only the service that runs top-ups moves the ledger for one or asks for one. | Do not send it again as the same caller. |
| `TOP_UPS_NOT_OPEN` | 409 | money-service, wallet-service | money-service does not take the steps of a top-up from another service, or wallet-service does not start top-ups: `LEDGER_TOP_UPS_OPEN` or `WALLET_TOP_UPS_OPEN` is not `true` there, which every environment sets since the handover. | Do not send it again until the operator sets the switch. |
| `TOP_UPS_RETIRED` | 409 | money-service | The old top-ups of money-service were retired, so no action of staff starts their work again. Nothing changed. | Do not send it again. Report it when a top-up of money-service still needs a person. |
| `TOP_UP_HAS_NO_DEADLINE` | 409 | money-service | The top-up of this message runs and has no deadline, so nothing would end it once the call is cancelled. Nothing changed. | Read the record again before another attempt. Nothing changed. |
| `TOP_UP_NOT_FOUND` | 404 | money-service, wallet-service | The ledger has no top-up with that requestId. | Check the id. A credit, a void or the hold of a refused charge takes a top-up the ledger has not seen. |
| `TOP_UP_OPENED_ELSEWHERE` | 409 | money-service | Another flow of money-service recorded this requestId, so only that flow moves it, and the ledger is unchanged. | Do not send it again with this requestId. |
| `TOP_UP_OWNED_ELSEWHERE` | 409 | money-service, wallet-service | Another service opened this top-up and settles it, so nothing changed here. | Read the record again before another attempt. Nothing changed. |
| `TOP_UP_STEP_REFUSED` | 409 | money-service | The top-up is in a state this step does not follow, and the ledger is unchanged. | Read the status in the answer and take the step that follows it. |
| `TRANSFER_NEVER_SENT` | 409 | remittance-service | banking-service has no record of the transfer, so it never reached the bank and the remittance is not closed as paid. The sweep sends the transfer under the same request id. | Read the record again before another attempt. Nothing changed. |
| `TRANSFER_NOT_CANCELLED` | 503 | payment-service | banking-service could not cancel the transfer of the payout or close it as not paid, so nothing was closed. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `TRANSFER_NOT_CONFIRMED` | 503 | banking-service | The bank did not confirm the transfer. Send the same request again. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `UNPAID_REASON_UNKNOWN` | 400 | payment-service | Send reason as one of the reasons the list of the unpaid payments answers, or leave it out for every reason. | Change the request. The same request gets the same answer. |
| `VALID_REQUIRED` | 400 | banking-service | Send valid as true or false. | Change the request. The same request gets the same answer. |
| `VIEW_NOT_OPEN` | 403 | payment-service | Your settlement role or your groups do not open this view of the settlement site. | Do not send it again as the same caller. |
| `VIEW_NOT_REGISTERED` | 403 | payment-service | No view of the settlement site holds this route, so nobody may call it. | Do not send it again as the same caller. |
| `VOID_NOT_CONFIRMED` | 503 | payment-service, remittance-service | money-service did not say what became of the debit, so the payment stays in review. Close it again once money-service answers. | Send the same request again, after the seconds of `Retry-After` when the answer has the header. |
| `WALLET_NOT_FOUND` | 404 | money-service | That member has no wallet. | Check the id. |
| `WEBHOOK_DELIVERY_NOT_FOUND` | 404 | payment-service | No webhook delivery of the merchant has this id. | Check the id. |
| `WEBHOOK_DELIVERY_PENDING` | 409 | payment-service | The delivery is still tried. Resend it after it succeeds or fails. | Read the record again before another attempt. Nothing changed. |
| `WEBHOOK_ENDPOINT_DISABLED` | 409 | payment-service | The webhook endpoint is disabled. Add a new endpoint instead. | Read the record again before another attempt. Nothing changed. |
| `WEBHOOK_ENDPOINT_NOT_FOUND` | 404 | payment-service | The merchant has no webhook endpoint with this id. | Check the id. |
| `WEBHOOK_URL_NOT_HTTPS` | 400 | payment-service | Send a webhook URL that starts with https://. | Change the request. The same request gets the same answer. |
| `WEBHOOK_URL_NOT_PUBLIC` | 400 | payment-service | Send a webhook URL whose host is a public name or address, not a private, loopback or link-local one. | Change the request. The same request gets the same answer. |

## Codes of the gateway

The gateway answers these itself, before a request reaches a service.

| Code | Status | Meaning | What the caller does |
| --- | --- | --- | --- |
| `UNAUTHENTICATED` | 401 | The request has no valid token of the realm of the site. | Sign in again. |
| `FORBIDDEN` | 403 | The token lacks the role of the route or names another audience. | Do not send it again as the same person. |

## Answers without a code of this page

- A refund that was refused answers 409 with the reason of the refusal as `error` and the refund in the body. [Refund](flow-states.md#refund) lists the reasons.
- A path no route holds, a content type that is not JSON and a failure nobody expected answer 404, 415 and 500 in an error body of their own, with `timestamp`, `status`, `error` and `path`.
