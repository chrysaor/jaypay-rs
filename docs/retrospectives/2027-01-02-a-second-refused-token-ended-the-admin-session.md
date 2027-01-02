# A second refused token ended the admin session

## What happened

After refreshing a staff session, the admin console could retry a request with the same access token that had just received a 401. A second refusal signed the staff member out. The local Chromium rehearsal reproduced this in five of five runs after a timer refresh and five of five runs after a refresh triggered by a 401. [#1291](https://github.com/chrysaor/jaypay-rs/issues/1291)

## Cause

The refresh callback captured the new token object. React Query's structural sharing could copy that object when updating the session cache. The callback compared object identity and treated the current session as one that had already been refreshed. It returned the cached access token without asking the sign-in server for another one.

## Fix

Disable structural sharing for the staff session query so the cache keeps the same token object the callback captured. Concurrent requests can still share the same refresh.

## Why the checks missed it

The existing tests covered a single refresh and a request refused while an earlier refresh was in flight. They did not exercise a refusal of the access token issued by a completed refresh.

## What changed so it is caught next time

The regression test sends a later request with a refreshed token, refuses it and checks that the console renews again, retries with the newly issued token and stays signed in.
