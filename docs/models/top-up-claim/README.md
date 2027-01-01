# Claim a top-up before a charge

[Decision 0250](../../decisions/archive/0.23.0/0250-claim-a-top-up-before-charging-the-bank.md) uses the existing account check. Run `make verify STEPS=models`. The [case format](../settlement-gate/README.md#the-cases) checks the reachable states of the chosen rules, counterexamples for the rejected rules and witnesses for useful outcomes.

[TopUpClaim](TopUpClaim.tla) starts after a free request id was observed. A balance change can claim the same id. The account check queues a claim. Only an answer for the same live claim can queue a bank charge. Each phase change and the messages it adds stand for one Outlast transaction. Work remains available for late delivery. Two senders share one bank key. A lost reply can leave a committed claim, charge, credit or return. An early void closes the id. After the charge was queued, a reversal can fence a late charge or return a completed one.

The progress check assumes that some enabled work eventually progresses, including a bank decision or a cancellation. A handoff to review ends the saga in this model. It does not settle the funds. The model assumes durable commits and bank deduplication. It does not model credentials, amounts, time in seconds or a database restored to an earlier point.

[TopUpCutover](TopUpCutover.tla) checks the [switch procedure](../../runbooks/wallet-top-ups.md#switch-to-the-ledger-claim). Stopping an old worker can leave a charge in its queue. An empty queue can leave a charge in flight. Restarting the old writer can open the window again. The switch requires both kinds of work to finish and the old writer to stay out.
