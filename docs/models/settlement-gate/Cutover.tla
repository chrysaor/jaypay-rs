------------------------------ MODULE Cutover -------------------------------
CONSTANT Rule
VARIABLES phase, gates, pending, access, denied, effects
vars == <<phase, gates, pending, access, denied, effects>>
Writers == {"FreshWriter", "PooledWriter"}
Senders == {"BankCredential", "BankConnection"}
Paths == Writers \cup Senders
Closed == [authority |-> "MONEY", staffStop |-> TRUE, p1 |-> FALSE, p2 |-> FALSE, limit |-> 0]
Init ==
 /\ phase = "Drain" /\ gates = Closed
 /\ pending = {"Permit", "DelayedGrant", "Sent"}
 /\ access = Paths /\ denied = {} /\ effects = {}
Drain(old, replacement) ==
 /\ phase = "Drain" /\ old \in pending
 /\ pending' = (pending \ {old}) \cup replacement
 /\ UNCHANGED <<phase, gates, access, denied, effects>>
Timeout == Drain("Sent", {"Unknown"})
LateSend == Drain("DelayedGrant", {"LateMovement"})
ResolveWithEvidence(item) == Drain(item, {})
MoveRights ==
 /\ phase = "Drain" /\ gates = Closed
 /\ IF Rule = "PermitOnly" THEN "Permit" \notin pending ELSE pending = {}
 /\ phase' = "Probe"
 /\ access' = CASE Rule = "KeepSession" -> {"PooledWriter"}
                 [] Rule = "KeepCredential" -> {"BankCredential"}
                 [] OTHER -> {}
 /\ UNCHANGED <<gates, pending, denied, effects>>
TryOldBinary(path) ==
 /\ phase # "Drain"
 /\ IF path \in access
       THEN /\ effects' = effects \cup {path} /\ UNCHANGED denied
       ELSE /\ denied' = denied \cup {path} /\ UNCHANGED effects
 /\ UNCHANGED <<phase, gates, pending, access>>
Verify ==
 /\ phase \in {"Probe", "ProbeRollback"} /\ gates = Closed
 /\ denied = Paths /\ effects = {}
 /\ phase' = IF phase = "Probe" THEN "Verified" ELSE "RolledBack"
 /\ UNCHANGED <<gates, pending, access, denied, effects>>
Rollback ==
 /\ phase \in {"Probe", "Verified"} /\ gates = Closed
 /\ (Rule # "AfterVerification" \/ phase = "Verified")
 /\ phase' = "ProbeRollback" /\ denied' = {}
 /\ gates' = CASE Rule = "ReopenP2" -> [Closed EXCEPT !.p2 = TRUE]
                [] Rule = "RestoreLegacy" -> [Closed EXCEPT !.authority = "LEGACY"]
                [] OTHER -> Closed
 /\ access' = IF Rule = "RestoreLegacy" THEN Paths ELSE access
 /\ UNCHANGED <<pending, effects>>
Next == Timeout \/ LateSend \/ MoveRights \/ Verify \/ Rollback
        \/ (\E item \in pending : ResolveWithEvidence(item))
        \/ (\E path \in Paths : TryOldBinary(path))
Spec == Init /\ [][Next]_vars
StopsHeld == gates.staffStop /\ gates.authority = "MONEY"
DrainedBeforeRights == phase = "Drain" \/ pending = {}
OldWriterFenced == effects \cap Writers = {}
OldSenderFenced == effects \cap Senders = {}
AdmissionStaysClosed == ~gates.p1 /\ ~gates.p2 /\ gates.limit = 0
RollbackSafe == phase \in {"ProbeRollback", "RolledBack"} => gates = Closed /\ access = {}
NoVerified == phase # "Verified"
NoRollback == phase # "RolledBack"
=============================================================================
