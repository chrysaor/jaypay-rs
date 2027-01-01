------------------------------- MODULE Round -------------------------------
EXTENDS Naturals
CONSTANTS Rule, End, Readings, Payouts, StaffStops, Faults, Approved
VARIABLES now, ledger, control, limits, reader, proof, mark, ghost
vars == <<now, ledger, control, limits, reader, proof, mark, ghost>>

Readers == {1, 2}
Largest == 2
Age == 1
Idle == [phase |-> "idle", broken |-> FALSE, rev |-> 0, round |-> 0, used |-> 0,
         at |-> 0, true |-> 0, strict |-> FALSE, since |-> 0, opened |-> 0]
Unmarked == [set |-> FALSE, broken |-> FALSE, rev |-> 0, round |-> 0, used |-> 0, true |-> 0, since |-> 0]

Init ==
 /\ now = 1
 /\ ledger = [broken |-> FALSE, faults |-> 0]
 /\ control = [rev |-> 0, staff |-> FALSE, stops |-> 0, found |-> FALSE, lifting |-> FALSE, lifts |-> 0, hold |-> 0]
 /\ limits = [limit |-> Approved, round |-> 1, used |-> 0, asked |-> <<>>, changes |-> 0]
 /\ reader = [i \in Readers |-> Idle]
 /\ proof = [at |-> 0, true |-> 0, started |-> 0]
 /\ mark = Unmarked
 /\ ghost = [since |-> 0, harm |-> 0, paid |-> 0, entries |-> 0, over |-> FALSE, blind |-> FALSE,
             mishap |-> FALSE, after |-> FALSE, stale |-> FALSE, carried |-> FALSE]

Larger(a, b) == IF a > b THEN a ELSE b
Less(a, b) == IF a > b THEN a - b ELSE 0
Seen == [broken |-> ledger.broken, rev |-> control.rev,
         round |-> IF limits.limit > 0 THEN limits.round ELSE 0,
         used |-> limits.used, true |-> now, since |-> 0]

Tick ==
 /\ now < End /\ now' = now + 1
 /\ UNCHANGED <<ledger, control, limits, reader, proof, mark, ghost>>
Break ==
 /\ ~ledger.broken /\ ledger.faults < Faults
 /\ ledger' = [broken |-> TRUE, faults |-> ledger.faults + 1]
 /\ ghost' = [ghost EXCEPT !.harm = 0]
 /\ UNCHANGED <<now, control, limits, reader, proof, mark>>
Correct ==
 /\ ledger.broken /\ ledger' = [ledger EXCEPT !.broken = FALSE]
 /\ control' = [control EXCEPT !.rev = @ + 1]
 /\ UNCHANGED <<now, limits, reader, proof, mark, ghost>>
StaffStop ==
 /\ ~control.staff /\ control.stops < StaffStops
 /\ control' = [control EXCEPT !.staff = TRUE, !.rev = @ + 1, !.stops = @ + 1]
 /\ UNCHANGED <<now, ledger, limits, reader, proof, mark, ghost>>
StaffLift ==
 /\ control.staff /\ control' = [control EXCEPT !.staff = FALSE, !.rev = @ + 1]
 /\ UNCHANGED <<now, ledger, limits, reader, proof, mark, ghost>>
AskLift ==
 /\ control.found /\ ~control.lifting /\ control.lifts < 1
 /\ control' = [control EXCEPT !.lifting = TRUE, !.lifts = @ + 1]
 /\ UNCHANGED <<now, ledger, limits, reader, proof, mark, ghost>>
Request ==
 /\ control.staff /\ limits.changes < 1
 /\ limits.asked # <<control.rev, limits.round>>
 /\ limits' = [limits EXCEPT !.asked = <<control.rev, limits.round>>]
 /\ UNCHANGED <<now, ledger, control, reader, proof, mark, ghost>>
Approve ==
 /\ control.staff /\ control.hold = 0 /\ limits.asked = <<control.rev, limits.round>>
 /\ \E n \in 1..Largest :
      /\ n # limits.limit
      /\ limits' = [limits EXCEPT !.limit = n, !.asked = <<>>, !.changes = @ + 1]
 /\ UNCHANGED <<now, ledger, control, reader, proof, mark, ghost>>
Mark ==
 /\ Rule = "Lagging" /\ ~mark.set
 /\ mark' = [set |-> TRUE, broken |-> Seen.broken, rev |-> Seen.rev, round |-> Seen.round,
             used |-> Seen.used, true |-> Seen.true, since |-> 0]
 /\ UNCHANGED <<now, ledger, control, limits, reader, proof, ghost>>

Start(i) ==
 /\ reader[i].phase # "reading" /\ proof.started < Readings
 /\ \E view \in {Seen} \cup (IF mark.set THEN {[f \in DOMAIN Seen |-> mark[f]]} ELSE {}) :
      reader' = [reader EXCEPT ![i] = [phase |-> "reading", broken |-> view.broken, rev |-> view.rev,
                 round |-> view.round, used |-> view.used, at |-> now, true |-> view.true,
                 strict |-> control.lifting, since |-> view.since, opened |-> 0]]
 /\ proof' = [proof EXCEPT !.started = @ + 1]
 /\ control' = [control EXCEPT !.hold =
      IF Rule = "Hold" /\ @ = 0 /\ limits.limit > 0 /\ ~control.staff THEN i ELSE @]
 /\ UNCHANGED <<now, ledger, limits, mark, ghost>>
