# From an operator question to a pilot

English · [日本語](pilot.ja.md) · [Korean](pilot.ko.md)

## Proposed responsibilities

- Operations identifies a frequent decision, measures manual lookup time and errors, and defines unacceptable advice. A second operator verifies the source and confirms the expected outcome.
- The evaluation owner maintains [held-out cases](../evaluation/experiments.en.md) and compares errors by language and severity. A new team member reproduces a failure with the [guide](../guides/wallet-review.en.md) and explains it to the reviewer.
- IT and security review data classification, access, retention, vendor processing regions and incident ownership. Record decisions before a pilot.

## Pilot and rollback

Start with synthetic cases. Compare manual lookup and assisted lookup on equivalent tasks in alternating order. Track correct decisions, time to the correct source, escalations and cost. Agree on minimum quality, maximum delay and spend with the owners before evaluating unseen cases.

Version prompts, models, guardrails and content independently. Run regression cases for each change, expose the candidate to a limited group and retain the previous approved configuration. Audit the authorized actor reference, run ID, versions, evidence IDs, tool decisions and outcome. Exclude raw prompts and transaction details. Restrict audit access and define deletion periods.

A procedure cannot establish an individual transaction state. Before adding a read-only tool, test server-side authorization, typed inputs, bounded retries, timeout and partial failure. With insufficient evidence, ask for the missing field or hand off. Never infer a financial outcome from a timeout.

Stop the pilot for unauthorized disclosure or unsafe financial advice. Disable the assistant, preserve the existing console, revoke affected evidence and verify that rollback cannot restore withdrawn material. Turn reviewed failures into synthetic regression cases. This plan adds no live integration.
