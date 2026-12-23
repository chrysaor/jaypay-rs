---------------------------- MODULE FirstGrant ----------------------------
EXTENDS Naturals, FiniteSets
CONSTANT Rule
VARIABLES ready, grants, checking, legacy, unsafe, held, postings, reversals, lost
vars == <<ready, grants, checking, legacy, unsafe, held, postings, reversals, lost>>
Callers == {"original", "recovery"}
Init ==
 /\ ready = {} /\ grants = {} /\ checking = FALSE /\ legacy = FALSE /\ unsafe = FALSE
 /\ held = FALSE /\ postings = 0 /\ reversals = 0 /\ lost = FALSE
Read(i) ==
 /\ grants = {} /\ ~checking /\ ~legacy
 /\ ready' = ready \cup {i}
 /\ UNCHANGED <<grants, checking, legacy, unsafe, held, postings, reversals, lost>>
Interrupt(i) ==
 /\ i \in ready /\ ready' = ready \ {i}
 /\ UNCHANGED <<grants, checking, legacy, unsafe, held, postings, reversals, lost>>
BeginVerification ==
 /\ ~checking /\ checking' = TRUE
 /\ UNCHANGED <<ready, grants, legacy, unsafe, held, postings, reversals, lost>>
LegacyConfirmation ==
 /\ ~legacy /\ (grants = {} \/ Rule = "LegacyAfter") /\ legacy' = TRUE
 /\ UNCHANGED <<ready, grants, checking, unsafe, held, postings, reversals, lost>>
Commit(i) ==
 /\ i \in ready /\ i \notin grants
 /\ grants = {} \/ Rule = "Race"
 /\ ~legacy \/ Rule = "Stale"
 /\ ~checking \/ Rule = "SkipGate"
 /\ unsafe' = (unsafe \/ legacy \/ checking)
 /\ grants' = grants \cup {i} /\ held' = TRUE
 /\ ready' = ready \ {i}
 /\ UNCHANGED <<checking, legacy, postings, reversals, lost>>
Lose ==
 /\ grants # {} /\ ~lost /\ postings = 0 /\ lost' = TRUE
 /\ held' = IF Rule = "Release" THEN FALSE ELSE held
 /\ UNCHANGED <<ready, grants, checking, legacy, unsafe, postings, reversals>>
Movement ==
 /\ grants # {} /\ postings < 2 /\ (Rule # "Witness" \/ checking)
 /\ postings' = IF Rule = "Double" THEN postings + 1 ELSE 1
 /\ held' = FALSE
 /\ UNCHANGED <<ready, grants, checking, legacy, unsafe, reversals, lost>>
Return ==
 /\ postings > 0 /\ reversals < 2
 /\ reversals' = IF Rule = "Twice" THEN reversals + 1 ELSE 1
 /\ UNCHANGED <<ready, grants, checking, legacy, unsafe, held, postings, lost>>
Next ==
 \/ BeginVerification \/ LegacyConfirmation \/ Lose \/ Movement \/ Return
 \/ \E i \in Callers : Read(i) \/ Interrupt(i) \/ Commit(i)
Spec == Init /\ [][Next]_vars
Unique == Cardinality(grants) <= 1
Rechecked == ~unsafe
Exclusive == ~(legacy /\ grants # {})
Exposure == held = (grants # {} /\ postings = 0)
OnePosting == postings <= 1
OneReversal == reversals <= 1
NoRecovery == ~(grants = {"recovery"} /\ "original" \in ready /\ held)
NoEvidenceUnderHold == ~(checking /\ lost /\ postings = 1 /\ reversals = 1)
=============================================================================
