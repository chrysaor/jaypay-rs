# A revoked API key opened a checkout session

## What happened

`POST /checkout/sessions` answered a session to a key whose revocation was already committed, when the revocation came between the check of the key and the write of the session. An order sent again was answered its session the same way. An outside review of the architecture named it on 2027-01-01 and a test reproduced it. No money moves by a session: the payer approves the payment.

## Cause

The key was read in one statement, and the session was written in another with its own connection. Nothing held the key between the two.

## Fix

The transaction that stores the session first reads the key with `FOR SHARE`, with its merchant, its scope and that it is not revoked. The revocation takes the same row `FOR UPDATE`, so one of the two comes first. Sessions of one key share the lock and do not wait for each other.

## Why the checks missed it

The tests revoked a key and then used it, one after the other. None held a request between its two statements.

## What changed so it is caught next time

`tests/key_revoked_at_once.rs` holds a request by a table lock and revokes the key from a second instance, in both orders and for an order sent again.
