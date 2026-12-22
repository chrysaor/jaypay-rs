---------------------------- MODULE Verification ----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES phase, revision, snapshot, round, entry, grant, breach
vars == <<phase, revision, snapshot, round, entry, grant, breach>>

Init ==
 /\ phase = "idle" /\ revision = 1 /\ snapshot = 0 /\ round = 1
 /\ entry = 0 /\ grant = 0 /\ breach = FALSE

Start ==
 /\ phase = "idle" /\ phase' = "running" /\ snapshot' = revision
 /\ UNCHANGED <<revision, round, entry, grant, breach>>
Change ==
 /\ phase \in {"running", "passed"} /\ revision = 1 /\ revision' = 2
 /\ UNCHANGED <<phase, snapshot, round, entry, grant, breach>>
Finish ==
 /\ phase = "running" /\ phase' \in {"passed", "failed"}
 /\ UNCHANGED <<revision, snapshot, round, entry, grant, breach>>
Publish ==
 /\ phase = "passed" \/ (Rule = "Replay" /\ phase = "applied" /\ round = 2)
    \/ (Rule = "Early" /\ phase \in {"running","failed"})
 /\ Rule = "Stale" \/ revision = snapshot
 /\ phase' = "applied" /\ round' = round + 1
 /\ breach' = (breach \/ phase \in {"running","failed"})
 /\ UNCHANGED <<revision, snapshot, entry, grant>>
Open == phase \in {"idle","applied"}
Decide ==
 /\ Open \/ Rule = "Unheld"
 /\ (entry = 0 /\ entry' = round /\ UNCHANGED grant)
    \/ (grant = 0 /\ grant' = round /\ UNCHANGED entry)
 /\ breach' = (breach \/ ~Open)
 /\ UNCHANGED <<phase, revision, snapshot, round>>
Next == Start \/ Change \/ Finish \/ Publish \/ Decide
Spec == Init /\ [][Next]_vars
Hold == ~breach
Fresh == round = 1 \/ snapshot = revision
Once == round <= 2
NoResume == ~(phase = "applied" /\ entry = 2 /\ grant = 2)
=============================================================================
