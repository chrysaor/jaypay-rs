------------------------------- MODULE Scope --------------------------------
EXTENDS Naturals, FiniteSets
CONSTANTS Rule, Round
VARIABLES used, debt, active, stamp, proof, target, obsolete, leak, otherPaid,
          damage, turns, runs, seen, decides, sawOn, on, flips, hold, owed, known, harm, event
vars == <<used,debt,active,stamp,proof,target,obsolete,leak,otherPaid,
          damage,turns,runs,seen,decides,sawOn,on,flips,hold,owed,known,harm,event>>
ledger == <<damage,turns,runs,seen,decides,sawOn,on,flips,hold,owed,known,harm,event>>
Staff == {"staffG","staffA"}
Global == {"staffG","badG","gap"}
Reasons == Global \cup {"staffA","badA1","badA2"}
Found == {"badG","badA1"}
Causes == Rule \in {"Separate","Shadow","Ignore"}
Applies(r,m) == r \in Global \/ m = "A"
SameScope(x,y) == (x \in Global) = (y \in Global)
Hit == IF damage = 0 THEN {} ELSE IF damage = 1 THEN {"A"} ELSE {"A","B"}
Read == IF damage = 0 THEN "clean" ELSE IF damage = 1 THEN "A" ELSE "wide"
Covered(s) == IF s = "wide" THEN {"A","B"} ELSE IF s = "A" THEN {"A"} ELSE {}
Init ==
 /\ used = {} /\ debt = {} /\ active = {} /\ stamp = 0
 /\ proof = 0 /\ target = "" /\ obsolete = FALSE /\ leak = FALSE /\ otherPaid = FALSE
 /\ damage \in (IF Causes THEN {0} ELSE 0..2) /\ turns = 0 /\ runs = 0
 /\ seen = "none" /\ decides = FALSE /\ sawOn = TRUE /\ on = FALSE /\ flips = 0 /\ hold = FALSE
 /\ owed = {} /\ known = {} /\ harm = FALSE /\ event = ""
Open(r) ==
 /\ Causes \/ r = "staffA"
 /\ r \notin used /\ used' = used \cup {r} /\ debt' = debt \cup {r}
 /\ active' = IF Rule = "Shadow" /\ (\E a \in active : SameScope(a,r))
                 THEN active ELSE active \cup {r}
 /\ stamp' = stamp+1
 /\ UNCHANGED <<proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED ledger
LiftStaff(r) ==
 /\ r \in (Staff \cap active)
 /\ debt' = debt \ {r} /\ active' = active \ {r} /\ stamp' = stamp+1
 /\ UNCHANGED <<used,proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED ledger
Prove(r) ==
 /\ Causes
 /\ r \in (active \ Staff) /\ target = ""
 /\ target' = r /\ proof' = stamp
 /\ UNCHANGED <<used,active,debt,stamp,obsolete,leak,otherPaid>>
 /\ UNCHANGED ledger
Apply ==
 /\ Causes
 /\ target # ""
 /\ LET ok == proof = stamp \/ Rule = "Ignore"
    IN /\ active' = IF ok THEN active \ {target} ELSE active
       /\ debt' = IF ok THEN debt \ {target} ELSE debt
       /\ stamp' = IF ok THEN stamp+1 ELSE stamp
       /\ obsolete' = (obsolete \/ (ok /\ proof # stamp))
 /\ target' = "" /\ proof' = 0
 /\ UNCHANGED <<used,leak,otherPaid>>
 /\ UNCHANGED ledger
Commit(m) ==
 /\ ~hold
 /\ ~(\E r \in active : Applies(r,m))
 /\ leak' = (leak \/ (\E r \in debt : Applies(r,m)))
 /\ otherPaid' = (otherPaid \/ (m = "B" /\ ("badA1" \in debt \/ "A" \in known)))
 /\ harm' = (harm \/ m \in known)
 /\ event' = IF m = "B" /\ event = "advanced" /\ "A" \in known THEN "resumed" ELSE event
 /\ UNCHANGED <<used,debt,active,stamp,proof,target,obsolete>>
 /\ UNCHANGED <<damage,turns,runs,seen,decides,sawOn,on,flips,hold,owed,known>>
Break ==
 /\ ~Causes /\ turns < 3 /\ damage < 2
 /\ damage' = damage+1 /\ turns' = turns+1
 /\ UNCHANGED <<used,debt,active,stamp,proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<runs,seen,decides,sawOn,on,flips,hold,owed,known,harm,event>>
Repair ==
 /\ ~Causes /\ turns < 3 /\ damage > 0
 /\ damage' = damage-1 /\ turns' = turns+1
 /\ known' = IF damage = 2 THEN known \ {"B"} ELSE {}
 /\ UNCHANGED <<used,debt,active,stamp,proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<runs,seen,decides,sawOn,on,flips,hold,owed,harm,event>>
