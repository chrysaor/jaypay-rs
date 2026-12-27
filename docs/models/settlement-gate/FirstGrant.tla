---------------------------- MODULE FirstGrant ----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES seen, revision, stopped, grants, charges, reservedAt, checking, legacy, unsafe, held, postings, reversals, lost
vars == <<seen, revision, stopped, grants, charges, reservedAt, checking, legacy, unsafe, held, postings, reversals, lost>>
Calls == 1..2
Init ==
 /\ seen = [i \in Calls |-> 0] /\ revision = 1 /\ stopped = FALSE /\ grants = {}
 /\ charges = 0 /\ reservedAt = 0 /\ checking = FALSE /\ legacy = FALSE /\ unsafe = FALSE
 /\ held = FALSE /\ postings = 0 /\ reversals = 0 /\ lost = FALSE
Closed == stopped \/ checking
Read(i) ==
 /\ i \notin grants /\ seen[i] # revision
 /\ seen' = [seen EXCEPT ![i] = revision]
 /\ UNCHANGED <<revision, stopped, grants, charges, reservedAt, checking, legacy, unsafe, held, postings, reversals, lost>>
StopOrLift ==
 /\ revision < 3 /\ (stopped \/ revision = 1)
 /\ revision' = revision + 1 /\ stopped' = ~stopped
 /\ UNCHANGED <<seen, grants, charges, reservedAt, checking, legacy, unsafe, held, postings, reversals, lost>>
BeginVerification ==
 /\ ~checking /\ checking' = TRUE
 /\ UNCHANGED <<seen, revision, stopped, grants, charges, reservedAt, legacy, unsafe, held, postings, reversals, lost>>
LegacyConfirmation ==
 /\ ~legacy /\ (charges = 0 \/ Rule = "LegacyAfter") /\ legacy' = TRUE
 /\ UNCHANGED <<seen, revision, stopped, grants, charges, reservedAt, checking, unsafe, held, postings, reversals, lost>>
Commit(i) ==
 /\ seen[i] # 0 /\ i \notin grants /\ postings = 0
 /\ seen[i] = revision \/ Rule = "StaleSeen"
 /\ ~legacy \/ Rule = "Stale"
 /\ ~Closed \/ Rule = "SkipGate"
 /\ unsafe' = (unsafe \/ legacy \/ Closed \/ seen[i] # revision)
 /\ charges' = IF charges = 0 \/ Rule = "Race" THEN charges + 1 ELSE charges
 /\ reservedAt' = IF charges = 0 THEN revision ELSE reservedAt
 /\ grants' = grants \cup {i} /\ held' = TRUE
 /\ UNCHANGED <<seen, revision, stopped, checking, legacy, postings, reversals, lost>>
Lose(i) ==
 /\ i \in grants /\ postings = 0 /\ grants' = grants \ {i}
 /\ lost' = (lost \/ grants = {i})
 /\ held' = IF Rule = "Release" THEN FALSE ELSE held
 /\ UNCHANGED <<seen, revision, stopped, charges, reservedAt, checking, legacy, unsafe, postings, reversals>>
Movement ==
 /\ grants # {} /\ postings < 2 /\ (Rule # "Witness" \/ checking)
 /\ postings' = IF Rule = "Double" THEN postings + 1 ELSE 1
 /\ held' = FALSE
 /\ UNCHANGED <<seen, revision, stopped, grants, charges, reservedAt, checking, legacy, unsafe, reversals, lost>>
Return ==
 /\ postings > 0 /\ reversals < 2
 /\ reversals' = IF Rule = "Twice" THEN reversals + 1 ELSE 1
 /\ UNCHANGED <<seen, revision, stopped, grants, charges, reservedAt, checking, legacy, unsafe, held, postings, lost>>
Next ==
 \/ StopOrLift \/ BeginVerification \/ LegacyConfirmation \/ Movement \/ Return
 \/ \E i \in Calls : Read(i) \/ Commit(i) \/ Lose(i)
Spec == Init /\ [][Next]_vars
Unique == charges <= 1
Rechecked == ~unsafe
Exclusive == ~(legacy /\ charges > 0)
Exposure == held = (charges > 0 /\ postings = 0)
OnePosting == postings <= 1
OneReversal == reversals <= 1
NoPaymentAfterLift == ~(reservedAt = 3 /\ postings = 1)
NoPaymentAfterLostAnswer == ~(lost /\ postings = 1)
NoEvidenceUnderHold == ~(checking /\ lost /\ postings = 1 /\ reversals = 1)
=============================================================================
