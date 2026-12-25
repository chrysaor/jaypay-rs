# From a question to a source

English · [Japanese](retrieval.ja.md) · [Korean](retrieval.ko.md)

## The question

Can an operator distinguish an unknown refund outcome from conflicting bank replies? A mistaken recommendation can change how someone handles money. The [offline exercise](../guides/wallet-review.en.md) returns evidence for the operator to read. It has no network client, transaction data or tools.

## Current design

1. The Rust binary embeds the wallet runbook and the flow state document at build time. The search reads four named sections. A missing, empty or duplicate heading stops the lookup.
2. Split the question at characters outside ASCII letters, digits and underscores. This keeps a code intact next to a Japanese or Korean particle. Match identifiers against inline code in each section. The field name scopes the ambiguous value UNKNOWN.
3. Return matching section paths in the order defined by the search code or report no exact match. The order says nothing about confidence. A rebuild picks up document changes. An old binary still contains old content.

## What the experiment can tell us

If a question needs two sections and finds one, it has a hit but only half of the required evidence. The exercise counts that as a miss. The sample is small and includes examples used during development. It cannot establish production quality. A question that contains a valid code can find a procedure even when it asks for an individual transaction. No transaction outcome follows from a match.

## Next comparison

Keep the source revision and questions fixed. Compare literal lookup with multilingual embeddings in pgvector and Amazon Bedrock Knowledge Bases. Measure required evidence, irrelevant results and incorrect matches on questions without an answer. Then test generation on known good passages before using retrieved ones. This separates search errors from unsupported claims.

Before a staff pilot, check access and withdrawal before model input and again before display. If evidence is unavailable, provide a manual lookup path. Keep money actions outside the assistant. These controls and live publishing are future work in [#953](https://github.com/chrysaor/jaypay-rs/issues/953) and [#227](https://github.com/chrysaor/jaypay-rs/issues/227).
