------------------------------- MODULE Retry -------------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES phase, wire, moved, status, stop, usedWhileStopped
vars == <<phase,wire,moved,status,stop,usedWhileStopped>>
Init ==
 /\ phase = 0 /\ wire = {} /\ moved = {} /\ status = "none"
 /\ stop = 0 /\ usedWhileStopped = FALSE
Issue ==
 /\ stop # 1
 /\ (phase = 0 \/ (phase = 1 /\ (status = "fenced"
         \/ (Rule = "Optimistic" /\ status = "closed")
         \/ (Rule = "WeakProof" /\ status = "notFound"))))
 /\ phase' = phase + 1 /\ wire' = wire \cup {phase+1}
 /\ status' = "unknown" /\ usedWhileStopped' = (stop = 1)
 /\ UNCHANGED <<stop,moved>>
Land(i) ==
 /\ i \in wire /\ wire' = wire \ {i} /\ moved' = moved \cup {i}
 /\ UNCHANGED <<status,phase,stop,usedWhileStopped>>
Report ==
 /\ phase \in moved /\ status # "paid" /\ status' = "paid"
 /\ UNCHANGED <<phase,wire,moved,stop,usedWhileStopped>>
Close ==
 /\ status = "unknown" /\ status' = "closed"
 /\ UNCHANGED <<phase,wire,moved,stop,usedWhileStopped>>
Absence ==
 /\ status = "unknown" /\ phase \notin moved /\ status' = "notFound"
 /\ UNCHANGED <<phase,wire,moved,stop,usedWhileStopped>>
Fence ==
 /\ status \in {"unknown","closed","notFound"} /\ phase \notin moved
 /\ wire' = wire \ {phase} /\ status' = "fenced"
 /\ UNCHANGED <<phase,moved,stop,usedWhileStopped>>
Stop ==
 /\ stop < 2 /\ stop' = stop + 1
 /\ UNCHANGED <<phase,wire,moved,status,usedWhileStopped>>
Next == Issue \/ Report \/ Close \/ Fence \/ Absence \/ Stop \/ (\E i \in 1..2 : Land(i))
Spec == Init /\ [][Next]_vars
AtMostOnePaid == moved # {1,2}
OnePossibleEffect == (phase = 2 => 1 \notin (wire \cup moved))
NoNewWhileStopped == ~usedWhileStopped
NoSecondSuccess == ~(2 \in moved)
NoPaidDuringStop == ~(stop = 1 /\ status = "paid")
=============================================================================
