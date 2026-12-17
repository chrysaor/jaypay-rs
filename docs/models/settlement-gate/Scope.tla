------------------------------- MODULE Scope --------------------------------
EXTENDS Naturals, FiniteSets
CONSTANT Rule
VARIABLES used, debt, active, stamp, proof, target, obsolete, leak, otherPaid
vars == <<used,debt,active,stamp,proof,target,obsolete,leak,otherPaid>>
Staff == {"staffG","staffA"}
Global == {"staffG","badG","gap"}
Reasons == Global \cup {"staffA","badA1","badA2"}
Applies(r,m) == r \in Global \/ m = "A"
SameScope(x,y) == (x \in Global) = (y \in Global)
Init ==
 /\ used = {} /\ debt = {} /\ active = {} /\ stamp = 0
 /\ proof = 0 /\ target = "" /\ obsolete = FALSE /\ leak = FALSE /\ otherPaid = FALSE
Open(r) ==
 /\ r \notin used /\ used' = used \cup {r} /\ debt' = debt \cup {r}
 /\ active' = IF Rule = "Shadow" /\ (\E a \in active : SameScope(a,r))
                 THEN active ELSE active \cup {r}
 /\ stamp' = stamp+1
 /\ UNCHANGED <<proof,target,obsolete,leak,otherPaid>>
LiftStaff(r) ==
 /\ r \in (Staff \cap active)
 /\ debt' = debt \ {r} /\ active' = active \ {r} /\ stamp' = stamp+1
 /\ UNCHANGED <<used,proof,target,obsolete,leak,otherPaid>>
Prove(r) ==
 /\ r \in (active \ Staff) /\ target = ""
 /\ target' = r /\ proof' = stamp
 /\ UNCHANGED <<used,active,debt,stamp,obsolete,leak,otherPaid>>
Apply ==
 /\ target # ""
 /\ LET ok == proof = stamp \/ Rule = "Ignore"
    IN /\ active' = IF ok THEN active \ {target} ELSE active
       /\ debt' = IF ok THEN debt \ {target} ELSE debt
       /\ stamp' = IF ok THEN stamp+1 ELSE stamp
       /\ obsolete' = (obsolete \/ (ok /\ proof # stamp))
 /\ target' = "" /\ proof' = 0
 /\ UNCHANGED <<used,leak,otherPaid>>
Commit(m) ==
 /\ ~(\E r \in active : Applies(r,m))
 /\ leak' = (leak \/ (\E r \in debt : Applies(r,m)))
 /\ otherPaid' = (otherPaid \/ (m = "B" /\ "badA1" \in debt))
 /\ UNCHANGED <<used,debt,active,stamp,proof,target,obsolete>>
DoProof == \E r \in Reasons : Prove(r)
DoStaff == \E r \in Staff : LiftStaff(r)
Next == (\E r \in Reasons : Open(r)) \/ DoStaff \/ DoProof \/ Apply
        \/ (\E m \in {"A","B"} : Commit(m))
Spec == Init /\ [][Next]_vars /\ WF_vars(DoProof) /\ WF_vars(Apply) /\ WF_vars(DoStaff)
Retained == active = debt
Safe == ~leak /\ ~obsolete
NeverPaidOther == ~otherPaid
EventuallyClear == <>[](debt = {})
=============================================================================
