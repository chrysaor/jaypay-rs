---------------------------- MODULE ReviewGate ----------------------------
EXTENDS Naturals, FiniteSets
CONSTANTS N, Changes, Rule, Capacity
VARIABLES seq, phase, ledger, seen, genAt, badRuns, high, epoch, proof, lifted, stale
vars == <<seq,phase,ledger,seen,genAt,badRuns,high,epoch,proof,lifted,stale>>
Runs == 1..N
Active == {i \in Runs : phase[i] \in {"ticket","dirty","pass"}}
Init ==
 /\ seq = 0 /\ ledger = 0 /\ epoch = 1 /\ high = 0
 /\ badRuns = {} /\ proof = 0 /\ lifted = FALSE /\ stale = FALSE
 /\ phase = [i \in Runs |-> "none"]
 /\ seen = [i \in Runs |-> {}] /\ genAt = [i \in Runs |-> 0]
Change ==
 /\ ledger < Changes /\ ledger' = ledger+1
 /\ UNCHANGED <<seq,phase,seen,genAt,badRuns,high,epoch,proof,lifted,stale>>
Issue ==
 /\ seq < N /\ Cardinality(Active) < Capacity
 /\ seq' = seq + 1
 /\ phase' = [phase EXCEPT ![seq+1] = "ticket"]
 /\ UNCHANGED <<ledger,seen,genAt,badRuns,high,epoch,proof,lifted,stale>>
Snap(i) ==
 /\ phase[i] = "ticket"
 /\ phase' = [phase EXCEPT ![i] = IF ledger % 2 = 1 THEN "dirty" ELSE "pass"]
 /\ seen' = [seen EXCEPT ![i] = badRuns]
 /\ genAt' = [genAt EXCEPT ![i] = epoch]
 /\ UNCHANGED <<seq,ledger,badRuns,high,epoch,proof,lifted,stale>>
Finish(i) ==
 /\ phase[i] \in {"pass","dirty"}
 /\ phase' = [phase EXCEPT ![i] = IF @ = "pass" THEN "cleanDone" ELSE "badDone"]
 /\ badRuns' = IF phase[i] = "dirty" THEN badRuns \cup {i} ELSE badRuns
 /\ high' = IF phase[i] = "dirty" /\ i > high THEN i ELSE high
 /\ epoch' = IF phase[i] = "dirty" /\ (Rule # "Once" \/ badRuns = {}) THEN epoch+1 ELSE epoch
 /\ UNCHANGED <<seq,ledger,seen,genAt,proof,lifted,stale>>
CanLift(i) ==
 CASE Rule = "Id" -> i > high
   [] Rule = "Visible" -> badRuns \subseteq seen[i]
   [] OTHER -> genAt[i] = epoch
Lift(i) ==
 /\ phase[i] = "cleanDone" /\ CanLift(i)
 /\ proof' = i /\ lifted' = TRUE /\ stale' = ~(badRuns \subseteq seen[i])
 /\ UNCHANGED <<seq,phase,ledger,seen,genAt,badRuns,high,epoch>>
Next == ~lifted /\ (Change \/ Issue \/ (\E i \in Runs : Snap(i) \/ Finish(i) \/ Lift(i)))
Spec == Init /\ [][Next]_vars
Covers == ~stale
NoLift == ~lifted
NoRepairLift == ~(lifted /\ badRuns # {})
=============================================================================
