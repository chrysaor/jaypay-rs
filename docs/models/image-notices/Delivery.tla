----------------------------- MODULE Delivery -----------------------------
EXTENDS Naturals, FiniteSets
CONSTANT Rule
Keys == 0..2
Workers == {"daily", "runtime"}
VARIABLES pending, owners, effects, receipts, reconciled, released
vars == <<pending, owners, effects, receipts, reconciled, released>>

Init ==
 /\ pending = {}
 /\ owners = [k \in Keys |-> {}]
 /\ effects = [k \in Keys |-> 0]
 /\ receipts = {}
 /\ reconciled = {}
 /\ released = {}

Claim(k, w) ==
 /\ k = 0 \/ 0 \in receipts
 /\ k \notin receipts
 /\ k \notin pending \/ (Rule = "StaleRead" /\ owners[k] # {} /\ effects[k] = 0)
 /\ w \notin owners[k]
 /\ pending' = pending \cup {k}
 /\ owners' = [owners EXCEPT ![k] = @ \cup {w}]
 /\ UNCHANGED <<effects, receipts, reconciled, released>>

Finish(k, w, delivered, acknowledged) ==
 /\ w \in owners[k]
 /\ acknowledged => delivered
 /\ effects[k] < 2
 /\ owners' = [owners EXCEPT ![k] = @ \ {w}]
 /\ effects' = [effects EXCEPT ![k] = IF delivered THEN @ + 1 ELSE @]
 /\ receipts' = IF acknowledged THEN receipts \cup {k} ELSE receipts
 /\ UNCHANGED <<pending, reconciled, released>>

Confirm(k) ==
 /\ k \in pending \ receipts
 /\ effects[k] = 1 \/ Rule = "AssumeSuccess"
 /\ receipts' = receipts \cup {k}
 /\ reconciled' = reconciled \cup {k}
 /\ UNCHANGED <<pending, owners, effects, released>>

Release(k) ==
 /\ k \in pending \ receipts
 /\ owners[k] = {} \/ Rule = "LiveOwner"
 /\ effects[k] = 0 \/ Rule = "BlindRetry"
 /\ pending' = pending \ {k}
 /\ released' = released \cup {k}
 /\ UNCHANGED <<owners, effects, receipts, reconciled>>

Next ==
 \E k \in Keys :
    \/ Confirm(k)
    \/ Release(k)
    \/ \E w \in Workers :
          \/ Claim(k, w)
          \/ Finish(k, w, FALSE, FALSE)
          \/ Finish(k, w, TRUE, FALSE)
          \/ Finish(k, w, TRUE, TRUE)

Spec == Init /\ [][Next]_vars
OneEffect == \A k \in Keys : effects[k] <= 1
NoFalseReceipt == \A k \in receipts : effects[k] = 1
NoRecovery == ~(receipts = Keys /\ reconciled = {0, 2} /\ released = {1})
=============================================================================
