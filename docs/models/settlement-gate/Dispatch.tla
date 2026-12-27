------------------------------ MODULE Dispatch ------------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES stop, reserved, flight, ready, sends, closedCommit, closedGrant, stranded, late
vars == <<stop, reserved, flight, ready, sends, closedCommit, closedGrant, stranded, late>>
Replicas == 1..2
Init ==
 /\ stop = 0 /\ reserved = FALSE /\ flight = {} /\ ready = {} /\ sends = 0
 /\ closedCommit = FALSE /\ closedGrant = FALSE /\ stranded = FALSE /\ late = FALSE
StopOrLift ==
 /\ stop < 2 /\ stop' = stop + 1
 /\ UNCHANGED <<reserved, flight, ready, sends, closedCommit, closedGrant, stranded, late>>
Grant(i) ==
 /\ i \notin flight \cup ready
 /\ stop # 1 \/ (Rule = "IgnoreStop" /\ ~reserved) \/ (Rule = "RegrantUnderStop" /\ reserved)
 /\ closedCommit' = (closedCommit \/ (stop = 1 /\ ~reserved))
 /\ closedGrant' = (closedGrant \/ (stop = 1 /\ reserved))
 /\ reserved' = TRUE /\ flight' = flight \cup {i}
 /\ UNCHANGED <<stop, ready, sends, stranded, late>>
Deliver(i) ==
 /\ i \in flight /\ flight' = flight \ {i} /\ ready' = ready \cup {i}
 /\ UNCHANGED <<stop, reserved, sends, closedCommit, closedGrant, stranded, late>>
Drop(i) ==
 /\ i \in flight \cup ready /\ flight' = flight \ {i} /\ ready' = ready \ {i}
 /\ stranded' = (stranded \/ (flight \cup ready = {i} /\ sends = 0))
 /\ UNCHANGED <<stop, reserved, sends, closedCommit, closedGrant, late>>
Send(i) ==
 /\ i \in ready /\ ready' = ready \ {i} /\ sends < 2
 /\ IF sends = 0 \/ Rule = "Unchecked"
       THEN sends' = sends + 1 /\ late' = (late \/ stop = 1)
       ELSE UNCHANGED <<sends, late>>
 /\ UNCHANGED <<stop, reserved, flight, closedCommit, closedGrant, stranded>>
Next == StopOrLift \/ (\E i \in Replicas : Grant(i) \/ Deliver(i) \/ Drop(i) \/ Send(i))
Spec == Init /\ [][Next]_vars
NoCommitUnderStop == ~closedCommit
NoGrantUnderStop == ~closedGrant
OneSend == sends <= 1
NoOrdinarySend == ~(stop = 0 /\ sends = 1)
NoSendAfterLoss == ~(stranded /\ sends = 1)
NoLateSend == ~late
=============================================================================
