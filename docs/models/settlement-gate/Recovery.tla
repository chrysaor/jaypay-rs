--------------------------- MODULE Recovery ---------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES phase, held, currency, merchant, source, aborted, late, workers, replayed, stop
vars == <<phase, held, currency, merchant, source, aborted, late, workers, replayed, stop>>

Init ==
 /\ phase = "running" /\ held = TRUE /\ currency = 1 /\ merchant = 1
 /\ source = 0 /\ aborted = FALSE /\ late = FALSE /\ workers = 0 /\ replayed = FALSE /\ stop = FALSE
Abandon ==
 /\ phase = "running" /\ phase' = "abandoned"
 /\ held' = (Rule # "Drop")
 /\ UNCHANGED <<currency, merchant, source, aborted, late, workers, replayed, stop>>
Stop ==
 /\ phase = "running" /\ ~stop /\ stop' = TRUE
 /\ UNCHANGED <<phase, held, currency, merchant, source, aborted, late, workers, replayed>>
Replace ==
 /\ phase = "abandoned" \/ (Rule = "Duplicate" /\ phase = "checking" /\ workers = 1)
 /\ ~stop \/ Rule # "NoSuccessorUnderStop"
 /\ phase' = "checking" /\ workers' = workers + 1
 /\ UNCHANGED <<held, currency, merchant, source, aborted, late, replayed, stop>>
LatePass ==
 /\ phase = "checking" /\ ~late /\ late' = TRUE
 /\ source' = IF Rule = "Late" THEN 1 ELSE source
 /\ UNCHANGED <<phase, held, currency, merchant, aborted, workers, replayed, stop>>
Pass ==
 /\ phase = "checking" /\ phase' = "verified" /\ source' = 2
 /\ UNCHANGED <<held, currency, merchant, aborted, late, workers, replayed, stop>>
Abort ==
 /\ phase = "verified" /\ ~aborted /\ aborted' = TRUE
 /\ currency' = IF Rule = "Split" THEN 2 ELSE currency
 /\ UNCHANGED <<phase, held, merchant, source, late, workers, replayed, stop>>
Publish ==
 /\ phase = "verified" /\ phase' = "applied" /\ held' = FALSE
 /\ currency' = currency + 1 /\ merchant' = merchant + 1
 /\ UNCHANGED <<source, aborted, late, workers, replayed, stop>>
Replay ==
 /\ phase = "applied" /\ ~replayed /\ replayed' = TRUE
 /\ currency' = IF Rule = "Repeat" THEN currency + 1 ELSE currency
 /\ merchant' = IF Rule = "Repeat" THEN merchant + 1 ELSE merchant
 /\ UNCHANGED <<phase, held, source, aborted, late, workers, stop>>
Next == Stop \/ Abandon \/ Replace \/ LatePass \/ Pass \/ Abort \/ Publish \/ Replay
Spec == Init /\ [][Next]_vars
ContinuousHold == held = (phase # "applied")
CurrentProof == source # 1
Atomic == currency = merchant /\ (held => currency = 1)
Once == currency <= 2 /\ merchant <= 2
SingleReplacement == workers <= 1
Endable == held => ENABLED (Abandon \/ Replace \/ Pass \/ Publish)
NoEndUnderStop == ~(stop /\ phase = "applied")
NoRecovery == ~(late /\ aborted /\ replayed /\ source = 2 /\ ~held /\ currency = 2 /\ merchant = 2)
=============================================================================
