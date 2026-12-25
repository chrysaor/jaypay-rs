# JayPay service manual

English · [日本語](index.ja.md) · [Korean](index.ko.md)

Offline draft for review against [the site snapshot](https://github.com/chrysaor/jaypay-rs/tree/9140c53d37c729e9af5a8f1e5d1b8129300eeae5/frontend/apps). The links under each answer show where to verify a screen, contract or procedure. The examples use no live accounts.

| Choose your task | Where to start | If it stops |
| --- | --- | --- |
| [Customer](customer.en.md) | Create an account, link a bank, add money, send or pay and check history | Use the status and the exact message before trying again. A pending request may still finish. |
| [Merchant](merchant.en.md) | Connect checkout, confirm payment on the server, reconcile orders, handle refunds and webhooks | Keep the original order details. For a timeout, check the existing session before starting another order. |
| [Operator](operator.en.md) | Find the correct staff view, check wallet evidence, approvals and settlement | Verify the role and group. Hold a decision when the bank evidence is incomplete or conflicting. |

## Find an answer offline

From the repository root, run `make -s knowledge-manual`. Enter one line per question. Choose a chapter, a language and a literal phrase separated by spaces. End input with Ctrl+D.

```text
customer en Link a bank account first. The money comes from it.
customer en How does a top-up work?
customer en Is there a refund deadline?
customer en When will I get my money back?
merchant en ORDER_ID_REUSED
operator en REFUND_EVIDENCE_CONFLICTS
```

The command returns matching sections in document order. Use part of a screen message without the changing amount. Try a shorter phrase after `No exact match`. Use synthetic queries only. A manual cannot confirm a transaction. The separate `make knowledge-search` exercise still searches four wallet sections.

## Before indexing

This local chapter selector has no authentication. Keep this draft outside any public index. Review each question with its answer and source links as one unit. Record the section ID, language, audience, source commit and approval revision. Exclude navigation and source files. Recheck translations after an edit. Filter by authorized audience on the server before retrieval and withdraw obsolete sections before serving updates. Never rely on a caller-supplied chapter for access control.
