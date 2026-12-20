---------------------------- MODULE Admission -----------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES damaged, staff, s0, s1, item, failedRecord, failedSend, lateEffect,
          blind, pastOld, afterDetection
vars == <<damaged,staff,s0,s1,item,failedRecord,failedSend,lateEffect,
          blind,pastOld,afterDetection>>
Init ==
 /\ damaged = FALSE /\ staff = 0 /\ s0 = 0 /\ s1 = 0 /\ item = 0
 /\ failedRecord = FALSE /\ failedSend = FALSE /\ lateEffect = FALSE /\ blind = FALSE /\ pastOld = FALSE /\ afterDetection = FALSE
Detected == s1 = 2
Closed == Detected \/ staff = 1
Scanning == s0 = 1 \/ s1 = 1
Gate == ~Closed /\ (Rule # "Batch" \/ ~Scanning)
UnchangedItem == UNCHANGED <<item,failedRecord,failedSend,lateEffect,blind,pastOld,afterDetection>>
Damage == /\ ~damaged /\ damaged' = TRUE /\ UnchangedItem /\ UNCHANGED <<staff,s0,s1>>
Staff == /\ staff < 2 /\ staff' = staff+1 /\ UnchangedItem /\ UNCHANGED <<damaged,s0,s1>>
OldScan ==
 /\ ((s0 = 0 /\ ~damaged /\ s0' = 1) \/ (s0 = 1 /\ damaged /\ s0' = 2))
 /\ UnchangedItem /\ UNCHANGED <<damaged,staff,s1>>
BadScan ==
 /\ damaged /\ s1 < 2 /\ s1' = s1 + 1
 /\ UnchangedItem /\ UNCHANGED <<damaged,staff,s0>>
UnchangedFacts == UNCHANGED <<damaged,staff,s0,s1>>
Admit ==
 /\ item = 0 /\ ~Closed /\ item' = 1 /\ UnchangedFacts
 /\ UNCHANGED <<failedRecord,failedSend,lateEffect,blind,pastOld,afterDetection>>
Record ==
 /\ item = 1 /\ (Rule = "AB" \/ Gate) /\ item' = 2 /\ UnchangedFacts
 /\ failedRecord' = Closed
 /\ UNCHANGED <<failedSend,lateEffect,blind,pastOld,afterDetection>>
CommitSend ==
 /\ item = 2 /\ (Rule \in {"AB","D3"} \/ Gate) /\ item' = 3 /\ UnchangedFacts
 /\ failedSend' = Closed /\ afterDetection' = Detected
 /\ blind' = damaged /\ pastOld' = (s0 = 2) /\ UNCHANGED <<lateEffect,failedRecord>>
ExternalEffect ==
 /\ item = 3 /\ item' = 4 /\ lateEffect' = Closed /\ UnchangedFacts
 /\ UNCHANGED <<failedRecord,failedSend,blind,pastOld,afterDetection>>
Next == Damage \/ Staff \/ OldScan \/ BadScan \/ Admit \/ Record \/ CommitSend \/ ExternalEffect
Spec == Init /\ [][Next]_vars
NoRecordWhenClosed == ~failedRecord
NoSendWhenClosed == ~failedSend
NoSendAfterFinding == ~afterDetection
NoBlindWindow == ~blind
FirstCompletionProtects == ~pastOld
NoLateEffect == ~lateEffect
NoEffect == item # 4
=============================================================================
