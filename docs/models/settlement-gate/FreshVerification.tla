-------------------------- MODULE FreshVerification --------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES proof, owner, held, reader, stage, publisher, round, delayed, replayed
vars == <<proof, owner, held, reader, stage, publisher, round, delayed, replayed>>

Init ==
 /\ proof = "current" /\ owner = 1 /\ held = TRUE /\ reader = 0 /\ stage = "waiting"
 /\ publisher = 0 /\ round = 1 /\ delayed = FALSE /\ replayed = FALSE

Invalidate ==
 /\ owner = 1 /\ held /\ proof = "current"
 /\ proof' \in {"expired", "revision", "restored"}
 /\ UNCHANGED <<owner, held, reader, stage, publisher, round, delayed, replayed>>

Replace ==
 /\ held /\ (owner = 1 \/ (Rule = "Duplicate" /\ owner = 2))
 /\ (proof \in {"expired", "revision"}
    \/ (Rule = "Early" /\ proof = "current")
    \/ (Rule = "Restore" /\ proof = "restored"))
 /\ owner' = owner + 1 /\ held' = (Rule # "Drop")
 /\ UNCHANGED <<proof, reader, stage, publisher, round, delayed, replayed>>

Read ==
 /\ owner = 2 /\ stage = "waiting" /\ stage' = "read"
 /\ reader' \in {2, 3}
 /\ UNCHANGED <<proof, owner, held, publisher, round, delayed, replayed>>

Pass ==
 /\ owner = 2 /\ stage = "read" /\ stage' = "passed"
 /\ (reader = owner \/ Rule = "Foreign")
 /\ UNCHANGED <<proof, owner, held, reader, publisher, round, delayed, replayed>>

Advance(who) ==
 /\ held' = FALSE /\ publisher' = who /\ round' = round + 1
 /\ UNCHANGED <<proof, owner, reader, stage, delayed, replayed>>

Publish ==
 /\ held
 /\ ((owner = 1 /\ (proof = "current" \/ Rule = "Stale"))
    \/ (owner = 2 /\ (stage = "passed" \/ Rule = "Reuse")))
 /\ Advance(owner)

Late ==
 /\ owner = 2 /\ ~delayed /\ delayed' = TRUE
 /\ IF Rule = "Late" /\ held
    THEN /\ publisher' = 1 /\ held' = FALSE /\ round' = round + 1
    ELSE UNCHANGED <<publisher, held, round>>
 /\ UNCHANGED <<proof, owner, reader, stage, replayed>>

Repeat ==
 /\ publisher # 0 /\ ~replayed /\ replayed' = TRUE
 /\ round' = IF Rule = "Repeat" THEN round + 1 ELSE round
 /\ UNCHANGED <<proof, owner, held, reader, stage, publisher, delayed>>

Next == Invalidate \/ Replace \/ Read \/ Pass \/ Publish \/ Late \/ Repeat
Spec == Init /\ [][Next]_vars
ContinuousHold == held = (publisher = 0)
OnlyStale == owner # 1 => proof \in {"expired", "revision"}
SingleReplacement == owner <= 2
CurrentOwner == publisher = 0 \/ publisher = owner
CurrentProof == publisher = 1 => proof = "current"
FreshRead == publisher = 2 => stage = "passed"
OwnRead == stage = "passed" => reader = owner
Once == round <= 2
Renewed == publisher = 2 /\ delayed /\ replayed /\ ~held /\ round = 2
NoRenewal == ~(proof = "expired" /\ Renewed)
NoRevision == ~(proof = "revision" /\ Renewed)
NoRetry == ~(publisher = 1 /\ replayed /\ ~held /\ round = 2)
==============================================================================
