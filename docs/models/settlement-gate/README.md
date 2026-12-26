# Models of the settlement gate

Small models of the rules that [decision 0172](../../decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md) chose, and of the weaker rules it refused. `make verify STEPS=models` checks them with TLC. A rule that was refused has to keep failing, and a rule that was chosen has to keep passing.

The models are not the code. Each action of a model stands for a transaction or a promise of the bank that the code has to name. They hold no proof of the services together and no proof that nothing deadlocks.

## The cases

[`cases.json`](cases.json) lists every case: its module, its constants, the invariants it checks and what is expected of it.

| Expected | Meaning |
|---|---|
| `PASS` | TLC visits every state and no invariant breaks. The case pins the count of distinct states, so a model that shrank does not pass unseen. |
| `FAIL` | A rule that was refused. TLC has to find the counterexample. |
| `WITNESS` | The invariant says that something useful never happens, and TLC has to break it. It shows that the rule that was chosen still lets a payout, a lift or a second attempt through. |

A case that changes sides fails the step: a counterexample that is no longer found, or a rule that was chosen and now breaks.

## The modules

| Module | What it models | Rules |
|---|---|---|
| [`ReviewGate`](ReviewGate.tla) | A stop that waits for a clean reconciliation, four runs, two of them at once, and a ledger that breaks and is repaired twice. A run gets its number, reads its snapshot, finishes and is used at four different moments. | `Id` lifts on a larger run number. `Visible` lifts when the snapshot of the run saw every finding. `Epoch` lifts when the run read the revision the gate still has, and every finding raises the revision. `Once` is `Epoch` without the raise for a finding under a stop. |
| [`Admission`](Admission.tla) | The second payout of a settlement run that passed its check: admitted by payment-service, recorded in the ledger, permitted to be sent, carried out by the bank. One reconciliation read before the damage and one after it, and a stop of a staff member. | `AB` checks at the admission only. `D3` checks at the entry of the ledger too. `Both` checks again at the permission to send. `Batch` also holds new decisions while a reconciliation runs. |
| [`Scope`](Scope.tla) | Two merchants, three causes for everyone and three for one merchant, and one proof that waits to be applied. For [#735](https://github.com/chrysaor/jaypay-rs/issues/735) it adds a ledger that breaks for merchant A alone or for more merchants than a run lists, one run in flight beside one that reads and finishes at once, the switch for the stop of one merchant, and the hold of a deciding run. | `Separate` keeps every cause and lifts each by its own proof. `Shadow` drops a cause when another of its scope is open. `Ignore` applies a proof that is out of date. `Whole` is the rule proposed for #735: the transaction that lifts the global block of the ledger opens the block of the merchant, and the transaction that turns the switch off raises the block of the merchant to a global one. `Split` opens the block of the merchant in a second transaction. `Narrowed` closes the global block without a lift when a run lists merchants only. `Drop` closes the block of the merchant when the switch goes off. `Unlocked` finishes a run with the switch as the run read it. `Round` says what ends the hold of a deciding run: `Off` has no hold, `Clean` ends it on a clean pass only, `Blocked` also on a run that lists merchants and opens their blocks in the same transaction, and `Bare` on such a run with the blocks opened afterwards. |
| [`Retry`](Retry.tla) | One obligation and two request keys at the bank. A key the bank holds can still be carried out after a timeout or a close by a staff member. | `Optimistic` issues a new key after a close by a staff member. `WeakProof` issues one after an inquiry found no transfer. `Safe` issues one only after a fence: the bank moved nothing for the earlier key and never will. |
| [`RefundLine`](RefundLine.tla) | One payment, one refund and two quotes of its payout: the ledger records the payout and the refund, a refund is asked again with the other hint, and the answer about the first quote arrives after the second one. | `Line` says how the ledger picks the side of a refund: `Locked` reads the payout under the lock both writers take, `Unlocked` reads it before the lock, `Hint` takes what the caller asked. `Guard` says when a stale answer drops a quote: `Generation` only for the quote it was asked with, `NoAttempt` whenever no attempt exists. |
| [`Dispatch`](Dispatch.tla) | Two banking replicas, one committed permission to send, and an answer that can be delivered or lost. A stop can commit before or after the permission. | `Once` grants permission only on the first commit and sends repeats to inquiry. `ReplayAfterLoss` grants again after a lost answer. `IgnoreStop` lets a new permission commit under a stop. |
| [`Budget`](Budget.tla) | Two banking replicas share count and amount limits for each currency and merchant. The model tracks spending in the current verification round and unresolved payouts. | A grant uses both limits once. Verification clears round spending and final bank evidence releases unresolved exposure. |
| [`Verification`](Verification.tla) | One deciding run, a new ledger entry and a reservation for a different, existing obligation. The control revision can change between the snapshot and publication. | Only a current pass advances the round once. New entries and reservations wait from the start through publication. A failed run leaves the hold in place. |
| [`Recovery`](Recovery.tla) | An abandoned deciding run, its replacement and an interrupted publication. | The hold persists until the replacement passes and both limits advance together. A delayed result from the original run has no effect. |
| [`FreshVerification`](FreshVerification.tla) | A clean pass survives a crash before publication. Its proof may expire, its control revision may change, or a restore may replace the incarnation. | A current pass can still publish. A stale pass in the same incarnation can give way to one successor under the same hold. The successor must pass with its own read. |
| [`FirstGrant`](FirstGrant.tla) | The original caller and a trusted recovery worker compete for the same prepared attempt. A legacy confirmation or verification can intervene after either caller reads. | Recheck under the lock. Only one caller wins. A missing answer keeps exposure. Evidence can still confirm the movement and record a separate return during verification. |
| [`Cancellation`](Cancellation.tla) | One unresolved payout and a simulated bank that can fence execution by cancelling it. | Release usage once after the fence and preserve the round charge. |
| [`Movement`](Movement.tla) | One verified movement and its payout reservation. | Commit the evidence, posting and release together, once. |
| [`Return`](Return.tla) | One confirmed movement with a linked return, an interrupted commit and a retry. | Record the evidence and reversal together once and preserve the original confirmation. |
| [`EvidenceCase`](EvidenceCase.tla) | Two callers compete to assign a held attempt and retry after an interrupted commit. | Keep the first committed assignee and deadline. |
| [`CaseOrder`](CaseOrder.tla) | A recovery worker reads an attempt before a bank case opens. | Order the ledger hold and the first grant under the same obligation lock. |
| [`Inquiry`](Inquiry.tla) | Up to two bank inquiry observations for one attempt. | Append each observation and retain unresolved usage. |
| [`Cutover`](Cutover.tla) | A stopped sender transition after payout authority reaches `MONEY`. A delayed permission can still cause a late movement. | `Stopped` requires evidence for every outstanding item and denies both new and established writer and sender paths. `AfterVerification` restricts the rollback witness to a completed first verification. |

[`dispatch_policy.py`](dispatch_policy.py) is the table of what may follow each set of facts about one obligation: a first send, a next send, an inquiry only, a hold or a case. It decides all 131,072 inputs and 720 orders of six facts, and fails when a send is permitted without a fence or a movement is answered with anything but its evidence or a case. It decides a new send only, never a refund or an entry of the ledger.

## What the models showed

- `id_order`: a clean run with the larger number can have read the older snapshot, so a lift on run numbers lifts over a finding it never saw. `revision` and `visible` refuse it.
- `skip_increment`: a finding under a stop that does not raise the revision is lost the same way.
- `ab_post`, `ab_detect`: a check at the admission lets the entry and the send through after a stop.
- `d3_send`: a check at the entry of the ledger still lets a payout that is already recorded reach the bank after a stop. `two_gates` refuses it.
- `old_completion`, `damage_window`, `physical_time`: three things no gate prevents. A clean read from before the damage can finish first after it, a payout can be permitted between the damage and its finding, and a payout that was permitted can arrive after a stop. A limit on what is paid between two verifications bounds the first two, and only a contract with the bank can stop the third.
- `shadow_loss`, `stale_resolution`: one cause that hides another, and a proof that is out of date, both let a payout through under an open cause.
- The rules for the stop of one merchant are a proposal for [#735](https://github.com/chrysaor/jaypay-rs/issues/735). No decision has chosen them and no code follows them yet. In these cases the ledger of merchant A breaks first and merchant B stands for the merchant that takes a run over its limit of 100, so one broken merchant reads as `MERCHANT_ONLY` and two read as `GLOBAL`. `Sound` fails when a merchant is paid after a finished run reported it and while it has stayed broken since. `merchant_stop` checks 44,277 states with no deciding round.
- `split_release`: a lift that closes the global block and leaves the block of A to a second transaction pays A between the two. `narrowed_by_itself`: a run reads A alone, the second merchant breaks, another run finds both and opens the global block, and the first run then finishes, closes the global block without a lift and lets B be paid. `off_without_promotion`: turning the switch off closes the block of A, and A is paid. `switch_read_outside_the_lock`: a run that read the switch before it went off opens a block of one merchant afterwards. The gate keeps every open block, so the case names `GlobalWhenOff` and not `Sound`.
- Six witnesses show that `Whole` is not idle: a global block narrowed to A in one transaction, a global block opened again after the narrowing when the second merchant breaks, the block of A lifted by a clean run, the block of A raised to a global one when the switch goes off, B paid while A is stopped, and a stop of a staff member beside a finding for the same merchant.
- Whether a run that lists merchants only may end the hold of a deciding run is not decided. The owner has not chosen, and the model holds both answers. With `Clean`, `round_after_clean_pass` checks 144,440 states: no hold ends while a finding stands, and `round_waits_for_everyone` reaches the state in which only A is found, only the block of A is open and B waits as well until the ledger of A is repaired. With `Blocked`, `round_beside_a_block` checks 169,548 states: the run that opens the block of A ends the hold in the same transaction, no merchant with a standing finding is paid, and `other_merchant_paid_in_the_new_round` shows B paid while A stays stopped. `round_without_the_block` refuses a third way: a hold that ends before the block of A opens pays A.
- What these cases leave out: a block of a second merchant, so a lift by a run that lists other merchants only is not modelled. Rows that a run counted and did not list. More than three changes of the ledger, four runs or two turns of the switch. A payout that started before a stop. The model also does not separate a lift that a staff member asked for from a close without one: `narrowed_by_itself` fails because the run is out of date, and the same close by a run that read the current revision passed `Sound` in a check by hand that no case records.
- `refund_line_unlocked`, `refund_line_by_hint`: a side read before the lock, or taken from the caller, records a refund as before a payout the ledger holds or after one it does not. `refund_line` refuses both and gives a repeat the side that was kept.
- `late_stale_answer`: a guard that only asks whether an attempt exists lets the late answer about the first quote erase the second, which the ledger recorded. The generation refuses it, and `replacement_quote_possible` and `refund_before_the_payout_possible` show that a second quote and a refund before the payout still happen.
- `closed_retry`, `absence_retry`: a second key after a close by a staff member, or after an inquiry that found nothing, pays one obligation twice though the bank applies each key once.
- `replayed_grant_after_loss` catches a second grant before any send in the trace `Commit(1) → Lose → Retry(1)`. `dispatch_ignores_stop` catches a new grant in `StopOrLift → Commit(1)`.
- `dispatch_once` checks 51 distinct states. The witnesses `dispatch_send_possible`, `dispatch_inquiry_after_loss` and `dispatch_late_answer` show that the first replica can send, the second can inquire after loss, and an answer to a grant committed before a stop can arrive and be used after the stop. The service tests for these rules are tracked in [#731](https://github.com/chrysaor/jaypay-rs/issues/731).
- `budget_local` catches two replicas exceeding a shared cap. `budget_ignore_count`, `budget_ignore_merchant` and `budget_ignore_merchant_count` catch omitted limit checks. `budget_expire` catches a timeout releasing exposure, `budget_refund` catches final evidence returning capacity to the same round and `budget_repeat` catches a retry charging twice.
- TLC checked 3,330 states for shared limits, two states for the unapproved zero limit, 1,442 states for the currency count case and 3,330 states for the merchant count case. The witnesses use fictional caps to show a retry on the other replica, progress after verification and final evidence, and independent limits across currencies. Service implementation and tests are tracked in [#732](https://github.com/chrysaor/jaypay-rs/issues/732).

- `verification_safe` checks 37 states. Removing the hold, advancing before a pass, accepting a stale pass and replaying publication each break an invariant. The witness `verification_resume` reaches both decisions after publication. The model covers a single round change. The budget model checks how much can be reserved afterwards. See the [PostgreSQL tests](../../testing.md#models) for the limits of the experiment.

- `recovery_safe` checks 16 states. The weaker rules release the hold after abandonment, start two replacements, accept a late result, split the limit update or replay publication. The witness `recovery_resume` reaches a successful retry after an interrupted publication and rejects a replay.

- `fresh_safe` checks 30 states for one replacement and one round change. The nine weaker rules replace a current pass, cross a restore, drop the hold, admit a second successor, accept a late publication, publish stale proof, skip the fresh pass, borrow another run's read or advance twice. The witnesses `fresh_renewal` and `fresh_revision` reach publication by the successor after expiry and a revision change respectively, with an old publisher and a repeated request. The witness `fresh_retry` reaches a retry while the first pass is still current.

- `first_grant_safe` checks 64 states for [0206](../../decisions/archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md). Seven weaker rules grant twice, overlook a confirmation, accept a legacy confirmation after a grant, ignore a verification, release on loss, post a movement twice or reverse it twice. The recovery witness lets the worker win while the original caller still holds its earlier read. The evidence witness delays a movement until verification and reaches a reversal after a lost answer. The model assumes one immutable attempt, one verified movement and its return. It does not test caller identity, the bank or the scheduler.
- `cancellation_safe` checks seven states. Four weaker rules release on an observation alone, let a late send run after cancellation, release twice or restore round spending. The witness reaches a release after a verified cancellation.
- `movement_safe` checks seven states. Four weaker rules release usage before commit, post without recording the proof, accept a lookup as proof or post again on retry. The witness reaches confirmation and retry after an interrupted commit.
- `return_safe` checks nine states. Five weaker rules accept a return before confirmation, guess the link, commit evidence alone, reverse twice or erase the confirmation. The witness reaches reversal and retry after an interrupted commit.
- `evidence_case_safe` checks ten states. The weaker rules expose a partial assignment, a replaced assignee and a delayed deadline. The witness reaches a committed case and replay after a failed commit.
- `case_order_safe` checks 14 states of a ledger hold. Stage 0 has no case, 1 has a local case awaiting the ledger, 2 has a committed ledger hold and 3 has its acknowledgment. A local case alone cannot recall a worker that already read the attempt. A cached read must never authorize a grant after stage 2. A grant committed earlier can arrive after acknowledgment. Keep its charge and inquire. A missing acknowledgment leaves the caller uncertain until it retrieves the durable ledger result. The isolated PostgreSQL tests exercise both commit orders. See the [tests](../../testing.md#models).
- `inquiry_safe` checks 13 states. The weaker rules overwrite an earlier observation or release usage after a cancellation response. The conflict witness keeps a cancellation followed by reported movement in the same history.

- `cutover_stopped` covers 52 distinct states. The five weaker rules move rights with a delayed grant or an unresolved transfer, retain a pooled writer or a bank credential, reopen P2 or restore legacy authority. Each breaks its named invariant. Three witnesses reach verification, stopped rollback and rollback after verification. Rollback discards the previous probe results and requires all four denials again.

## What the code has to reproduce

The review that came with the models ran 19 checks on a throwaway PostgreSQL 18 schema with two connections. They are not in the gate, because their tables are not the tables of the services. Each becomes a test on the real schema in the issue that builds its part.

| Check | Issue |
|---|---|
| A run with the larger number and the older snapshot is refused as a proof | [#729](https://github.com/chrysaor/jaypay-rs/issues/729) |
| A proof lifts the cause it names and no other, and cannot be used twice | #729 |
| A fresh proof after the repair lifts the last cause | #729 |
| A lock on rows that do not exist protects nothing, so the control row always exists | #729 |
| A payout that holds the shared lock makes a stop wait or time out, and the stop holds once it commits | #729 |
| A stop that holds the exclusive lock makes a payout fail closed, and another merchant stays payable under a stop of one | #729, [#735](https://github.com/chrysaor/jaypay-rs/issues/735) |
| A lift by a staff member does not remove a finding of the same merchant | #729 |
| A stop and its lift between a proof and its use make the proof out of date | #729 |
| A process that dies before it publishes rolls back the result and the block together, and the run it registered still blocks | #729 |
| A run that was abandoned cannot be finished by a late writer | #729 |
| An admission window that ran out, and a missing control row, both refuse | #729 |
| A payout larger than the payable is refused even without a hold, and a repeat does not debit twice | [#730](https://github.com/chrysaor/jaypay-rs/issues/730) |
| One debit funds one obligation, and the refusal rolls back the balance and the outbox | #730 |
| A refund and a payout of one payment at once end with one side in both services, a repeat with the other hint gets the side that was kept, and a late answer about an earlier quote leaves the later one | #730, `tests/refund_line_beside_money.rs` of payment-service |
| A stop after the entry of the ledger refuses the permission to send, as do an old revision and a changed request | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| Two requests for one permission get one grant and one answer to inquire, and a second key is refused | #731 |
| The limit refuses the next permission in the same transaction | [#732](https://github.com/chrysaor/jaypay-rs/issues/732) |
| Protecting the held amount alone is weaker than checking that the payable covers the payout | #730 |
| A payout that waited behind a stop reads the new revision once the stop commits | #729 |
| A grant that did not commit leaves nothing, and a lost answer after the commit allows an inquiry only | #731 |
| The old binary can neither write a payout nor send it, including through an established connection after rollback | [#733](https://github.com/chrysaor/jaypay-rs/issues/733), [stopped sender rehearsal](../../runbooks/payout-sender-cutover.md) |

## Running one case

`make verify STEPS=models` writes the configuration and the log of each case to `build/models/settlement-gate/<case>/`. The trace of a counterexample is in its `log.txt`.

## Adding a case

A counterexample found in a review, in a test or in production is added here first: the action that allows it, a case that fails on the weak rule and a case that passes on the fix. Then the test of the code follows.
