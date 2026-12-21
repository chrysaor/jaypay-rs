------------------------------ MODULE Dispatch ------------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES stop, owner, commits, closedCommit, answer, ready, replayed, peerInquired, sends
vars == <<stop, owner, commits, closedCommit, answer, ready, replayed, peerInquired, sends>>
Replicas == 1..2
Init ==
 /\ stop = 0 /\ owner = 0 /\ commits = 0 /\ closedCommit = FALSE
 /\ answer = "none" /\ ready = {} /\ replayed = FALSE /\ peerInquired = FALSE /\ sends = 0
StopOrLift ==
 /\ stop < 2 /\ stop' = stop + 1
 /\ UNCHANGED <<owner, commits, closedCommit, answer, ready, replayed, peerInquired, sends>>
Commit(i) ==
 /\ owner = 0 /\ (stop # 1 \/ Rule = "IgnoreStop")
 /\ owner' = i /\ commits' = commits + 1 /\ closedCommit' = (stop = 1)
 /\ answer' = "pending"
 /\ UNCHANGED <<stop, ready, replayed, peerInquired, sends>>
GrantUnchanged == UNCHANGED <<stop, owner, commits, closedCommit>>
Deliver ==
 /\ answer = "pending"
 /\ answer' = IF stop = 1 THEN "late" ELSE "delivered"
 /\ ready' = ready \cup {owner}
 /\ GrantUnchanged /\ UNCHANGED <<replayed, peerInquired, sends>>
Lose ==
 /\ answer = "pending" /\ answer' = "lost"
 /\ GrantUnchanged /\ UNCHANGED <<ready, replayed, peerInquired, sends>>
Retry(i) ==
 /\ owner # 0 /\ i \notin ready /\ (i # owner \/ answer # "pending")
 /\ IF Rule = "ReplayAfterLoss" /\ answer = "lost"
       THEN /\ ready' = ready \cup {i} /\ replayed' = TRUE /\ UNCHANGED peerInquired
       ELSE /\ peerInquired' = (peerInquired \/ (answer = "lost" /\ i # owner)) /\ UNCHANGED <<ready, replayed>>
 /\ GrantUnchanged /\ UNCHANGED <<answer, sends>>
Crash(i) ==
 /\ i \in ready /\ ready' = ready \ {i}
 /\ GrantUnchanged /\ UNCHANGED <<answer, replayed, peerInquired, sends>>
Send(i) ==
 /\ i \in ready /\ ready' = ready \ {i} /\ sends < 2 /\ sends' = sends + 1
 /\ GrantUnchanged /\ UNCHANGED <<answer, replayed, peerInquired>>
Next == StopOrLift \/ Deliver \/ Lose
        \/ (\E i \in Replicas : Commit(i) \/ Retry(i) \/ Crash(i) \/ Send(i))
Spec == Init /\ [][Next]_vars
OneCommit == commits <= 1
NoCommitUnderStop == ~closedCommit
NoReplayedGrant == ~replayed
OnlyFirstAnswer == ready \subseteq {owner} /\ (ready # {} => answer \in {"delivered", "late"})
OneSend == sends <= 1
NoOrdinarySend == ~(stop = 0 /\ sends = 1)
NoInquiryAfterLoss == ~peerInquired
NoLateSend == ~(answer = "late" /\ stop = 1 /\ sends = 1)
=============================================================================
