---------------------------- MODULE Verification ----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES phase, stop, limits, snapshot, round, entry, grant, breach
vars == <<phase, stop, limits, snapshot, round, entry, grant, breach>>

Init ==
 /\ phase = "idle" /\ stop = 0 /\ limits = FALSE /\ snapshot = 0 /\ round = 1
 /\ entry = 0 /\ grant = 0 /\ breach = FALSE

Revision == stop + 1
Stopped == stop \in {1, 3}
Open == phase \in {"idle","applied"}
StopOrLift ==
 /\ stop < 3 /\ phase # "applied" /\ stop' = stop + 1
 /\ UNCHANGED <<phase, limits, snapshot, round, entry, grant, breach>>
Approve ==
 /\ ~limits /\ Stopped /\ Open /\ limits' = TRUE
 /\ UNCHANGED <<phase, stop, snapshot, round, entry, grant, breach>>
Start ==
 /\ phase = "idle" /\ phase' = "running" /\ snapshot' = Revision
 /\ limits \/ Rule = "DecideWithoutLimits"
 /\ ~Stopped \/ Rule = "DecideUnderStop"
 /\ UNCHANGED <<stop, limits, round, entry, grant, breach>>
Finish ==
 /\ phase = "running" /\ phase' \in {"passed", "failed"}
 /\ UNCHANGED <<stop, limits, snapshot, round, entry, grant, breach>>
Publish ==
 /\ phase = "passed" \/ (Rule = "Replay" /\ phase = "applied" /\ round = 2)
    \/ (Rule = "Early" /\ phase \in {"running","failed"})
 /\ limits
 /\ Rule = "Stale" \/ Revision = snapshot
 /\ phase' = "applied" /\ round' = round + 1
 /\ breach' = (breach \/ phase \in {"running","failed"})
 /\ UNCHANGED <<stop, limits, snapshot, entry, grant>>
Decide ==
 /\ Open \/ Rule = "Unheld"
 /\ (entry = 0 /\ entry' = round /\ UNCHANGED grant)
    \/ (grant = 0 /\ grant' = round /\ UNCHANGED entry)
 /\ breach' = (breach \/ ~Open)
 /\ UNCHANGED <<phase, stop, limits, snapshot, round>>
Next == StopOrLift \/ Approve \/ Start \/ Finish \/ Publish \/ Decide
Spec == Init /\ [][Next]_vars
Hold == ~breach
Fresh == round = 1 \/ snapshot = Revision
Once == round <= 2
Approvable == (~limits \/ Stopped) => (Open \/ snapshot < Revision)
NoResume == ~(phase = "applied" /\ entry = 2 /\ grant = 2)
=============================================================================
