------------------------- MODULE CaseOrder -------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES stage, work, unsafe, delivered
vars == <<stage, work, unsafe, delivered>>
Init == stage = 0 /\ work = 0 /\ unsafe = FALSE /\ delivered = FALSE
Read ==
 /\ stage = 0 /\ work = 0 /\ work' = 1
 /\ UNCHANGED <<stage, unsafe, delivered>>
Register ==
 /\ stage = 0 /\ stage' = 1
 /\ UNCHANGED <<work, unsafe, delivered>>
Apply ==
 /\ stage = 1 /\ stage' = 2
 /\ UNCHANGED <<work, unsafe, delivered>>
Acknowledge ==
 /\ stage = 2 /\ stage' = 3
 /\ UNCHANGED <<work, unsafe, delivered>>
Grant ==
 /\ work = 1 /\ (stage < 2 \/ Rule = "Cached")
 /\ work' = 2 /\ unsafe' = (stage >= 2 \/ (Rule = "Local" /\ stage = 1))
 /\ UNCHANGED <<stage, delivered>>
LateDelivery ==
 /\ stage >= 2 /\ work = 2 /\ ~delivered /\ delivered' = TRUE
 /\ UNCHANGED <<stage, work, unsafe>>
Next == Read \/ Register \/ Apply \/ Acknowledge \/ Grant \/ LateDelivery \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
NoGrantAfterApply == ~unsafe
NoPendingRace == ~unsafe
NoLateDelivery == ~(stage = 3 /\ delivered)
NoStaleRead == ~(stage = 3 /\ work = 1)
====================================================================
