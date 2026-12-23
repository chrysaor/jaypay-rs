# Handover of the payout authority

The stops of the payouts move from payment-service to money-service once in each environment, in two requests of a settlement admin: a pause and an activation. Decision [0175](../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) says why it is done this way, [flow-states.md](../flow-states.md#settlement) keeps the states, and [api-contract.md](../api-contract.md#get-settlementpayout-authority) the requests. Merging or deploying a release hands nothing over: the authority stays `LEGACY` until this page is followed.

**Follow it with 0.21.0, before the upgrade to 0.22.0.** payment-service 0.22.0 does not start on a database that decided a payout and was not handed over, which it logs as `NOT_HANDED_OVER`, or that is in the middle of the handover, `HANDOVER_NOT_ENDED`, see decision [0211](../decisions/0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md). It changes nothing of the authority: put payment-service 0.21.0 back, end the handover and upgrade again. A database that nobody used needs no handover, see [the payout control](payout-control-incarnation.md).

Nothing here turns back. No request ends a pause but the activation, and after the activation the authority is `MONEY` for good. A release from before the handover is not deployed again afterwards: it does not know the control of money-service and would start payouts by `payout_stop` alone. A fault after the handover is fixed forward, and until then payouts are stopped with a stop of staff as [the payout stop](payout-stop.md) says.

From the pause to the activation no new payout starts. Plan the handover for a time when that is acceptable, and expect minutes.

## Before the pause

1. Every instance of payment-service and of money-service, and every job of them, runs the release that knows the handover. An instance of an earlier release neither stops at the pause nor asks for a permit. Check the image of every pod, and that no rollout is under way. You state what you checked in `evidence` of the pause.
2. The scheduled reconciliation of the ledger completes: `LedgerNotReconciled` and `LedgerReconciliationSlotsMissed` do not fire, and `GET /ledger/reconciliation/runs` on money-service shows a completed run of the last minutes. After the activation money-service refuses a new payout entry when the last completed read is older than `evidenceMaxAgeSeconds`.
3. Read the open stops on the Payout stop page. Each is handed over as it is, and a stop for the ledger becomes a block that only a passing reconciliation lifts. Fix a known mismatch first when you can.
4. The alerts of [alerts.md](../alerts.md) that name the payout control are loaded in Prometheus.
5. `GET /ledger/payout-control` on money-service answers `enforcedSince` null. When it is set and `activation` is null, the database of money-service was new with 0.22.0 and every activation is refused with 409 `ACTIVATED_FOR_ANOTHER_HANDOVER`: do not pause, because no request ends that pause, see [limitations](../limitations.md#payment-service).
6. Two people are present: the settlement admin who sends the requests, and someone who reads the logs of payment-service and money-service.

## Give the role

The requests are routed only to the realm role `settlement-admin`, in the groups finance or risk. The realm defines the role and gives it to no account.

1. A realm that was imported before this release does not hold the role. An admin of the realm creates the realm role `settlement-admin` in the realm `staff`, with no composite.
2. An admin of the realm gives the role to the account of the person who runs the handover, who also holds `settlement-manager`.
3. That person signs in to the settlement site again, so that the token carries the role.
4. After the handover the admin of the realm takes the role back. Do this also when the handover is left paused over a break.

## Pause

The settlement site has no screen for these requests. Send them with the access token of the settlement site, to the host of the settlement site:

```sh
curl -sS -X POST "$SETTLEMENT/api/payment/settlement/payout-authority/pause" \
  -H "Authorization: Bearer $ACCESS" -H 'Content-Type: application/json' \
  -d '{"environment":"prod","evidence":{"paymentService":"3 pods of 0.21.0, no rollout","jobs":"none running"},"reasonCode":"OTHER","reason":"Handover of the stops of the payouts","reference":"CHANGE-1234"}'
```

`environment` is the name money-service keeps with the activation. The answer lists the stops that were open, each with the key `payment-stop-<stopId>` it is imported under, and their digest. A second pause answers the first one.

Then read `GET /settlement/payout-authority`:

- `authority` is `CUTOVER` and `newEffectsAdmitted` is false.
- `drained` true says that no ledger entry and no bank send that began before the pause is still without an answer. When it is false, `openPermits` lists them, see [An effect has not reported back](#an-effect-has-not-reported-back).

## Activate

```sh
curl -sS -X POST "$SETTLEMENT/api/payment/settlement/payout-authority/activation" \
  -H "Authorization: Bearer $ACCESS" -H 'Content-Type: application/json' \
  -d '{"evidenceMaxAgeSeconds":300,"preflight":{"reconciliation":"completes each minute","alerts":"loaded"},"emptyLedgerAccepted":false,"reasonCode":"OTHER","reason":"Handover of the stops of the payouts","reference":"CHANGE-1234"}'
```

`evidenceMaxAgeSeconds` is the age over which money-service refuses a new payout entry for want of a completed reconciliation. 300 is five scheduled runs. Send `emptyLedgerAccepted` true only for a ledger that holds no entry, such as a new environment.

A 200 answers the activation: its key, the `incarnation` and revision of the control and the run it was proved by. Any other answer leaves the authority paused, and the same request is sent again: each step goes on from what money-service kept, so sending it twice imports nothing twice.

| Answer | What it means | What to do |
| --- | --- | --- |
| 503 `HANDOVER_NOT_ANSWERED` with `step` | money-service did not answer, or answered 429 or 5xx | Check money-service and send the same request again |
| 409 `PAYOUT_EFFECTS_NOT_DRAINED` with `openPermits` | An effect of before the pause has no answer and the bank does not hold its request | [An effect has not reported back](#an-effect-has-not-reported-back) |
| 409 `HANDOVER_REFUSED` with `step`, `answeredError` | money-service refused a step | Read `answeredError` in [errors.md](../errors.md). Hold the handover while it is looked at, correct what it names and send again |
| 409 `HANDOVER_HELD` | A hold is in force | Release it, then send again |
| 409 `ACTIVATED_FOR_ANOTHER_HANDOVER` with `activation` | money-service enforces for another handover, or for a control row that is no longer the one it holds | Stop. Nothing adopts it by itself. Follow [a payout control after a recovery](payout-control-incarnation.md) with the owner of money-service |

## An effect has not reported back

A permit stays open when the call of its ledger entry or bank send ran into a timeout or its instance died.

1. Wait a settlement run. A run asks the bank about each payout without an answer, and an answer under the same request id closes the permit. The activation itself closes a bank send whose request the bank holds.
2. For what stays open, find out what became of the effect: for a ledger entry, whether the ledger holds the entry `payout:<paymentId>`, which `SELECT count(*) FROM ledger_line WHERE entry_key = 'payout:<paymentId>'` answers in the database of money-service, and for a bank send, the answer of the bank for that request id.
3. Retire the permit with that evidence in `reference`: `POST /settlement/payout-authority/permits/{permitId}/retirement`. A retirement says that a person checked. It is not a way to skip the check: an effect that is still on its way would arrive after money-service took over.

## Hold

`POST /settlement/payout-authority/hold` keeps an activation from going on while something is looked at, and `/hold/release` lets it go on. A hold starts no payout: the authority stays paused. An activation that was already asking money-service when the hold arrived may still end, and the next request finds it.

## After the activation

1. `GET /settlement/payout-authority` answers `MONEY` with the `activation`.
2. The Payout stop page lists the blocks that the stops became, with their causes, and says whether new payouts start.
3. `jaypay_settlement_payout_authority{state="MONEY"}` is 1 on every instance of payment-service, and `jaypay_payout_control_enforced` is 1 on money-service.
4. The next settlement run pays out what no block holds.
5. The admin of the realm takes the role `settlement-admin` back.
6. Keep the answers of the pause and the activation with the change ticket. payment-service keeps them in `payout_authority` and each step in `payout_authority_change`, and each receipt of an import in `payout_handover_receipt`.

## A local stack

A stack made with this release starts as `MONEY` and needs no handover. When payment-service ends with `NOT_HANDED_OVER` or `HANDOVER_NOT_ENDED`, the volumes are from before. To keep their data, run the stack at the tag `v0.21.0`, `make payout-handover` there, and come back. It gives the role to the default settlement manager, pauses, activates and takes the role back. `make seed` empties the databases instead.
