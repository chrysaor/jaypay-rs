------------------------- MODULE EvidenceCase -------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES winner, owner, due, failed, replayed
vars == <<winner, owner, due, failed, replayed>>
Init ==
 /\ winner = 0 /\ owner = 0 /\ due = 0 /\ failed = FALSE /\ replayed = FALSE
Abort ==
 /\ winner = 0 /\ ~failed /\ failed' = TRUE
 /\ owner' = IF Rule = "Split" THEN 1 ELSE owner
 /\ UNCHANGED <<winner, due, replayed>>
Open(i) ==
 /\ winner = 0 /\ winner' = i /\ owner' = i /\ due' = i
 /\ UNCHANGED <<failed, replayed>>
Retry ==
 /\ winner # 0 /\ ~replayed /\ replayed' = TRUE
 /\ owner' = IF Rule = "Replace" THEN 3 - winner ELSE owner
 /\ due' = IF Rule = "Delay" THEN due + 1 ELSE due
 /\ UNCHANGED <<winner, failed>>
Next == Abort \/ Open(1) \/ Open(2) \/ Retry \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
Assigned == owner = winner
Deadline == due = winner
NoRetry == ~(failed /\ replayed /\ winner = 2)
=======================================================================
