# A short registry response stopped checks for other images

## What happened

In a local rehearsal, a registry response ended one byte early. Checking the release proof raised an exception before the other images could proceed.

## Cause

Python raises `http.client.IncompleteRead` when the response ends before the declared length. The proof check handled `OSError`, but this exception belongs to the separate `HTTPException` family.

## Fix

Treat an HTTP protocol error as missing proof for the affected image. Require fresh proof before its claim can proceed.

## Why the checks missed it

The registry fixture returned a complete response even when its digest was wrong. Reading the body always succeeded.

## What changed so it is caught next time

The fixture can now interrupt the read. The unit test requires the verifier to return no proof. `make runtime-image-health` checks that the other image can proceed and that a later successful check releases the hold.
