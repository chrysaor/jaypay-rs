# Merchant receivable checks

These are bounded design checks for [#425](https://github.com/chrysaor/jaypay-rs/issues/425). The [proposal](../merchant-receivables.md) still requires an owner decision. Run `make verify STEPS=models`. The [case format](../settlement-gate/README.md#the-cases) checks expected counterexamples and witnesses as well as the number of reachable states.

## Staff actions

[Action](Action.tla) starts with three units of posted receivables and one unit already eligible for an offset. One more sale may arrive. The ledger can offset one unit at a time. Two collection requests refer to the same one-unit receipt. A third request writes off one unit. Another ledger flow can allocate the receipt independently. An approval binds an immutable request to the current merchant revision. The model assumes the evidence and independent staff identities have already been verified.

The proposed commit checks approval and available debt again, consumes the action and receipt and changes the debt in one step. Repeating a committed action leaves state unchanged. A lost reply cannot authorize a second posting. A sale that arrives after a valid action adds a future payable. It does not invalidate the earlier posting.

| Weaker rule | Counterexample |
|---|---|
| IdOnly | Approve and post the receipt. Submit and approve a new id for the same bank movement. Both post. |
| LocalOnly | Another flow allocates the receipt. A separate receipts table still admits the same movement. |
| IgnoreDue | A sale raises eligible payables to two. Two manual actions consume two of the three units, leaving only one for offsets. |
| Stale | An approval is followed by a sale. The old approval posts against changed terms even if its amount still fits. |
| Replay | The ledger records a loss and the reply is lost. A retry without the recorded outcome and revision checks writes the loss again. |

The strict rule reaches 1,806 distinct states. The balance equation accounts for the remaining debt, collection, loss and offsets. The witnesses reach both partial recovery with debt outstanding and full settlement after an offset, a collection and a write-off.

## Payout admission

[Quote](Quote.tla) follows one merchant with four successive snapshots of the offset, in order 0, 1, 3 and 2. The first two changes can represent refunds. The third can represent a collection. Each event carries an absolute balance and its revision. Delivery can be late or out of order. The payment projection keeps the latest revision. A new payout commits only if its quote matches the current ledger revision under lock.

| Weaker rule | Counterexample |
|---|---|
| SkipZero | A new refund is recorded before the projection catches up. A quote with a zero offset bypasses the ledger check. |
| CheckAmount | The ledger calls for three units. A stale quote for one unit fits the balance and leaves two units uncollected. |
| Projection | The quote and the payment projection agree while the ledger has moved ahead of both. |
| ArrivalOrder | Revision three arrives before revision two. Applying both in arrival order restores the old balance. |

The strict rule reaches 55 distinct states. Witnesses show that a current zero quote is usable and that a payout can proceed after the projection catches up. The snapshot rule would be unsafe for deltas. A delta consumer must detect a gap and replay or reload a consistent snapshot before advancing.

## Before implementation

Both models assume one authority can serialize each decision with all relevant writers. A remote read followed by a local commit cannot supply that guarantee. The cases do not prove database isolation, receipt authenticity, ledger balance across accounts, eventual delivery, the right to collect after a write-off or the safety of enabling an action. Reproduce these races with real service instances and a shared database before considering release. Keep the existing offset path until then.
