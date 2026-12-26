---------------------------- MODULE TopUpCutover ----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES old, pending, inflight, strict, sent, proof, paused
vars == <<old,pending,inflight,strict,sent,proof,paused>>
Init == /\ old = TRUE /\ pending = FALSE /\ inflight = FALSE /\ strict = FALSE
        /\ sent = FALSE /\ proof = FALSE /\ paused = FALSE
Queue ==
 /\ old /\ ~paused /\ ~pending /\ pending' = TRUE
 /\ UNCHANGED <<old,inflight,strict,sent,proof,paused>>
Pick ==
 /\ pending /\ ~inflight /\ pending' = FALSE /\ inflight' = TRUE
 /\ UNCHANGED <<old,strict,sent,proof,paused>>
Arrive ==
 /\ inflight /\ inflight' = FALSE /\ sent' = (sent \/ strict)
 /\ UNCHANGED <<old,pending,strict,proof,paused>>
Pause ==
 /\ ~paused /\ paused' = TRUE
 /\ UNCHANGED <<old,pending,inflight,strict,sent,proof>>
Retire ==
 /\ paused /\ old /\ old' = FALSE
 /\ UNCHANGED <<pending,inflight,strict,sent,proof,paused>>
Enable ==
 /\ paused /\ ~old /\ ~strict
 /\ (Rule = "WorkersOnly" \/ ~pending)
 /\ (Rule \in {"WorkersOnly","QueueOnly"} \/ ~inflight)
 /\ strict' = TRUE /\ paused' = FALSE
 /\ UNCHANGED <<old,pending,inflight,sent,proof>>
RestoreOld ==
 /\ strict /\ Rule = "Rollback" /\ ~old /\ old' = TRUE
 /\ UNCHANGED <<pending,inflight,strict,sent,proof,paused>>
NewCharge ==
 /\ strict /\ ~paused /\ ~proof /\ proof' = TRUE
 /\ UNCHANGED <<old,pending,inflight,strict,sent,paused>>
Next == Queue \/ Pick \/ Arrive \/ Pause \/ Retire \/ Enable \/ RestoreOld \/ NewCharge
Spec == Init /\ [][Next]_vars
NoUnclaimed == ~sent
CanCharge == ~proof
=============================================================================
