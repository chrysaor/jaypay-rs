----------------------------- MODULE Action -----------------------------
EXTENDS Naturals, FiniteSets
CONSTANT Rule
VARIABLES debt, due, reserved, approved, revision, posted, outside, stale, lost, tookDue
vars == <<debt, due, reserved, approved, revision, posted, outside, stale, lost, tookDue>>
Actions == {"receipt", "copy", "loss"}
Receipts == {"receipt", "copy"}
Init ==
 /\ debt = 3 /\ due = 1 /\ reserved = FALSE
 /\ approved = [a \in Actions |-> 0] /\ revision = 1
 /\ posted = [a \in Actions |-> 0]
 /\ outside = FALSE /\ stale = FALSE /\ lost = FALSE /\ tookDue = FALSE
Available == debt > due
Approve(a) ==
 /\ (Available \/ Rule = "IgnoreDue") /\ posted[a] = 0 /\ approved[a] # revision
 /\ approved' = [approved EXCEPT ![a] = revision]
 /\ UNCHANGED <<debt, due, reserved, revision, posted, outside, stale, lost, tookDue>>
Used == posted["receipt"] + posted["copy"]
OtherUse ==
 /\ ~outside /\ Used = 0 /\ outside' = TRUE
 /\ UNCHANGED <<debt, due, reserved, approved, revision, posted, stale, lost, tookDue>>
Sale ==
 /\ ~reserved /\ reserved' = TRUE /\ due' = due + 1
 /\ revision' = revision + 1
 /\ UNCHANGED <<debt, approved, posted, outside, stale, lost, tookDue>>
Offset ==
 /\ due > 0 /\ debt > 0 /\ due' = due - 1 /\ debt' = debt - 1
 /\ revision' = revision + 1
 /\ UNCHANGED <<reserved, approved, posted, outside, stale, lost, tookDue>>
Post(a) ==
 /\ approved[a] > 0 /\ debt > 0
 /\ posted[a] = 0 \/ (Rule = "Replay" /\ a = "loss" /\ lost)
 /\ approved[a] = revision \/ Rule = "Stale" \/ (Rule = "Replay" /\ lost /\ a = "loss")
 /\ Available \/ Rule = "IgnoreDue"
 /\ a \notin Receipts \/ (Rule = "IdOnly" /\ ~outside) \/ (Used = 0 /\ (~outside \/ Rule = "LocalOnly"))
 /\ posted' = [posted EXCEPT ![a] = @ + 1]
 /\ revision' = revision + 1 /\ debt' = debt - 1
 /\ tookDue' = (tookDue \/ ~Available)
 /\ stale' = (stale \/ approved[a] # revision)
 /\ UNCHANGED <<due, reserved, approved, outside, lost>>
LoseReply ==
 /\ posted["loss"] = 1 /\ ~lost /\ lost' = TRUE
 /\ UNCHANGED <<debt, due, reserved, approved, revision, posted, outside, stale, tookDue>>
Next == Sale \/ Offset \/ OtherUse \/ LoseReply \/ (\E a \in Actions : Approve(a) \/ Post(a))
Spec == Init /\ [][Next]_vars
OneReceipt == Used <= 1 /\ (outside => Used = 0)
OneEffect == \A a \in Actions : posted[a] <= 1
Fresh == ~stale
OffsetTotal == (IF reserved THEN 2 ELSE 1) - due
Books == debt + Used + posted["loss"] + OffsetTotal = 3
Protected == ~tookDue
NoPartial == ~(Used = 1 /\ posted["loss"] = 1 /\ debt > 0)
NoSettlement == ~(lost /\ debt = 0 /\ due = 0 /\ Used = 1 /\ posted["loss"] = 1)
=============================================================================
