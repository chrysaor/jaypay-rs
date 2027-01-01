------------------------------ MODULE CheckStop ------------------------------
EXTENDS Naturals
CONSTANTS Rule, Switches, StaffActs
VARIABLES revision, staff, stop, opened, answered, doubt, switches, staffActs, run, staffStopLost, paidInDoubt, paid
vars == <<revision, staff, stop, opened, answered, doubt, switches, staffActs, run, staffStopLost, paidInDoubt, paid>>
Instances == {1, 2}
Nothing == [at |-> "idle", revision |-> 0, stop |-> 0, doubt |-> FALSE]
StopKey(read) == IF Rule = "FindingKey" THEN <<"stop", 0>> ELSE <<"stop", read>>
LiftKey(read, block) == <<"lift", read, block>>
Init ==
 /\ revision = 1 /\ staff = FALSE /\ stop = 0 /\ opened = 0 /\ answered = {}
 /\ doubt = TRUE /\ switches = 0 /\ staffActs = 0
 /\ run = [i \in Instances |-> Nothing]
 /\ staffStopLost = FALSE /\ paidInDoubt = FALSE /\ paid = FALSE
Read(i) ==
 /\ run[i].at = "idle"
 /\ run' = [run EXCEPT ![i] = [at |-> "read", revision |-> revision, stop |-> stop, doubt |-> doubt]]
 /\ UNCHANGED <<revision, staff, stop, opened, answered, doubt, switches, staffActs, staffStopLost, paidInDoubt, paid>>
Stop(i) ==
 /\ run[i].at = "read" /\ run[i].doubt /\ run[i].stop = 0
 /\ LET key == StopKey(run[i].revision) IN
    IF key \in answered
    THEN UNCHANGED <<revision, stop, opened, answered>>
    ELSE /\ answered' = answered \cup {key}
         /\ revision' = revision + 1
         /\ stop' = IF stop = 0 THEN opened + 1 ELSE stop
         /\ opened' = IF stop = 0 THEN opened + 1 ELSE opened
 /\ run' \in {run, [run EXCEPT ![i].at = "answered"]}
 /\ UNCHANGED <<staff, doubt, switches, staffActs, staffStopLost, paidInDoubt, paid>>
Lift(i) ==
 /\ run[i].at = "read" /\ ~run[i].doubt /\ run[i].stop # 0
 /\ LET key == LiftKey(run[i].revision, run[i].stop)
        lifts == stop = run[i].stop /\ revision = run[i].revision IN
    IF key \in answered
    THEN UNCHANGED <<revision, staff, stop, answered, staffStopLost>>
    ELSE /\ answered' = answered \cup {key}
         /\ revision' = IF lifts THEN revision + 1 ELSE revision
         /\ stop' = IF lifts THEN 0 ELSE stop
         /\ staff' = (staff /\ ~(lifts /\ Rule = "AnyCause"))
         /\ staffStopLost' = (staffStopLost \/ (staff /\ lifts /\ Rule = "AnyCause"))
 /\ run' \in {run, [run EXCEPT ![i].at = "answered"]}
 /\ UNCHANGED <<opened, doubt, switches, staffActs, paidInDoubt, paid>>
Pay(i) ==
 /\ run[i].at \in {"read", "answered"}
 /\ stop = 0 /\ ~staff
 /\ (Rule = "StopOnly" \/ ~run[i].doubt)
 /\ paid' = TRUE /\ paidInDoubt' = (paidInDoubt \/ run[i].doubt)
 /\ run' = [run EXCEPT ![i] = Nothing]
 /\ UNCHANGED <<revision, staff, stop, opened, answered, doubt, switches, staffActs, staffStopLost>>
End(i) ==
 /\ run[i].at # "idle" /\ run' = [run EXCEPT ![i] = Nothing]
 /\ UNCHANGED <<revision, staff, stop, opened, answered, doubt, switches, staffActs, staffStopLost, paidInDoubt, paid>>
AcceptOrWithdraw ==
 /\ switches < Switches /\ switches' = switches + 1 /\ doubt' = ~doubt
 /\ UNCHANGED <<revision, staff, stop, opened, answered, staffActs, run, staffStopLost, paidInDoubt, paid>>
StaffStopOrLift ==
 /\ staffActs < StaffActs /\ staffActs' = staffActs + 1
 /\ staff' = ~staff /\ revision' = revision + 1
 /\ UNCHANGED <<stop, opened, answered, doubt, switches, run, staffStopLost, paidInDoubt, paid>>
Next ==
 \/ AcceptOrWithdraw \/ StaffStopOrLift
 \/ \E i \in Instances : Read(i) \/ Stop(i) \/ Lift(i) \/ Pay(i) \/ End(i)
Spec == Init /\ [][Next]_vars
TheNextRunMends ==
 /\ (doubt /\ stop = 0) => StopKey(revision) \notin answered
 /\ (~doubt /\ stop # 0) => LiftKey(revision, stop) \notin answered
TheStopOfStaffStays == ~staffStopLost
NoPaymentOfARunThatReadTheFinding == ~paidInDoubt
NoSecondStop == opened < 2
NoPaymentAfterALift == ~(paid /\ opened > 0)
=============================================================================
