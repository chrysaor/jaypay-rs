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

1. Select the canonical section and a stable heading. Change the original procedure if it is wrong. Keep every condition, exception and warning with the step it qualifies.
2. In the review request, identify the owner, intended readers, review date and the revision of the source. Include a synthetic question, required sections, a forbidden conclusion and a similar question that needs a different source. For the first example above the forbidden conclusion is that either resolution can proceed. Use the conflict case as the contrast.
3. Have another operator check the evidence and follow the links at the proposed revision. An edit requires another review. These fixtures are for offline evaluation only. An approval here grants no access to a live search index.

## Read the score

The [exercise](../../agents/knowledge/src/main.rs) looks for exact, case-insensitive identifiers in inline code spans. It accepts identifiers with underscores, wallet alert names and UNKNOWN with refundSafety. There is no ranking. No match only means that the literal lookup failed. A match does not authorize an action.

The 15 positive cases measure how many questions found **every required section**. Extra results do not reduce this score. Five negative cases must return nothing. The first run found 12 of 15 and missed three paraphrases without identifiers. Keep the question set fixed when comparing semantic retrieval. Report extra sources, missed sources and false matches separately. Use unseen questions for a release decision.

The exercise makes no model calls. A future comparison should record the source commit, model, index settings, latency and cost alongside each run. Test access control, stale revisions and withdrawal separately before serving any result to staff.
