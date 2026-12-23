-------------------------- MODULE Return --------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES confirmed, linked, reversals, evidence, aborted, retried
vars == <<confirmed, linked, reversals, evidence, aborted, retried>>
Init ==
 /\ confirmed = FALSE /\ linked = FALSE /\ reversals = 0
 /\ evidence = FALSE /\ aborted = FALSE /\ retried = FALSE
Confirm ==
 /\ ~confirmed /\ confirmed' = TRUE
 /\ UNCHANGED <<linked, reversals, evidence, aborted, retried>>
Link ==
 /\ ~linked /\ linked' = TRUE
 /\ UNCHANGED <<confirmed, reversals, evidence, aborted, retried>>
Ready == (confirmed \/ Rule = "Early") /\ (linked \/ Rule = "Guess") /\ ~evidence
Abort ==
 /\ Ready /\ ~aborted /\ aborted' = TRUE
 /\ evidence' = (Rule = "Split")
 /\ UNCHANGED <<confirmed, linked, reversals, retried>>
Reverse ==
 /\ Ready /\ reversals' = reversals + 1 /\ evidence' = TRUE
 /\ confirmed' = (confirmed /\ Rule # "Erase")
 /\ UNCHANGED <<linked, aborted, retried>>
Replay ==
 /\ evidence /\ ~retried /\ retried' = TRUE
 /\ reversals' = IF Rule = "Repeat" THEN reversals + 1 ELSE reversals
 /\ UNCHANGED <<confirmed, linked, evidence, aborted>>
Next == Confirm \/ Link \/ Abort \/ Reverse \/ Replay \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
Bound == evidence => (confirmed /\ linked)
Atomic == evidence = (reversals > 0)
Once == reversals <= 1
NoRetry == ~(aborted /\ retried /\ reversals = 1)
===================================================================
