# A Dev replay passed without the payment port

## What happened

In a simulated Dev rollout one EndpointSlice listed only the management port. Both Pods appeared ready and their scrapes succeeded. The replay returned PASS even though the slice had no HTTP port for payments. The exercise moved no traffic.

## Cause

The observer compared Pod identities, addresses and readiness with each slice. It ignored the ports that the slice advertised.

## Fix

Check the names, numbers and protocols of both [payment Service ports](../../deploy/charts/service/templates/service.yaml) on every slice. Port order can vary. This checks the supplied list only. It cannot prove that a request reached a Pod.

## Why the checks missed it

The successful fixture omitted the entire port list. The tests changed endpoint membership and readiness while leaving that omission in place.

## What changed so it is caught next time

Split the two Pods across slices. Keep the first slice valid and reverse the ports on the second. Expect PASS, then expect HOLD for missing, repeated or incorrect ports on the second slice.