Fail(i) ==
 /\ reader[i].phase = "reading"
 /\ reader' = [reader EXCEPT ![i] = Idle]
 /\ control' = [control EXCEPT !.hold = IF @ = i THEN 3 ELSE @]
 /\ ghost' = [ghost EXCEPT !.mishap = TRUE]
 /\ UNCHANGED <<now, ledger, limits, proof, mark>>

Opens(i) ==
 LET s == reader[i] IN
 /\ ~s.broken /\ limits.limit > 0
 /\ IF Rule = "Hold" THEN control.hold = i /\ s.rev = control.rev
    ELSE /\ s.rev = control.rev \/ Rule = "Stale"
         /\ s.round = limits.round \/ Rule = "NoRound"
         /\ ~control.staff \/ Rule = "UnderStop"
Carried(i) ==
 IF Rule \in {"Zero", "Hold"} \/ (Rule = "Mixed" /\ i = 2) THEN 0
 ELSE Less(limits.used, reader[i].used)
Opened(i) ==
 /\ limits' = [limits EXCEPT !.round = @ + 1, !.used = Carried(i)]
 /\ ghost' = [ghost EXCEPT !.since = reader[i].since,
                           !.stale = @ \/ reader[i].rev # control.rev,
                           !.carried = @ \/ Carried(i) > 0]
Finish(i) ==
 LET s == reader[i]
     lifted == ~s.broken /\ s.strict /\ control.found /\ s.rev = control.rev
 IN
 /\ s.phase = "reading"
 /\ proof' = [proof EXCEPT !.at = Larger(@, s.at), !.true = Larger(@, s.true)]
 /\ control' = [control EXCEPT
      !.found = IF s.broken THEN TRUE ELSE IF lifted THEN FALSE ELSE @,
      !.rev = IF s.broken \/ lifted THEN @ + 1 ELSE @,
      !.lifting = IF s.strict THEN FALSE ELSE @,
      !.hold = IF @ # i THEN @ ELSE IF Opens(i) THEN 0 ELSE 3]
 /\ IF Opens(i)
    THEN /\ Opened(i)
         /\ reader' = [reader EXCEPT ![i].phase = "kept", ![i].opened = 1]
    ELSE /\ reader' = [reader EXCEPT ![i].phase = "kept"]
         /\ UNCHANGED <<limits, ghost>>
 /\ UNCHANGED <<now, ledger, mark>>
Replay(i) ==
 /\ reader[i].phase = "kept" /\ Opens(i) /\ Opened(i)
 /\ reader' = [reader EXCEPT ![i].opened = @ + 1]
 /\ UNCHANGED <<now, ledger, control, proof, mark>>

Within(at) == at > 0 /\ now <= at + Age
Evident ==
 CASE Rule = "NoAge" -> proof.at > 0
   [] Rule = "Unfinished" -> Within(proof.at) \/ \E i \in Readers : reader[i].phase = "reading" /\ Within(reader[i].at)
   [] OTHER -> Within(proof.at)
Open == ~control.staff /\ ~control.found /\ control.hold = 0 /\ Evident
Pay ==
 /\ Open /\ limits.limit > 0 /\ limits.used < limits.limit /\ ghost.paid < Payouts
 /\ limits' = [limits EXCEPT !.used = @ + 1]
 /\ reader' = [i \in Readers |-> IF reader[i].phase = "idle" THEN reader[i]
                                 ELSE [reader[i] EXCEPT !.since = @ + 1]]
 /\ mark' = IF mark.set THEN [mark EXCEPT !.since = @ + 1] ELSE mark
 /\ ghost' = [ghost EXCEPT !.since = @ + 1, !.paid = @ + 1,
                           !.harm = IF ledger.broken THEN @ + 1 ELSE @,
                           !.over = @ \/ ghost.since + 1 > limits.limit,
                           !.blind = @ \/ ~Within(proof.true),
                           !.after = @ \/ ghost.mishap]
 /\ UNCHANGED <<now, ledger, control, proof>>
Record ==
 /\ Open /\ ghost.entries < 1
 /\ ghost' = [ghost EXCEPT !.entries = @ + 1, !.blind = @ \/ ~Within(proof.true)]
 /\ UNCHANGED <<now, ledger, control, limits, reader, proof, mark>>

Next ==
 \/ Tick \/ Break \/ Correct \/ StaffStop \/ StaffLift \/ AskLift \/ Request \/ Approve \/ Mark
 \/ Pay \/ Record
 \/ \E i \in Readers : Start(i) \/ Fail(i) \/ Finish(i) \/ Replay(i)
Spec == Init /\ [][Next]_vars

Evidence == ~ghost.blind
Limit == ~ghost.over /\ (limits.limit > 0 => limits.used = ghost.since)
Harm == ghost.harm <= Largest
Once == \A i \in Readers : reader[i].opened <= 1
Current == ~ghost.stale
Approvable == (control.staff /\ limits.asked # <<>> /\ limits.asked[1] = control.rev) => limits.asked[2] = limits.round
Endable == control.hold = 0 \/ (control.hold \in Readers /\ reader[control.hold].phase = "reading")
NoPayoutAfterAMishap == ~ghost.after
NothingCarried == ~ghost.carried
Harmless == ghost.harm < Largest
=============================================================================
