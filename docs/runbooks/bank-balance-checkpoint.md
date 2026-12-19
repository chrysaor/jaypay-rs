# Bank balance checkpoint

money-service keeps a checkpoint of the `BANK` account of the ledger: the sums of every entry finished before a watermark of transaction ids and a cut-off. The comparison of each day with the balance of the bank goes on with its kept sums while the checkpoint is not trusted, so nothing on this page stops a payment, a payout or a comparison. `GET /ledger/bank-balance/checkpoint` answers the state, and decision [0186](../decisions/0186-a-quarantined-checkpoint-of-the-bank-balance-is-repaired-from-its-earliest-wrong-step-and-its-state-keeps-facts.md) the rules.

## Read the state

1. `GET /ledger/bank-balance/checkpoint` of money-service from inside the network, since the gateway does not route it until the admin console reads it, with your name in `X-JayPay-Staff`, without which it answers 403 `STAFF_NOT_NAMED`. On Kubernetes, where `SERVICE_IDENTITY` is `proven`, money-service takes a staff header only from the gateway, so call it the way `make k8s-smoke` does: `kubectl port-forward` to the money-service Service, and send in `X-JayPay-Service-Token` a token of the service account of the gateway proxies of the namespace, `envoy-<namespace>-gateway-*` in `envoy-gateway-system`, that `kubectl create token <account> --namespace envoy-gateway-system --audience money-service --duration 10m` makes; see [service identity](../../SECURITY.md#service-identity). `works` lists the oldest 100 open works and `worksOpen` counts them all. `blockers` names each fact that keeps the checkpoint from being trusted, first the one that decides `eligibility`.
2. `HISTORY_STOPPED` means the watermark went back or the generation of the database changed: check whether the database was restored or replaced. The chain does not move and no repair runs.
3. `FINDINGS_UNSETTLED` and `LINES_UNSEEN` mean a line was added to an entry after it was posted. Follow `BankBalanceLedgerIntegrityFinding` in [alerts.md](../alerts.md). No repair runs while either holds.
4. `READS_DIFFER` means two complete reads of the same closed ledger differ. Treat it as a finding: something wrote under the watermark.
5. `QUARANTINED` means a verification found the head is not what the ledger sums to. The repair runs on its own, below.
6. `CANDIDATE_WAITS_FOR_APPROVAL` means two reads agreed on a candidate. The approval comes with a later PR of [#679](https://github.com/chrysaor/jaypay-rs/issues/679).
7. `VERIFICATION_OWED`, `HEAD_NOT_VERIFIED` and `VERIFICATION_FAILED` clear with the next verification of `verify-bank-balance-sums`, every look of which tries again.

## How the repair runs

The worker `repair-bank-balance-checkpoint` runs every minute on one instance at a time, while `BANK_BALANCE_COMPARISON` is on.

1. It walks the chain from its root and checks each step against the ledger read again at its own boundary, at most 200 steps a look, and names the earliest wrong step in `repair.earliestInvalidCheckpointId` with the scope `FROM_STEP`. A chain whose lineage breaks, whose sums overflow, whose step cannot be read, or in which no step is wrong, gets the scope `ROOT` and a `scopeReason`.
2. It reads the ledger closed at the boundary of the quarantined head until two complete reads agree. A read is complete when the scan of the lines finished, it saw no line added after its entry, no finding is unsettled and the snapshot started after the watermark. An incomplete read is kept in `repair.reads` with its numbers and read again at the next look.
3. Two equal reads write the candidate, and the state waits for the approval. Two complete reads that differ stop the repair as `READS_DIFFER`.
4. A writer that changes the generation of the database while the head is frozen stops the history. A new finding, a new quarantine or a moved head supersedes the open repair, and the next look starts again from the new state.

## When it does not move

- `BankBalanceCheckpointRepairStuck`: read `repair.lastFailure`, which names the kind of the failure, and the log of `repair-bank-balance-checkpoint`, which keeps what the database said. A failed attempt or an incomplete read does not count as progress, so the alert holds while they repeat. A statement of a step or a read is stopped after 60 seconds, as one of the verification of the sums; look in `pg_stat_activity` for what holds the ledger.
- `BankBalanceRecountStuck`: read `works`, the `RECOUNT` row with its `nextDay`, and the log of `revise-bank-balance`. A day waits while a finding dated before it is unsettled.
- `BankBalanceCheckpointVerificationOwed`: read `failure` of the newest rows of `bank_balance_checkpoint_verification`.
