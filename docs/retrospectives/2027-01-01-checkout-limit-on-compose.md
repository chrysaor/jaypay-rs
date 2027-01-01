# The developer site described a checkout limit on Compose

## What happened

A merchant reading the local guide could expect the gateway to reject checkout request 121 in a minute. Compose has no such limit.

## Cause

The guide gave the Kubernetes limit without naming the environment. The getting started page also repeated the number directly.

## Fix

Both pages share the explanation and the value checked against the gateway chart. The guide separates the documentation address from the API address and identifies the key the merchant sends.

## Why the checks missed it

The reference test compared the number with the chart. It did not read the explanation on either page.

## What changed so it is caught next time

The developer site tests read both pages and check the scope of the limit, the two local addresses, the hosted API address and the credential.
