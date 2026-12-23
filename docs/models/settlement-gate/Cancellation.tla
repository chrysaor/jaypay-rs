----------------------- MODULE Cancellation -----------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES bank, observed, releases, spent
vars == <<bank, observed, releases, spent>>
Init == bank = "pending" /\ observed = FALSE /\ releases = 0 /\ spent = 1
Report ==
 /\ ~observed /\ observed' = TRUE
 /\ UNCHANGED <<bank, releases, spent>>
Cancel ==
 /\ bank = "pending" /\ bank' = "cancelled"
 /\ UNCHANGED <<observed, releases, spent>>
LateSend ==
 /\ bank = "pending" \/ (Rule = "Reopen" /\ bank = "cancelled")
 /\ bank' = "moved"
 /\ UNCHANGED <<observed, releases, spent>>
Release ==
 /\ observed /\ (bank = "cancelled" \/ Rule = "ReportOnly")
 /\ releases = 0 \/ (Rule = "Replay" /\ releases = 1)
 /\ releases' = releases + 1
 /\ spent' = IF Rule = "Refund" THEN 0 ELSE spent
 /\ UNCHANGED <<bank, observed>>
Next == Report \/ Cancel \/ LateSend \/ Release \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
Fenced == releases = 0 \/ bank = "cancelled"
Once == releases <= 1
Charged == spent = 1
NoRelease == releases = 0
===================================================================
