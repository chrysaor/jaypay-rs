# Wallet review search exercise

English · [日本語](wallet-review.ja.md) · [Korean](wallet-review.ko.md)

A runbook author can check which sections a literal error or state code finds before trying a model. This local exercise reads four sections at compile time. It returns paths into this checkout. It cannot see a transaction, execute an action, publish an article or generate an answer.

## Try a question

From the repository root with the Rust toolchain in [backend](../../../backend/rust-toolchain.toml) installed, run:

```sh
make knowledge
printf '%s\n' 'Can I resolve a wallet review with refundSafety UNKNOWN?' 'UNKNOWN' 'REFUND_EVIDENCE_CONFLICTS' | make -s knowledge-search
```

Use synthetic questions only. Try these three questions in order. The linked procedures are in English.

```text
Can I resolve a wallet review with refundSafety UNKNOWN?
What does UNKNOWN mean?
What does REFUND_EVIDENCE_CONFLICTS mean?
```

The first line should find the [review procedure](../../../docs/runbooks/wallet-top-ups.md#a-top-up-waits-for-a-person) and the [state table](../../../docs/flow-states.md#review-of-a-top-up-of-wallet-service). Open both and compare what a person can do with what the API will refuse. The second lacks the field name and finds nothing. The third points to the [conflict procedure](../../../docs/runbooks/wallet-top-ups.md#the-answers-of-the-bank-about-a-refund-conflict) and the state table. An [unfinished action](../../../docs/runbooks/wallet-top-ups.md#an-action-on-a-review-was-not-finished) has its own procedure.

## Prepare a FAQ for review

1. Open a draft Git PR with the two canonical sections from the first question. If a procedure needs correction, edit its source and keep each condition, exception and warning with the step it qualifies.
2. Copy the fields below into the review request. Link directly to the headings at the proposed source commit. For the preview, read the selected passages at those links so reviewers see the relevant conditions without maintaining another copy of the procedure.
3. Ask an operator other than the author to open both links at that commit and check the scope, expiry, sensitive content and examples. Record the reviewer and the revision they approved in the PR. An edit requires another review.

| Field | Wallet review example |
| --- | --- |
| Owner and audience | Name the procedure owner and the wallet operations staff who need the answer. |
| Source Git revision and preview | Record the full Git commit ID. Link the review procedure and state table headings at that commit. |
| Review date and expiry | Record when the reviewer checked the FAQ and when the approval expires. |
| Synthetic question and expected evidence | Use the first question above. Expect both sections. Either resolution proceeding is a forbidden conclusion. Use the conflict question as the contrasting case. |
| Report a gap | Identify the revision, heading and missing condition. Use a synthetic question instead of copying a conversation, transaction details or personal data. |

## Rehearse approval and withdrawal

Run `make knowledge`. The in-memory test models one FAQ. A reviewer other than the author approves a synthetic revision. The test records both section paths and their exact text at approval. At registration it checks the revision and both passages. It rejects an added instruction, a missing passage or swapped text even when both paths still match. It revokes access before a new search and before reopening an earlier result. It also withdraws the FAQ while indexing is in progress.

Use `make knowledge-search` for literal lookup in the local checkout. It reads the embedded sections directly. The simulation supplies evidence for reviewing the proposed workflow. Publishing, staff access controls and index deletion still need integration tests. If the assistant is unavailable or a source cannot be verified, open the authorized runbook and state table manually and follow the existing review procedure.

## Read the score

The [exercise](../../agents/knowledge/src/main.rs) looks for exact, case-insensitive identifiers in inline code spans. It accepts identifiers with underscores, wallet alert names and UNKNOWN with refundSafety. There is no ranking. No match only means that the literal lookup failed. A match does not authorize an action.

The 15 positive cases measure how many questions found **every required section**. Extra results do not reduce this score. Five negative cases must return nothing. The first run found 12 of 15 and missed three paraphrases without identifiers. Keep the question set fixed when comparing semantic retrieval. Report extra sources, missed sources and false matches separately. Use unseen questions for a release decision.

The exercise makes no model calls. A future comparison should record the source commit, model, index settings, latency and cost alongside each run. Test access control, stale revisions and withdrawal separately before serving any result to staff.
