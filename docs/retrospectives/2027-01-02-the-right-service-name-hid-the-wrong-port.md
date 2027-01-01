# The right service name hid the wrong port

## What happened

In a local Dev comparison, a service and its job could use the management port 9080 instead of the application port 8080. Both passed. Changing HTTP to HTTPS or dropping port 8080 also passed.

## Cause

The comparison kept only the host after parsing each destination. The projected token audience stayed correct even when the workload would contact the wrong listener.

## Fix

Compare the scheme, host, effective port and base path for each destination. The client appends routes to that path. Reject credentials, queries and fragments. Keep the host as the token audience and token path.

## Why the checks missed it

The existing checks rejected invalid schemes and out-of-range ports. The six original substitutions used valid URLs. Review also reproduced a change of base path.

## What changed so it is caught next time

The tests change each workload independently and require rejection without printing its URL. Explicit default ports and implicit defaults still match.
