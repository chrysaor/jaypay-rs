----------------------------- MODULE Quote -----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES ledger, applied, snapshots, quote, paid, wrong, seen
vars == <<ledger, applied, snapshots, quote, paid, wrong, seen>>
Init ==
 /\ ledger = 1 /\ applied = 1 /\ snapshots = <<0>> /\ quote = 0
 /\ paid = FALSE /\ wrong = FALSE /\ seen = {}
Change ==
 /\ ~paid /\ ledger <= 3
 /\ ledger' = ledger + 1
 /\ snapshots' = [i \in 1..ledger' |-> IF i <= ledger THEN snapshots[i] ELSE <<1, 3, 2>>[ledger]]
 /\ UNCHANGED <<applied, quote, paid, wrong, seen>>
Apply(i) ==
 /\ i \in 2..ledger /\ i \notin seen
 /\ seen' = seen \cup {i}
 /\ applied' = IF Rule = "ArrivalOrder" \/ i > applied THEN i ELSE applied
 /\ UNCHANGED <<ledger, snapshots, quote, paid, wrong>>
Read ==
 /\ ~paid /\ quote # applied /\ quote' = applied
 /\ UNCHANGED <<ledger, applied, snapshots, paid, wrong, seen>>
Record ==
 /\ ~paid /\ quote > 0
 /\ quote = ledger \/ (Rule = "SkipZero" /\ snapshots[quote] = 0)
     \/ (Rule = "CheckAmount" /\ snapshots[quote] > 0 /\ snapshots[quote] <= snapshots[ledger])
     \/ (Rule = "Projection" /\ quote = applied)
 /\ paid' = TRUE /\ wrong' = (quote # ledger)
 /\ UNCHANGED <<ledger, applied, snapshots, quote, seen>>
Next == Change \/ Read \/ Record \/ (\E i \in 2..ledger : Apply(i))
Spec == Init /\ [][Next]_vars
Current == ~wrong
Monotone == \A i \in seen : i <= applied
NoCatchup == ~(paid /\ quote = 4 /\ applied = 4 /\ seen = {2,3,4})
NoZero == ~(paid /\ quote = 1)
=============================================================================
