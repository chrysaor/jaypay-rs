# traffic-generator posted its credentials to whatever address the sign-in page named

## What happened

traffic-generator reached `develop` with [#136](https://github.com/chrysaor/jaypay-rs/pull/136). It signs in like a browser: it reads the sign-in page of Keycloak and posts the account and its password to the address in the `action` of the form. The read of the 0.12.0 changes before the release found that it did not check that address. No release held the code, and no page with another address was ever served.

## Cause

Keycloak writes the public address of the site into the form, which a pod cannot reach, so the generator replaced that prefix with the address of the gateway inside the cluster. The code handled the prefix it expected and passed every other address through:

- an address on another host was used as it was
- an address that only started with the same text, such as `http://localhost:8090.example.org/`, lost the prefix and was joined to the gateway address, which names another host again

The password of the traffic members and of the staff operator would have gone to that host.

## Fix

The action has to start with the public address followed by `/realms/<realm>/`. Anything else ends the sign-in as a failure before a request is sent.

## Why the checks missed it

The tests of the sign-in used a Keycloak that always answers with the expected address. No test served a page that names another one.

## What changed so it is caught next time

- `tests/sign_in.rs` has a second server that records what it receives and a Keycloak whose form names it. The test fails when anything arrives there.
- A unit test lists the addresses that must be refused: another host, the same text as a prefix of another host, the same text as user info, another realm, a path outside the realms and a relative path.
