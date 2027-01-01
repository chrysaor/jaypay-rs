---------------------------- MODULE PayoutLeaving ----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES revision, waits, today, addressed, day, booked, notSent, flight, passed,
          strayed, revived, early, offDay
vars == <<revision, waits, today, addressed, day, booked, notSent, flight, passed,
          strayed, revived, early, offDay>>

Batches == 1..2
Instances == 1..2
LastRevision == 3
LastDay == 2
Account(r) == IF r = 2 THEN 2 ELSE 1

Init ==
 /\ revision = 1 /\ waits = TRUE /\ today = 1
 /\ addressed = [b \in Batches |-> 0] /\ day = [b \in Batches |-> 0]
 /\ booked = [b \in Batches |-> 0] /\ notSent = {} /\ flight = {} /\ passed = {}
 /\ strayed = FALSE /\ revived = FALSE /\ early = FALSE /\ offDay = FALSE

Attempted(b) == addressed[b] # 0
AtTheBank(b) == booked[b] > 0
Seen(b) == b \in notSent \/ (AtTheBank(b) /\ Rule # "NoBankRecord")
Current(b) ==
 IF Rule = "AnyRevision" THEN TRUE
 ELSE IF Rule = "ByAccount" THEN Account(addressed[b]) = Account(revision)
 ELSE addressed[b] = revision
DayOver(b) == today > day[b] /\ Rule # "AnyDay"
Waiting == waits /\ Rule # "NoWait"
Leaves(b) ==
 IF Seen(b) THEN "asked"
 ELSE IF ~Current(b) THEN "never"
 ELSE IF Rule = "WaitFirst" /\ Waiting THEN "later"
 ELSE IF DayOver(b) THEN "never"
 ELSE IF Waiting THEN "later"
 ELSE "now"
Closable(b) ==
 IF Rule = "ClosedUnseen" THEN b \notin notSent /\ (~Current(b) \/ DayOver(b))
 ELSE Leaves(b) = "never"

Designation == <<revision, waits>>
Attempts == <<addressed, day>>
Bank == <<booked, notSent>>
Requests == <<flight, passed>>

Change ==
 /\ revision < LastRevision /\ revision' = revision + 1 /\ waits' = TRUE
 /\ UNCHANGED <<today, Attempts, Bank, Requests>>
WaitEnds ==
 /\ waits /\ waits' = FALSE
 /\ UNCHANGED <<revision, today, Attempts, Bank, Requests>>
DayPasses ==
 /\ today < LastDay /\ today' = today + 1
 /\ UNCHANGED <<Designation, Attempts, Bank, Requests>>
Prepare(b) ==
 /\ ~Attempted(b) /\ (b = 1 \/ 1 \in notSent)
 /\ addressed' = [addressed EXCEPT ![b] = revision] /\ day' = [day EXCEPT ![b] = today]
 /\ UNCHANGED <<Designation, today, Bank, Requests>>
Look(b) ==
 /\ Attempted(b) /\ Closable(b) /\ notSent' = notSent \cup {b}
 /\ UNCHANGED <<Designation, today, Attempts, booked, Requests>>
Grant(i, b) ==
 /\ Attempted(b) /\ Leaves(b) = "now" /\ booked[b] < 2
 /\ <<i, b>> \notin flight \cup passed /\ flight' = flight \cup {<<i, b>>}
 /\ UNCHANGED <<Designation, today, Attempts, Bank, passed>>
Moves(b) == booked' = [booked EXCEPT ![b] = @ + 1]
Book(i, b) ==
 /\ Rule # "Unlocked" /\ <<i, b>> \in flight /\ flight' = flight \ {<<i, b>>}
 /\ IF Leaves(b) = "now" THEN Moves(b) /\ UNCHANGED notSent
    ELSE IF Closable(b) THEN notSent' = notSent \cup {b} /\ UNCHANGED booked
    ELSE UNCHANGED Bank
 /\ UNCHANGED <<Designation, today, Attempts, passed>>
Check(i, b) ==
 /\ Rule = "Unlocked" /\ <<i, b>> \in flight /\ Leaves(b) = "now"
 /\ flight' = flight \ {<<i, b>>} /\ passed' = passed \cup {<<i, b>>}
 /\ UNCHANGED <<Designation, today, Attempts, Bank>>
Write(i, b) ==
 /\ <<i, b>> \in passed /\ passed' = passed \ {<<i, b>>} /\ Moves(b)
 /\ UNCHANGED <<Designation, today, Attempts, notSent, flight>>
Step ==
 \/ Change \/ WaitEnds \/ DayPasses
 \/ \E b \in Batches :
      \/ Prepare(b) \/ Look(b)
      \/ \E i \in Instances : Grant(i, b) \/ Book(i, b) \/ Check(i, b) \/ Write(i, b)
Left == {b \in Batches : booked'[b] > booked[b]}
Next ==
 /\ Step
 /\ strayed' = (strayed \/ \E b \in Left : Account(addressed[b]) # Account(revision))
 /\ revived' = (revived \/ \E b \in Left : addressed[b] # revision)
 /\ early' = (early \/ (Left # {} /\ waits))
 /\ offDay' = (offDay \/ \E b \in Left : day[b] # today)
Spec == Init /\ [][Next]_vars

PaidOnce == booked[1] + booked[2] <= 1
ToTheAccountOfNow == ~strayed
NoOlderRevisionLeaves == ~revived
AfterTheWait == ~early
OnItsPayoutDay == ~offDay
NotSentNeverAtTheBank == \A b \in notSent : ~AtTheBank(b)
ADayThatIsOverEnds == \A b \in Batches :
 (Attempted(b) /\ ~AtTheBank(b) /\ b \notin notSent /\ today > day[b]) => Closable(b)
NothingLeaves == \A b \in Batches : ~AtTheBank(b)
NothingClosedAsNotSent == notSent = {}
NoNextBatchLeaves == ~AtTheBank(2)
NothingLeavesAfterComingBack == ~(\E b \in Batches : AtTheBank(b) /\ addressed[b] = LastRevision)
=============================================================================
