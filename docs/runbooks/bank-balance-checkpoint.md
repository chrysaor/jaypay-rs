# Bank balance checkpoint

money-service keeps a checkpoint of the `BANK` account of the ledger: the sums of every entry finished before a watermark of transaction ids and a cut-off. The comparison of each day with the balance of the bank goes on with its kept sums while the checkpoint is not trusted, so nothing on this page stops a payment, a payout or a comparison. `GET /ledger/bank-balance/checkpoint` answers the state, and decision [0186](../decisions/archive/0.21.0/0186-a-quarantined-checkpoint-of-the-bank-balance-is-repaired-from-its-earliest-wrong-step-and-its-state-keeps-facts.md) the rules.

## Read the state

1. Open the screen of the bank statement in the admin console: the checkpoint is under the balance of the bank, for every staff role. Without the console, `GET /ledger/bank-balance/checkpoint` of money-service from inside the network, with your name in `X-JayPay-Staff`, without which it answers 403 `STAFF_NOT_NAMED`. On Kubernetes, where `SERVICE_IDENTITY` is `proven`, money-service takes a staff header only from the gateway, so call it the way `make k8s-smoke` does: `kubectl port-forward` to the money-service Service, and send in `X-JayPay-Service-Token` a token of the service account of the gateway proxies of the namespace, `envoy-<namespace>-gateway-*` in `envoy-gateway-system`, that `kubectl create token <account> --namespace envoy-gateway-system --audience money-service --duration 10m` makes; see [service identity](../../SECURITY.md#service-identity). On Compose `scripts/stack/compose_probe.py` sends the token of the gateway, see [calling a service directly](compose-identity.md#call-a-service-directly). `worksOpen` counts the open works, and `GET /ledger/bank-balance/checkpoint/works` lists them, oldest first, a page at a time; the console shows them under Owed work, with Next to the later pages. `blockers` names each fact that keeps the checkpoint from being trusted, first the one that decides `eligibility`.
2. `HISTORY_STOPPED` means the watermark went back or the generation of the database changed: check whether the database was restored or replaced. The chain does not move and no repair runs.
3. `FINDINGS_UNSETTLED` and `LINES_UNSEEN` mean a line was added to an entry after it was posted. Follow `BankBalanceLedgerIntegrityFinding` in [alerts.md](../alerts.md). No repair runs while either holds.
4. `READS_DIFFER` means two complete reads of the same closed ledger differ. Treat it as a finding: something wrote under the watermark.
5. `QUARANTINED` means a verification found the head is not what the ledger sums to. The repair runs on its own, below.
6. `CANDIDATE_WAITS_FOR_APPROVAL` means two reads agreed on a candidate. A person approves it, below.
7. `VERIFICATION_OWED`, `HEAD_NOT_VERIFIED` and `VERIFICATION_FAILED` clear with the next verification of `verify-bank-balance-sums`, every look of which tries again.

## What the alert stands for

`BankBalanceCheckpointNotTrusted` is one alert for each of these. It rings once, also when a second cause joins the first, so read them all.

- A day whose `evidence` is `NEW_DIFFERS`: the checkpoint and its tail did not add up to the whole ledger. Compare `new_total`, `tail` and `reference` of its row in `bank_balance_observation`. The alert holds until the day leaves the 35 days.
- `QUARANTINED`: compare `kept` with `counted` in the newest row of `bank_balance_checkpoint_verification` whose `state` is `SUM_MISMATCH`. The alert holds while the repair runs and while a candidate waits for the approval of a person.
- `VERIFICATION_OWED` for more than an hour: see [when it does not move](#when-it-does-not-move).

## How the repair runs

The worker `repair-bank-balance-checkpoint` runs every minute on one instance at a time, while `BANK_BALANCE_COMPARISON` is on.

1. It walks the chain from its root and checks each step against the ledger read again at its own boundary, at most 200 steps a look, and names the earliest wrong step in `repair.earliestInvalidCheckpointId` with the scope `FROM_STEP`. A chain whose lineage breaks, whose sums overflow, whose step cannot be read, or in which no step is wrong, gets the scope `ROOT` and a `scopeReason`.
2. It reads the ledger closed at the boundary of the quarantined head until two complete reads agree. A read is complete when the scan of the lines finished, it saw no line added after its entry, no finding is unsettled and the snapshot started after the watermark. An incomplete read is kept in `repair.reads` with its numbers and read again at the next look.
3. Two equal reads write the candidate, and the state waits for the approval. Two complete reads that differ stop the repair as `READS_DIFFER`.
4. A writer that changes the generation of the database while the head is frozen stops the history. A new finding, a new quarantine or a moved head supersedes the open repair, and the next look starts again from the new state.

## When it does not move

- The repair, when `jaypay_bank_balance_checkpoint_repair_without_progress_seconds` grows past an hour in `LOCATING` or `READING`: read `repair.lastFailure`, which names the kind of the failure, and the log of `repair-bank-balance-checkpoint`, which keeps what the database said. A failed attempt or an incomplete read does not count as progress, so the time grows while they repeat. A statement of a step or a read is stopped after 60 seconds, as one of the verification of the sums; look in `pg_stat_activity` for what holds the ledger.
- `BankBalancePastDaysBehind`, a recount: read `works`, the `RECOUNT` row with its `nextDay`, and the log of `recount-bank-balance`. A day waits while a line dated before it is unsettled or unseen, so settle the findings first.
- `BankBalancePastDaysBehind`, a revision or a check of late entries: read the log for the failure of the batch `REVISE_DAYS` or `CHECK_LATE_ENTRIES` of `revise-bank-balance` and `jaypay_bank_balance_revision_batches_failed_total`.
- A verification that stays owed: read `failure` of the newest rows of `bank_balance_checkpoint_verification`.

## Steps of a person

Each step is a `POST` of money-service under `/ledger/bank-balance`, in [the API contract](../api-contract.md#post-ledgerbank-balancecheckpointscandidatescandidateidapproval), decision [0187](../decisions/archive/0.21.0/0187-a-person-takes-each-step-on-the-checkpoint-of-the-bank-balance-once-under-its-lock-and-the-revision-they-read.md). The admin console shows the state and takes them under the balance of the bank on the screen of the bank statement, and shows a step only to the role it needs, decision [0189](../decisions/archive/0.21.0/0189-the-steps-on-the-checkpoint-of-the-bank-balance-are-granted-by-the-roles-of-the-admin-console.md): an approval needs `operator` or `admin`, and the other steps need `admin`.

1. Read the state first and send its `revision`, a new UUID as `requestId` and the `reason`. A lost answer is taken by sending the same request again: the same person with the same body gets the same answer. The admin console keeps a step whose answer it lost, or that a busy comparison refused, in the tab of the browser of the staff member who sent it, and takes no other step until you send it again. `STATE_MOVED` means the state changed since you read it: read it again and decide again. `CHECKPOINT_BUSY` means a comparison held the lock or the findings could not be read: send the same request again.
2. `CANDIDATE_WAITS_FOR_APPROVAL`: compare `repair.candidate` with the head and both reads, and with the bank for the days the earliest wrong step covers. An `operator` approves it with `.../checkpoints/candidates/{candidateId}/approval`. The head is then unverified until the next look of `verify-bank-balance-sums`, and `recount-bank-balance` recounts the days from the earliest wrong step on.
3. `FINDINGS_UNSETTLED`: for each finding, find what wrote the line. An `admin` records `REPORTED` with where the incident is tracked, which leaves it open, or `ACCEPTED_AS_POSTED` with the explanation, which closes it and recounts the days after its entry, with `.../integrity-findings/events`, at most 100 findings a request.
4. `READS_DIFFER`: once you found what wrote under the watermark, an `admin` records it with `.../checkpoints/repairs/{repairId}/disposition`. Neither read is used, and the next repair reads twice again from the root.
5. `HISTORY_STOPPED`: once you know why the database changed, an `admin` restarts the history with `.../checkpoints/restart`. The next comparison builds a new root on a new generation, and the chain left gets an obligation `ABANDONED_HISTORY`.
6. An obligation `ABANDONED_HISTORY` in `obligations`: once nothing more is to be learned from the old chain, an `admin` ends it with `.../coverage-obligations/{obligationId}/end`, which abandons the open works of that generation only.