Complete(s,p,a,switch,deciding) ==
 LET fresh == p = stamp
     narrow == s = "A" /\ switch
     found == s \in {"A","wide"}
     lifts == a \in active /\ fresh /\ (s = "clean" \/ (a = "badG" /\ narrow))
     byItself == Rule = "Narrowed" /\ narrow /\ "badG" \in active
     advance == deciding /\ fresh /\ (s = "clean" \/ (narrow /\ Round \in {"Blocked","Bare"}))
     later == narrow /\ ((Rule = "Split" /\ lifts) \/ (Round = "Bare" /\ advance))
     opened == IF ~found THEN {}
               ELSE IF ~narrow THEN {"badG"}
               ELSE IF later THEN {} ELSE {"badA1"}
     closed == (IF lifts THEN {a} ELSE {}) \cup (IF byItself THEN {"badG"} ELSE {})
 IN /\ active' = (active \ closed) \cup opened
    /\ owed' = IF later THEN owed \cup {"badA1"} ELSE owed
    /\ stamp' = IF found \/ lifts THEN stamp+1 ELSE stamp
    /\ known' = known \cup (Covered(s) \cap Hit)
    /\ hold' = IF advance THEN FALSE ELSE hold
    /\ event' = IF lifts /\ a = "badG" /\ narrow THEN "narrowed"
                ELSE IF lifts /\ a = "badA1" THEN "cleared"
                ELSE IF s = "wide" /\ "badG" \notin active /\ event = "narrowed" THEN "returned"
                ELSE IF advance /\ known' # {} THEN "advanced"
                ELSE IF advance THEN "released"
                ELSE event
Start(a,d) ==
 /\ ~Causes /\ seen = "none" /\ runs < 4
 /\ d => Round # "Off"
 /\ a = "" \/ a \in (active \cap Found)
 /\ seen' = Read /\ proof' = stamp /\ target' = a /\ runs' = runs+1
 /\ sawOn' = (Rule # "Unlocked" \/ on)
 /\ decides' = d /\ hold' = (hold \/ d)
 /\ UNCHANGED <<used,debt,active,stamp,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<damage,turns,on,flips,owed,known,harm,event>>
Finish ==
 /\ ~Causes /\ seen # "none"
 /\ Complete(seen, proof, target, IF Rule = "Unlocked" THEN sawOn ELSE on, decides)
 /\ seen' = "none" /\ proof' = 0 /\ target' = "" /\ decides' = FALSE /\ sawOn' = TRUE
 /\ UNCHANGED <<used,debt,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<damage,turns,runs,on,flips,harm>>
Glance ==
 /\ ~Causes /\ runs < 4
 /\ Complete(Read, stamp, "", on, FALSE)
 /\ runs' = runs+1
 /\ UNCHANGED <<used,debt,proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<damage,turns,seen,decides,sawOn,on,flips,harm>>
Settle ==
 /\ ~Causes /\ owed # {}
 /\ active' = active \cup owed /\ owed' = {} /\ stamp' = stamp+1
 /\ UNCHANGED <<used,debt,proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<damage,turns,runs,seen,decides,sawOn,on,flips,hold,known,harm,event>>
SwitchOn ==
 /\ ~Causes /\ ~on /\ flips < 2
 /\ on' = TRUE /\ flips' = flips+1
 /\ UNCHANGED <<used,debt,active,stamp,proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<damage,turns,runs,seen,decides,sawOn,hold,owed,known,harm,event>>
SwitchOff ==
 /\ ~Causes /\ on /\ flips < 2
 /\ on' = FALSE /\ flips' = flips+1
 /\ IF "badA1" \in active
       THEN /\ active' = (active \ {"badA1"}) \cup (IF Rule = "Drop" THEN {} ELSE {"badG"})
            /\ stamp' = stamp+1
            /\ event' = IF Rule = "Drop" THEN event ELSE "promoted"
       ELSE UNCHANGED <<active,stamp,event>>
 /\ UNCHANGED <<used,debt,proof,target,obsolete,leak,otherPaid>>
 /\ UNCHANGED <<damage,turns,runs,seen,decides,sawOn,hold,owed,known,harm>>
DoProof == \E r \in Reasons : Prove(r)
DoStaff == \E r \in Staff : LiftStaff(r)
Next == (\E r \in Reasons : Open(r)) \/ DoStaff \/ DoProof \/ Apply
        \/ (\E m \in {"A","B"} : Commit(m))
        \/ Break \/ Repair \/ (\E a \in Found \cup {""}, d \in BOOLEAN : Start(a,d)) \/ Finish \/ Glance
        \/ Settle \/ SwitchOn \/ SwitchOff
Spec == Init /\ [][Next]_vars /\ WF_vars(DoProof) /\ WF_vars(Apply) /\ WF_vars(DoStaff)
Retained == active = debt
Safe == ~leak /\ ~obsolete
NeverPaidOther == ~otherPaid
EventuallyClear == <>[](debt = {})
Sound == ~harm
GlobalWhenOff == on \/ "badA1" \notin active
NeverNarrowed == event # "narrowed"
NeverReturned == event # "returned"
NeverCleared == event # "cleared"
NeverPromoted == event # "promoted"
NeverReleased == event # "released"
NeverAdvanced == event # "advanced"
NeverResumed == event # "resumed"
NeverStalled == ~(hold /\ seen = "none" /\ known = {"A"} /\ "badG" \notin active)
NeverTwoCauses == ~({"staffA","badA1"} \subseteq active)
=============================================================================
