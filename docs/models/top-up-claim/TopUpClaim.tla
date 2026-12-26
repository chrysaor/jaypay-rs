----------------------------- MODULE TopUpClaim -----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES phase, owner, bank, sends, credits, refunds, work, lost
vars == <<phase,owner,bank,sends,credits,refunds,work,lost>>
Init ==
 /\ phase = "CheckingAccount" /\ owner = "Free" /\ bank = "Empty"
 /\ sends = {} /\ credits = 0 /\ refunds = 0 /\ work = {} /\ lost = "None"

Other ==
 /\ owner = "Free" /\ owner' = "Other"
 /\ UNCHANGED <<phase,bank,sends,credits,refunds,work,lost>>
AccountOK ==
 /\ phase = "CheckingAccount" /\ "claim" \notin work
 /\ work' = {"claim"}
 /\ UNCHANGED <<phase,owner,bank,sends,credits,refunds,lost>>
LegacyOK ==
 /\ Rule = "OldWorker" /\ phase = "CheckingAccount"
 /\ phase' = "Charging" /\ work' = work \cup {"charge"}
 /\ UNCHANGED <<owner,bank,sends,credits,refunds,lost>>
Mismatch ==
 /\ Rule = "IdOnly" /\ owner = "Other" /\ "claim" \in work
 /\ phase = "CheckingAccount" /\ phase' = "Charging" /\ work' = work \cup {"charge"}
 /\ UNCHANGED <<owner,bank,sends,credits,refunds,lost>>
Claim ==
 /\ "claim" \in work /\ owner = "Free"
 /\ owner' = "Reserved"
 /\ UNCHANGED <<phase,bank,sends,credits,refunds,work,lost>>
Reply ==
 /\ "claim" \in work
 /\ phase = "CheckingAccount" /\ owner \in {"Reserved","Other"}
 /\ IF owner = "Reserved"
    THEN /\ phase' = "Charging" /\ work' = work \cup {"charge"}
    ELSE /\ phase' = "Rejected" /\ work' = work
 /\ UNCHANGED <<owner,bank,sends,credits,refunds,lost>>
Expire ==
 /\ phase = "CheckingAccount" /\ phase' = "Voiding"
 /\ UNCHANGED <<owner,bank,sends,credits,refunds,work,lost>>
Void ==
 /\ phase = "Voiding" /\ phase' = "Rejected"
 /\ owner' = IF owner = "Other" THEN owner ELSE "Closed"
 /\ UNCHANGED <<bank,sends,credits,refunds,work,lost>>
LateAck ==
 /\ Rule = "LateAck" /\ phase \in {"Voiding","Rejected"} /\ owner = "Closed"
 /\ "claim" \in work /\ lost = "CheckingAccount" /\ phase' = "Charging" /\ work' = work \cup {"charge"}
 /\ UNCHANGED <<owner,bank,sends,credits,refunds,lost>>
Lose ==
 /\ lost = "None" /\ ((phase = "CheckingAccount" /\ owner = "Reserved") \/
               (phase = "Charging" /\ bank = "Moved") \/
               (phase = "Credit" /\ credits = 1) \/
               (phase = "Reverse" /\ refunds = 1))
 /\ lost' = phase
 /\ UNCHANGED <<phase,owner,bank,sends,credits,refunds,work>>
Send(i) ==
 /\ "charge" \in work /\ i \notin sends /\ sends' = sends \cup {i}
 /\ bank' = IF bank = "Empty" THEN "Moved" ELSE IF Rule = "NoBankKey" /\ bank = "Moved" THEN "Twice" ELSE bank
 /\ UNCHANGED <<phase,owner,credits,refunds,work,lost>>
Observe ==
 /\ phase = "Charging" /\ bank = "Moved"
 /\ phase' \in {"Credit","Hold"}
 /\ UNCHANGED <<owner,bank,sends,credits,refunds,work,lost>>
Timeout ==
 /\ phase = "Charging" /\ phase' = "Reverse"
 /\ owner' = IF Rule = "Release" THEN "Free"
              ELSE IF owner = "Other" THEN owner ELSE "Closed"
 /\ UNCHANGED <<bank,sends,credits,refunds,work,lost>>
Post ==
 /\ phase \in {"Credit","Hold"}
 /\ IF owner \in {"Other","Closed"}
    THEN /\ phase' = "LedgerRefused" /\ UNCHANGED <<owner,credits>>
    ELSE /\ owner' = IF phase = "Credit" THEN "Posted" ELSE "Held"
         /\ credits' = IF phase = "Credit" /\ (owner # "Posted" \/ Rule = "Double")
                       THEN credits+1 ELSE credits
         /\ phase' = phase
 /\ UNCHANGED <<bank,sends,refunds,work,lost>>
Reverse ==
 /\ phase = "Reverse" /\ bank \in {"Empty","Moved"}
 /\ bank' = IF bank = "Moved" THEN "Returned" ELSE "Fenced"
 /\ refunds' = IF bank = "Moved" THEN refunds+1 ELSE refunds
 /\ UNCHANGED <<phase,owner,sends,credits,work,lost>>
Finish ==
 /\ (phase = "Credit" /\ owner = "Posted") \/ (phase = "Hold" /\ owner = "Held")
    \/ (phase = "Reverse" /\ bank \in {"Returned","Fenced"})
 /\ phase' = "Done"
 /\ UNCHANGED <<owner,bank,sends,credits,refunds,work,lost>>
Next == Other \/ AccountOK \/ LegacyOK \/ Mismatch \/ Claim \/ Reply \/ Expire \/ Void \/ LateAck \/ Lose
        \/ (\E i \in 1..2 : Send(i)) \/ Observe \/ Timeout \/ Post \/ Reverse \/ Finish
Progress == AccountOK \/ Claim \/ Reply \/ Expire \/ Void \/ Observe \/ Timeout \/ Reverse \/ Finish
            \/ (Post /\ owner \notin {"Posted","Held"})
Spec == Init /\ [][Next]_vars /\ WF_vars(Progress)
EventuallyClosed == <> (phase \in {"Rejected","Done"})
BankOnce == bank # "Twice"
NoExpiryWitness == ~(phase = "Rejected" /\ owner = "Closed" /\ lost = "CheckingAccount" /\ sends = {})
NoRetryWitness == ~(phase = "Done" /\ credits = 1 /\ lost = "CheckingAccount")
NoOrphan == ~(bank = "Moved" /\ phase = "LedgerRefused")
OwnBeforeSend == "charge" \in work => owner \notin {"Free","Other"}
NoLateCharge == "charge" \in work /\ owner = "Closed" => phase \in {"Reverse","Done"}
Once == credits <= 1 /\ refunds <= 1 /\ credits+refunds <= 1
Accounted == (credits = 1 => bank = "Moved" /\ owner = "Posted")
             /\ (refunds = 1 => bank = "Returned")
             /\ (bank = "Moved" /\ phase \in {"Done","Rejected"} => owner \in {"Posted","Held"})
NoCreditWitness == ~(phase = "Done" /\ credits = 1 /\ sends = {1,2} /\ lost = "Credit")
NoReturnWitness == ~(phase = "Done" /\ refunds = 1 /\ lost = "Reverse")
NoHoldWitness == ~(phase = "Done" /\ owner = "Held")
NoFenceWitness == ~(phase = "Done" /\ bank = "Fenced" /\ sends = {1,2})
Proven == "charge" \in work => "claim" \in work /\ owner \notin {"Free","Other"}
NoConflictWitness == ~(phase = "Rejected" /\ owner = "Other" /\ "claim" \in work /\ sends = {})
=============================================================================
