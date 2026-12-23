-------------------------- MODULE Movement --------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES proof, posted, recorded, held, interrupted, retry
vars == <<proof, posted, recorded, held, interrupted, retry>>
Init ==
 /\ proof = FALSE /\ posted = 0 /\ recorded = FALSE
 /\ held = TRUE /\ interrupted = FALSE /\ retry = FALSE
Verify ==
 /\ ~proof /\ proof' = TRUE
 /\ UNCHANGED <<posted, recorded, held, interrupted, retry>>
Abort ==
 /\ proof /\ ~recorded /\ ~interrupted /\ interrupted' = TRUE
 /\ held' = (Rule # "Early")
 /\ posted' = IF Rule = "Partial" THEN 1 ELSE posted
 /\ UNCHANGED <<proof, recorded, retry>>
Commit ==
 /\ (proof \/ Rule = "Lookup") /\ ~recorded
 /\ posted' = posted + 1 /\ recorded' = TRUE /\ held' = FALSE
 /\ UNCHANGED <<proof, interrupted, retry>>
Replay ==
 /\ recorded /\ ~retry /\ retry' = TRUE
 /\ posted' = IF Rule = "Repeat" THEN posted + 1 ELSE posted
 /\ UNCHANGED <<proof, recorded, held, interrupted>>
Next == Verify \/ Abort \/ Commit \/ Replay \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
Verified == recorded => proof
Atomic == (held = ~recorded) /\ ((posted > 0) = recorded)
Once == posted <= 1
NoRecovery == ~(interrupted /\ retry /\ recorded /\ posted = 1 /\ ~held)
=====================================================================
