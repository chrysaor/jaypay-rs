# Vault lost the token of membership-service after a restart

## What happened

`make smoke` failed on 2026-12-07 with `membership-service could not read its key`, and the Vault container was `unhealthy`. Vault had restarted on a busy host. It wrote the key and the policy again, created the token of membership-service, and its log said 14 ms later `expiration: revoked lease: lease_id=auth/token/create/...`. The token was gone, the script that writes it had ended without an error, and membership-service could not read its key until Vault was restarted by hand.

## Cause

Vault revokes a token when a request authenticates with it at the moment it is created. membership-service asks Vault with that token while Vault is down and after it comes back, so a request can arrive at that moment. `infra/docker/vault/encryption-key.sh` created the token once and did not look at it again.

## Fix

The script looks the token up a second after it creates it, creates it again when Vault did not keep it, and fails when Vault never keeps it.

The fault was reproduced first with the same image: three loops read the key with the token while the script ran. A slow CPU alone, and the health check alone, did not lose the token in 9 runs. With the three loops the old script lost it in 1 of 6 runs. The new script saw the token revoked in 3 of 14 runs and held it at the end of all 14.

## Why the checks missed it

`make smoke` restarts Vault and waits for the key, and it passed every time before, because the window is a few milliseconds. It opened on a host with a load above 40, where membership-service retried for longer.

## What changed so it is caught next time

`scripts/test_vault_encryption_key.py` runs the script with a `vault` that drops the token after it is created and expects a second creation, and a failure when the token is never kept.

## What an operator does with a cluster that ran the code

When membership-service answers 503 for the key and the log of Vault holds `revoked lease: lease_id=auth/token/create`, restart Vault once. The key itself is not lost: Vault writes it again from `ENCRYPTION_KEY` at each start.
