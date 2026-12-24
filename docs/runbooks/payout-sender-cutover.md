# Rehearse a stopped payout sender cutover

Use an isolated environment and synthetic payments. The rehearsal starts after the separate [handover of payout authority](payout-authority-cutover.md) has reached `MONEY`. Exercise the order in [decision 0172](../decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md) with authority held by money-service throughout. Keep a global staff stop in force, close both the ledger posting gate (P1) and dispatch permission gate (P2), and set approved grants to zero. Run the [settlement gate models](../models/settlement-gate/README.md) with `make verify STEPS=models` to check the modeled sequence.

For a local walkthrough, read `build/models/settlement-gate/cutover_rollback_after_verification/log.txt`. The witness intentionally violates `NoRollback`. Follow `Drain` through `Probe` and `Verified` to `ProbeRollback` and `RolledBack`. Check that the first set of denials is cleared before the second set is collected. The model assumes successful revocation and represents evidence as transitions. The following steps require separate observations from a real rehearsal.

Use read-only requests for this assessment. On 0.22.0 the handover command is gone. If authority has not reached `MONEY`, stop the rehearsal and follow the [upgrade instructions](payout-authority-cutover.md).

- Read `GET /settlement/payout-authority`. In `MONEY`, `newEffectsAdmitted` is true even under a global stop. A true `drained` value means there are no open permits. Account for every unresolved attempt in the drain step.
- Read `GET /settlement/payout-stop`. Require `newPayoutsStart` to be false and confirm the global staff block in money-service. An unreadable control can also prevent payouts. Verify denial at each gate.
- Exclude `POST /banking/firmbanking/inquire` from the rehearsal because it can change state.

| Step | Evidence to collect |
| --- | --- |
| Expand | Record the previous and candidate image digests and platforms, environment, control incarnation, role and credential identities and rehearsal run ID. Establish positive controls in isolation while the stop holds. Show that the old binary can reach the protected paths using its old permissions in separate probes against disposable data and a stand-in bank. |
| Observe | Inventory every old replica, job, pooled connection and sender. Record open permits, committed grants whose answers may still arrive, unproven bank outcomes and in-flight requests. |
| Stop | Verify the global staff stop, both gate denials and zero approved grants before advancing. Retain the stop through rollback. |
| Drain | Account for late grants and every open permit and unproven attempt using durable evidence. A timeout or lease expiry leaves the outcome unresolved. Hold if any record or active session is unaccounted for. |
| Move rights | Remove the old writer's protected table access and end surviving sessions. Remove its ability to reach or authenticate to the bank. PostgreSQL checks `CONNECT` at startup, and treatment of established connections after a Kubernetes NetworkPolicy change depends on the network plugin. [PostgreSQL privileges](https://www.postgresql.org/docs/18/ddl-priv.html) and [Kubernetes NetworkPolicy](https://kubernetes.io/docs/concepts/services-networking/network-policies/#networkpolicy-s-impact-on-existing-connections). |
| Verify | Run the actual old binary with the recorded digest and platform. Test both fresh and already-established writer and sender paths. Require an explicit denial or observed termination for each path, plus unchanged protected rows and zero bank calls or late movements. A timeout or the absence of traffic is insufficient. |
| Roll back stopped | Reassert both gate closures before changing the application version. Roll back only to a release that understands `MONEY` and the current schema. Confine pre-handover binaries to isolated denial probes. If no compatible release exists, remain stopped and fix forward. Keep `MONEY`, the global stop and zero grants. Preserve the new records and leave old roles, credentials and sender access revoked. Repeat the denial and no-effect probes after rollback. |

Before enabling a sender, check that the statement matcher compares the bank transaction number with the [confirmed movement](../testing.md#models) in the same snapshot. Rehearse a correction that replaces transaction 100 with 101 under the same request and amount before the first match. The payout must stay unresolved. The reservation key alone cannot establish that match. Keep dispatch off until this check passes.

Keep `BANKING_DELIVER_PAYOUT_EVIDENCE=false` in Compose and all clusters. Test the worker only with synthetic evidence and a simulated ledger. It cannot ask a bank to move money. Verify that a new `LANDED` observation and its delivery record commit together. Inventory earlier observations without delivery records before any rollout. A migration does not authorize sending historical evidence. Check the receiving version and service identity on every replica first.

Read `payout_movement_delivery` by attempt. A due `PENDING` receipt can be claimed by another instance after the lease expires. Compare the original transaction and amount with the ledger after an unknown reply. An `ACKNOWLEDGED` receipt records acceptance at that time. A later contradiction can still require review. Leave `HELD` evidence unresolved and reconcile the original confirmation, bank observations, any return and the statement. A conflicting observation during delivery can arrive after the ledger committed. Holding a receipt cannot reverse that entry. Never clear a hold, create another attempt or release a limit to make a retry succeed.

A committed movement frees unresolved capacity in money-service. Its charge for the original round stays in place. A hold in the ledger counts the reservation as unresolved again, even in a later round. A `HELD` row in banking-service alone does not reach the ledger. Only isolated tests apply the ledger hold today. Keep dispatch disabled until the handoff of conflicting evidence and its effect on both limits have been verified across instances.

To stop delivery, keep the switch off and wait for in-flight requests to finish. Preserve the delivery rows and inspect outstanding attempts before rolling back. Older instances do not process this queue.

During a mixed rollout an earlier money-service instance may reject the [movement receipt](../api-contract.md#post-ledgerpayoutsmovements). An unknown outcome requires inquiry. A later return or hold can cause a conflict even after a successful commit. Preserve the original evidence and never resend the payment on that basis.

Bind observations to the same rehearsal run and recorded identities. Hold on missing evidence, a changed incarnation or digest, or an unexpected effect. Keep payouts closed at the end of the rehearsal.

The [isolated database test](../testing.md#isolated-payout-writer-cutover) exercises the database role and session checks in Move rights. Include inherited role memberships when removing write access and confirm that the targeted sessions have ended. See [PostgreSQL 18 role grants](https://www.postgresql.org/docs/18/sql-grant.html) and [session termination](https://www.postgresql.org/docs/18/functions-admin.html#FUNCTIONS-ADMIN-SIGNAL).

[#733](https://github.com/chrysaor/jaypay-rs/issues/733) remains open for operational evidence. The current Dev services share database identities across releases, and the bank runs as an in-process stand-in. The finite model cannot demonstrate actual old-image refusal or real bank credential revocation.
