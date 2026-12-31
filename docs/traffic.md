# Traffic

Keeps three members of its own topping up, sending money and paying, so that a stack nobody uses still fills its dashboards, logs, traces and the event flow of the admin console. It runs in Compose and in the environments local and dev, not in prod.

## What it does

At the start it signs up the members `traffic-first@example.com`, `traffic-second@example.com` and `traffic-shop@example.com` with the address `Traffic`, links a bank account to each of the three right after its sign-up, because a member takes part in money only once it has registered one, signs in as the staff operator to make the shop corporate, because a member cannot do that itself, and has the shop apply as a merchant with [`PUT /merchants/{merchantId}/admission`](api-contract.md#put-merchantsmerchantidadmission). Its business number is its member number in nine digits and the check digit, of a tax office 000 that does not exist. A member that exists is kept.

Then it makes one request every `TRAFFIC_INTERVAL_SECONDS`, 10 in every environment, in a round of six: the first customer sends 3,000 to the second, the second pays 4,500 at the shop, the second sends 3,000 back, the first pays, the first sends one more than its wallet holds, which remittance-service refuses, and the first pays again. A customer whose wallet holds less than the step needs tops up 50,000 through the saga first, and the step waits for the next turn. At 10 seconds that is about 8,600 requests a day.

## Changing the rate, and turning it off

`TRAFFIC_INTERVAL_SECONDS` takes 0.1 to 86400. Change it in `deploy/envs/<env>/service/traffic-generator.yaml`, or in `infra/docker/compose.yaml` for Compose, and no new image is needed. All its requests come from one address, so they count against the limits of the customer site together: 300 requests a minute. Each request also reads two balances, so an interval under one second meets that limit.

`replicas: 0` in the file of an environment stops it, and deleting the file removes it. `docker compose stop traffic-generator` stops it in Compose.

## When the gateway does not answer

After a request that gets no answer, a 5xx, a 401 or a 429, it waits twice as long before each next attempt, up to 300 seconds, and starts with the sign-up again, so it finds its members again after the data of a stack was removed. The first answer brings the interval back. It logs every request with its outcome and every failure with the wait.

## Traffic that reaches every flow, and the check of the money

traffic-generator keeps a stack busy, but it reaches only the happy paths and one refusal, and checks nothing. `make traffic` runs `scripts/stack/traffic.py` instead: it drives every flow the gateways route for a set time, waits until what is in flight settles, then checks the money and exits non-zero when one check fails. It needs no dependency beyond Python 3, and signs in with `scripts/stack/sign_in.py`.

| Flow | traffic-generator | `make traffic` |
| --- | --- | --- |
| Sign-up and a bank account | three fixed members | new members each run, `traffic-<run>-<n>@example.com` |
| Top-up through the saga | success | success, the bank refuses, the bank does not answer |
| Remittance to a member | success, more than the wallet holds | the same |
| Remittance to a bank account | none | success, more than the wallet holds, refused with `OTHER` or a given code, no answer, no answer and no cancel, refused but moved, paid late after a refund |
| Payment | success | success, more than the wallet holds, a merchant whose account the bank refuses with `OTHER` or a given code, does not answer, refuses but pays, or pays late after a close, a merchant that registered no account and is refused at the request with `INVALID_MERCHANT`, a switched-off merchant |
| Settlement and payouts | only what payment-service does by itself | the same, and payouts in each state the fake bank reaches |
| Reads of a merchant | none | the merchant, its payments, summary, payouts, reconciliation and changes |
| Lists of the admin console | none | reviews, unpaid payments, payouts, merchant reconciliation, payout stop |
| Actions of an operator | none | closes a remittance the bank keeps processing as not paid, confirms a bank answer mismatch, acknowledges a remittance refunded but paid, asks the bank again about a payout, closes an unanswered payout as not paid, acknowledges a payout paid despite a refusal or closed but paid, reconciles each merchant again, each with a reason and a reference |
| Check after the run | none | ledger, merchant reconciliation, each wallet, leftovers |

The faults reach the bank through the endings of account numbers of the fake bank, see the table under banking-service: refused with `OTHER` or with a given code, no answer, no answer and no cancel, refused but moved, and paid late after a close. So a run reaches the transfers `REFUSED_BUT_MOVED`, the remittance reviews `BANK_STILL_PROCESSING`, `BANK_ANSWER_MISMATCH` and `REFUNDED_BUT_PAID`, and the payouts `REFUSED`, `NEEDS_REVIEW`, `PAID_DESPITE_REFUSAL` and `CLOSED_BUT_PAID`, and the operator scenarios close, confirm and acknowledge them with a reason and a reference.

A person closes a remittance or a payout only after `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS` or `PAYOUT_UNANSWERED_REVIEW_SECONDS`, and a payout is listed as processing too long after `PAYOUT_PROCESSING_ALERT_SECONDS`. Compose sets all three from `REVIEW_SECONDS`, 3600 when it is not set, so a run shorter than an hour leaves those as explained leftovers. To see the operator scenarios close what the faults left, start the stack with `make up REVIEW_SECONDS=300`, which sets the three to 300 seconds, and run longer than that: the 600 seconds of `scripts/stack/traffic.json` reach what the first half of the run left, and the rest stays as explained leftovers. `docker compose ps -q payment-service remittance-service | xargs docker inspect --format '{{.Name}} {{join .Config.Env " "}}' | grep -o '[A-Z_]*_SECONDS=[0-9]*'` in `infra/docker` shows the values the containers run with. A cluster takes the same change in its values, see [Shorter review times for a test](../deploy/README.md#shorter-review-times-for-a-test).

The money check counts these as the services book them. A remittance the bank refused but paid is `COMPLETED`: its sender is expected to have lost the amount, and the ledger holds it as sent, so the ledger has no difference. A remittance refunded before the bank paid it late is `REFUNDED`: its sender is expected to have it back, and the money the bank paid after the refund is outside the ledger, which is why it stays listed as `REFUNDED_BUT_PAID` until an operator acknowledges it with the evidence of the claim. A payout the bank refused but paid, or paid after a close, moved money, so its payment is settled and the merchant's payable cleared. A payment paid twice that way shows as a mismatch of its merchant until the payout is acknowledged, and the check counts a mismatch of a merchant that one of these faults was injected into as explained, any other mismatch as a failure.

`scripts/stack/traffic.json` holds the settings, and the options `--rate`, `--duration`, `--seed`, `--fault-share` and `--settle-timeout` override them:

| Setting | Meaning |
| --- | --- |
| `rate` | scenarios a second, 1 by default, because the customer site allows 300 requests a minute from one address and a scenario makes several |
| `duration` | seconds of traffic |
| `seed` | the same seed picks the same scenarios in the same order |
| `fault_share` | the share of scenarios picked from `faults`, from 0 to 1 |
| `settle_timeout` | seconds to wait after the traffic for what is in flight |
| `ops_per_member` | requests after which a customer is retired for a new one, under 50 so that each of its lists holds every request |
| `customers`, `merchants` | members in the pool of customers and of ordinary merchants |
| `amounts` | the top-up, the remittance to a member and to a bank, the price |
| `normal`, `faults` | the weight of each scenario |

`python3 scripts/stack/traffic.py --list` names the scenarios. The registry `SCENARIOS` in the script holds each one, `EXPLAINS` the leftovers each fault may leave, and `PLANNED` the ones that cannot run yet with the reason: refunds, refund approvals, webhooks, an action that waits for approval on the settlement site, and checkout sessions, whose endpoints the gateway does not route. A staff call to `/payment/settlement/` goes to the settlement site with the account `STAFF_SETTLEMENT_MANAGER_*`, every other staff call to the admin console with `STAFF_OPERATOR_*`. A weight for one of them is refused with that reason.

After the traffic it checks:

| Check | Fails when |
| --- | --- |
| ledger | `GET /ledger/reconciliation` of money-service answers a `difference`, `unbalancedEntries` or `mismatchedWalletCount` other than 0, or cannot be read |
| merchant reconciliation | after a reconcile-again of each merchant of the run, `GET /settlement/merchant-reconciliation` lists an open mismatch that was first seen after the run started. A mismatch that was open before the run is listed in the report as `open before the run` and counted in the table, and does not fail the run |
| wallets | a wallet of a customer of the run holds another balance than the one the script adds up from the final state of each of its requests. A customer with a request still `REQUESTED` is listed as not judged |
| leftovers | a pending top-up, a remittance or payment that is not final, a review, an unpaid payment that is not [held for a batch](#paid-payments-held-for-a-batch), a payout `NEEDS_REVIEW`, `PAID_DESPITE_REFUSAL` or `CLOSED_BUT_PAID` not acknowledged of the run is not explained by the fault injected into its request, or a fault left more than it was injected. Each such leftover is printed with its id |
| answers | a call answered something the scenario does not expect. A top-up, a remittance or a payment that answers 503 with an `error` is sent again with the same request id, up to 4 times, as the answer asks, and only the last answer is judged. The report counts these as `sentAgain`. A request that still answers 503 with an `error` after that, such as a remittance whose bank keeps processing, is stored and not finished: its answer is not unexpected, and the leftovers check judges where it ended |

The gateway does not route `/ledger/reconciliation`, so the script reads it from money-service directly: in Compose through a curl container in the network of the project `jaypay` that sends the token of the gateway for money-service, see [calling a service directly](runbooks/compose-identity.md#call-a-service-directly), `--compose-project` or `TRAFFIC_COMPOSE_PROJECT` to name another project, and on a cluster at `--money-url` or `TRAFFIC_MONEY_URL`, a port-forward to money-service. `--web` and `--admin`, or `TRAFFIC_WEB_URL` and `TRAFFIC_ADMIN_URL`, name the gateways, `http://localhost:8090` and `http://localhost:8091` by default. The staff operator comes from `STAFF_OPERATOR_USERNAME` and `STAFF_OPERATOR_PASSWORD`, and `make traffic` also reads those two from `infra/docker/.env`. The passwords of the customers are generated each run. The result is written to `build/traffic/traffic-<run>.json` and `.txt`, and the table is printed.

```
make traffic
make traffic TRAFFIC_ARGS="--duration 3600 --rate 0.5 --seed 7"
kubectl --namespace <namespace> port-forward service/money-service 18080:8080 &
TRAFFIC_WEB_URL=https://<customer site> TRAFFIC_ADMIN_URL=https://<admin console> TRAFFIC_SETTLEMENT_URL=https://<settlement site> TRAFFIC_MONEY_URL=http://localhost:18080 make traffic
```

### Paid payments held for a batch

A stack that pays its merchants by batch, `paysByBatch` of `GET /payment/payout-progress/waits`, pays a payment on the banking day after it was approved, from 09:00 of `BUSINESS_TIME_ZONE`. So a run leaves its paid payments unpaid, and the check takes out of the leftovers only what a batch explains, and counts it by reason in `leftovers.heldForABatch` of the report and in the line `paid payments held for a batch`:

| Reason | A paid payment that was never tried, and |
| --- | --- |
| `PAYOUT_DAY_NOT_COME` | 09:00 of the next weekday after it was paid has not come. The script reads the zone from `--business-zone` or `TRAFFIC_BUSINESS_ZONE`, `Asia/Tokyo` when neither is set |
| `ACCOUNT_NOT_REGISTERED` | its payout day has come and the merchant is listed as waiting for its payout account |

Everything else stays a leftover and fails the run unless a fault explains it: a paid payment past its payout day whose merchant is not listed as waiting, one whose merchant waits for another reason, which is printed beside the state, and every unpaid payment with a payout. The script does not know the holidays of the bank, so a run that is still waiting at 09:00 of a holiday reports the payments of the day before as unexplained. On a stack that pays each payment by itself nothing is held and the check is as before.

The scenarios that put a fault into the payout of one payment, `pay_refused_payout_account` and the others whose name ends with `_payout_account`, and the operator scenarios that ask about or close a payout, still run on such a stack. The payment is made, no payout of one payment follows, and they leave nothing.
