----------------------- MODULE Cancellation -----------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES bank, observed, releases, spent, reserved
vars == <<bank, observed, releases, spent, reserved>>
Init == bank = "pending" /\ observed = FALSE /\ releases = 0 /\ spent = 1 /\ reserved \in {1, 2}
Final == bank \in {"cancelled", "refused"}
Carried == IF Rule = "AttemptRevision" THEN 1 ELSE reserved
Report ==
 /\ ~observed /\ observed' = TRUE
 /\ UNCHANGED <<bank, releases, spent, reserved>>
Close ==
 /\ bank = "pending" /\ bank' \in {"cancelled", "refused"}
 /\ UNCHANGED <<observed, releases, spent, reserved>>
LateSend ==
 /\ bank = "pending" \/ (Rule = "Reopen" /\ Final)
 /\ bank' = "moved"
 /\ UNCHANGED <<observed, releases, spent, reserved>>
Release ==
 /\ observed /\ (Final \/ Rule = "ReportOnly") /\ Carried = reserved
 /\ releases = 0 \/ (Rule = "Replay" /\ releases = 1)
 /\ releases' = releases + 1
 /\ spent' = IF Rule = "Refund" THEN 0 ELSE spent
 /\ UNCHANGED <<bank, observed, reserved>>
Next == Report \/ Close \/ LateSend \/ Release \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
Fenced == releases = 0 \/ Final
Once == releases <= 1
Charged == spent = 1
Deliverable == (observed /\ Final /\ releases = 0) => ENABLED Release
NoRelease == ~(bank = "cancelled" /\ releases = 1)
NoReleaseAfterRefusal == ~(bank = "refused" /\ reserved = 2 /\ releases = 1)
===================================================================
