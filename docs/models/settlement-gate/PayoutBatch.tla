---------------------------- MODULE PayoutBatch ----------------------------
EXTENDS Naturals, FiniteSets
CONSTANT Rule
VARIABLES recorded, items, state, account, to, refusedAt, flight, moves, fenced,
          returned, posted, undone, freed, oldMoved, view, told, stranded, held, crossed, hurried, strayed,
          aim, got, leaving, partly
vars == <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
          returned, posted, undone, freed, oldMoved, view, told, stranded, held, crossed, hurried, strayed,
          aim, got, leaving, partly>>

New == 1..2
Old == 3
Payments == New \cup {Old}
Batches == 1..3
Instances == 1..2

Init ==
 /\ recorded = {} /\ items = [b \in Batches |-> {}]
 /\ state = [b \in Batches |-> "none"] /\ account = 1
 /\ to = [b \in Batches |-> 0] /\ refusedAt = {} /\ flight = {}
 /\ moves = [b \in Batches |-> 0] /\ fenced = {} /\ returned = {} /\ posted = {}
 /\ undone = {} /\ freed = [b \in Batches |-> {}] /\ hurried = FALSE /\ strayed = FALSE
 /\ oldMoved = FALSE /\ view = [i \in Instances |-> {}] /\ told = {} /\ stranded = FALSE
 /\ held = 0 /\ crossed = FALSE
 /\ aim = {} /\ got = {} /\ leaving = FALSE /\ partly = FALSE

Open == {b \in Batches : state[b] = "open"}
Used == {b \in Batches : state[b] # "none"}
Holding == {b \in Batches : state[b] \in {"open", "moved"}
                            /\ ~(Rule = "Returned" /\ b \in returned)}
Taken == IF Rule = "Caller" THEN told
         ELSE UNION ({items[b] : b \in Holding}
                     \cup {items[b] \ freed[b] : b \in {c \in Batches : state[c] = "refused"}})
Eligible == recorded \cup (IF Rule = "AnyRecord" THEN {Old} ELSE {})
Free == Eligible \ (Taken \cup got)
Settled(b) ==
 CASE state[b] = "moved" -> items[b] \subseteq posted /\ (b \in returned => items[b] \subseteq undone)
   [] state[b] = "refused" -> items[b] = freed[b]
   [] OTHER -> TRUE
Remains(b) == Cardinality(items[b]) * (IF b \in returned THEN 0 ELSE 1)
              + Cardinality(items[b] \cap undone)
Done(b) ==
 CASE Rule = "NetZero" /\ state[b] = "moved" -> Remains(b) = Cardinality(items[b] \cap posted)
   [] Rule = "FirstPart" /\ state[b] = "moved" -> items[b] \cap posted # {}
   [] Rule = "FirstPart" /\ state[b] = "refused" -> freed[b] # {}
   [] OTHER -> Settled(b)
LastDone(b) == Rule = "Hurry" \/ \A other \in Batches \ {b} : Done(other)
NoneHeld == held = 0 \/ Rule = "HoldIgnored"
Allowed ==
 /\ NoneHeld /\ LastDone(0)
 /\ Open = {} \/ Rule = "Beside"
 /\ account \notin refusedAt \/ Rule = "SameAccount"
MayMake == Allowed /\ Free # {} /\ Used # Batches /\ aim = {}
Made(chosen) ==
 LET b == Cardinality(Used) + 1
 IN items' = [items EXCEPT ![b] = chosen] /\ state' = [state EXCEPT ![b] = "open"]

Record(p) ==
 /\ p \notin recorded /\ recorded' = recorded \cup {p}
 /\ UNCHANGED <<items, state, account, to, refusedAt, flight, moves, fenced, returned,
                posted, undone, freed, oldMoved, view, told, stranded, held>>
OldLands ==
 /\ ~oldMoved /\ oldMoved' = TRUE
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, undone, freed, view, told, stranded, held>>
Elsewhere == <<recorded, account, to, refusedAt, flight, moves, fenced, returned,
               posted, undone, freed, oldMoved, view, told, stranded, held>>
CloseTheTarget ==
 /\ Rule # "Unlocked" /\ MayMake /\ aim' = Free
 /\ UNCHANGED <<Elsewhere, items, state, got, leaving, partly>>
Missing == (IF Rule = "LateJoins" THEN Free ELSE aim) \ got
Gather(p) ==
 /\ aim # {} /\ ~leaving /\ p \in Missing /\ got' = got \cup {p}
 /\ UNCHANGED <<Elsewhere, items, state, aim, leaving, partly>>
Sealable ==
 /\ aim # {} /\ ~leaving /\ (Allowed \/ Rule = "SealedUnseen")
 /\ aim \subseteq got \/ (Rule = "HalfSealed" /\ got # {})
Seal ==
 /\ Sealable /\ Made(got) /\ aim' = {} /\ got' = {} /\ partly' = (partly \/ got # aim)
 /\ UNCHANGED <<Elsewhere, leaving>>
Droppable == aim # {} /\ ~leaving /\ aim \subseteq got /\ ~Allowed /\ Rule # "LeftOpen"
GiveUp ==
 /\ Droppable
 /\ IF Rule = "DroppedAtOnce" THEN aim' = {} /\ UNCHANGED leaving ELSE leaving' = TRUE /\ UNCHANGED aim
 /\ UNCHANGED <<Elsewhere, items, state, got, partly>>
Empty(p) ==
 /\ leaving /\ p \in got /\ got' = got \ {p}
 /\ UNCHANGED <<Elsewhere, items, state, aim, leaving, partly>>
Emptied ==
 /\ leaving /\ got = {} /\ aim' = {} /\ leaving' = FALSE
 /\ UNCHANGED <<Elsewhere, items, state, got, partly>>
Drafting == CloseTheTarget \/ Seal \/ GiveUp \/ Emptied \/ \E p \in Payments : Gather(p) \/ Empty(p)
Read(i) ==
 /\ Rule = "Unlocked" /\ MayMake /\ view[i] = {} /\ view' = [view EXCEPT ![i] = Free]
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, undone, freed, oldMoved, told, stranded, held>>
Write(i) ==
 /\ view[i] # {} /\ Used # Batches /\ Made(view[i])
 /\ view' = [view EXCEPT ![i] = {}]
 /\ UNCHANGED <<recorded, account, to, refusedAt, flight, moves, fenced, returned,
                posted, undone, freed, oldMoved, told, stranded, held>>
Tell(b) ==
 /\ Rule = "Caller" /\ b \in Used /\ ~(items[b] \subseteq told)
 /\ told' = told \cup items[b]
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, undone, freed, oldMoved, view, stranded, held>>
Register ==
 /\ account = 1 /\ account' = 2
 /\ UNCHANGED <<recorded, items, state, to, refusedAt, flight, moves, fenced, returned,
                posted, undone, freed, oldMoved, view, told, stranded, held>>
Grant(i, b) ==
 /\ NoneHeld /\ (to[b] # 0 \/ LastDone(b))
 /\ state[b] = "open" /\ <<i, b>> \notin flight /\ flight' = flight \cup {<<i, b>>}
 /\ to' = [to EXCEPT ![b] = IF @ = 0 THEN account ELSE @]
 /\ UNCHANGED <<recorded, items, state, account, refusedAt, moves, fenced, returned,
                posted, undone, freed, oldMoved, view, told, stranded, held>>
Drop(i, b) ==
 /\ <<i, b>> \in flight /\ flight' = flight \ {<<i, b>>}
 /\ stranded' = (stranded \/ (flight = {<<i, b>>} /\ moves[b] = 0 /\ b \notin fenced))
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, moves, fenced, returned,
                posted, undone, freed, oldMoved, view, told, held>>
Send(i, b) ==
 /\ <<i, b>> \in flight /\ flight' = flight \ {<<i, b>>}
 /\ moves' = IF (b \notin fenced \/ Rule = "Reversed") /\ (moves[b] = 0 \/ (Rule = "Unchecked" /\ moves[b] = 1))
                /\ (to[b] = account \/ Rule = "AccountBefore")
             THEN [moves EXCEPT ![b] = @ + 1] ELSE moves
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, fenced, returned, posted, undone, freed,
                oldMoved, view, told, stranded, held>>
Refuse(i, b) ==
 /\ <<i, b>> \in flight /\ moves[b] = 0 /\ b \notin fenced
 /\ flight' = flight \ {<<i, b>>} /\ fenced' = fenced \cup {b}
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, moves, returned, posted, undone, freed,
                oldMoved, view, told, stranded, held>>
Shut(b) ==
 /\ state[b] = "open" /\ held # b /\ b \notin fenced
 /\ moves[b] = 0 \/ Rule = "ShutUnseen"
 /\ fenced' = fenced \cup {b}
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, returned, posted, undone, freed,
                oldMoved, view, told, stranded, held>>
Closable(b) ==
 \/ b \in fenced
 \/ Rule = "Absence" /\ to[b] # 0 /\ moves[b] = 0
 \/ Rule = "Timeout" /\ to[b] # 0
Close(b, ofTheAccount) ==
 /\ held # b /\ state[b] = "open" /\ Closable(b) /\ state' = [state EXCEPT ![b] = "refused"]
 /\ refusedAt' = IF ofTheAccount THEN refusedAt \cup {to[b]} ELSE refusedAt
 /\ UNCHANGED <<recorded, items, account, to, flight, moves, fenced, returned, posted, undone, freed,
                oldMoved, view, told, stranded, held>>
Confirm(b) ==
 /\ state[b] = "open" /\ moves[b] > 0 /\ state' = [state EXCEPT ![b] = "moved"]
 /\ UNCHANGED <<recorded, items, account, to, refusedAt, flight, moves, fenced, returned,
                posted, undone, freed, oldMoved, view, told, stranded, held>>
Return(b) ==
 /\ state[b] = "moved" /\ b \notin returned /\ returned' = returned \cup {b}
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                posted, undone, freed, oldMoved, view, told, stranded, held>>
Posts(b) == IF state[b] = "moved" /\ ~(Rule = "ReturnFirst" /\ b \in returned)
            THEN items[b] \ posted ELSE {}
Reverses(b) == IF b \in returned /\ (items[b] \subseteq posted \/ Rule = "AnyOrder")
               THEN items[b] \ undone ELSE {}
Frees(b) == IF state[b] = "refused" THEN items[b] \ freed[b] ELSE {}
Post(b, p) ==
 /\ p \in Posts(b) /\ posted' = posted \cup {p}
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, undone, freed, oldMoved, view, told, stranded, held>>
Reverse(b, p) ==
 /\ p \in Reverses(b) /\ undone' = undone \cup {p}
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, freed, oldMoved, view, told, stranded, held>>
Release(b, p) ==
 /\ p \in Frees(b) /\ freed' = [freed EXCEPT ![b] = @ \cup {p}]
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, undone, oldMoved, view, told, stranded, held>>
Hold(b) ==
 /\ held = 0 /\ b \in Used /\ held' = b
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, undone, freed, oldMoved, view, told, stranded>>
Step ==
 \/ OldLands \/ Register
 \/ \E p \in New : Record(p)
 \/ \E i \in Instances : Read(i) \/ Write(i)
 \/ \E b \in Batches :
      \/ Tell(b) \/ Confirm(b) \/ Return(b) \/ Hold(b) \/ Shut(b)
      \/ \E p \in Payments : Post(b, p) \/ Reverse(b, p) \/ Release(b, p)
      \/ \E cause \in BOOLEAN : Close(b, cause)
      \/ \E i \in Instances : Grant(i, b) \/ Drop(i, b) \/ Send(i, b) \/ Refuse(i, b)
Crosses ==
 /\ held # 0
 /\ \/ Used' # Used \/ ~(flight' \subseteq flight)
    \/ state'[held] = "refused" /\ state[held] # "refused"
Hurries ==
 LET begun == (Used' \ Used) \cup {b \in Batches : to[b] = 0 /\ to'[b] # 0}
 IN \E b \in begun : \E other \in Batches \ {b} : ~Settled(other)
Strays == \E b \in Batches : moves'[b] > moves[b] /\ to[b] # account
Draft == <<aim, got, leaving, partly>>
Next == (Drafting \/ (Step /\ UNCHANGED Draft)) /\ crossed' = (crossed \/ Crosses) /\ hurried' = (hurried \/ Hurries)
 /\ strayed' = (strayed \/ Strays)
Spec == Init /\ [][Next]_vars

Times(p) ==
 Cardinality(UNION {{<<b, n>> : n \in 1..moves[b]} : b \in {c \in Batches : p \in items[c]}})
 + (IF p = Old /\ oldMoved THEN 1 ELSE 0)
AtMostOnce == \A p \in Payments : Times(p) <= 1
OneOpen == Cardinality(Open) <= 1
Whole ==
 /\ \A b \in Open : items[b] \cap posted = {}
 /\ undone \subseteq posted
 /\ \A b \in {c \in Batches : state[c] = "moved"} :
      items[b] \cap undone # {} => b \in returned /\ items[b] \subseteq posted
Finishes == \A b \in Batches :
 /\ Done(b) => Settled(b)
 /\ ~Settled(b) => Posts(b) \cup Reverses(b) \cup Frees(b) # {}
WaitsForTheLast == ~hurried
AsClosed == ~partly
DraftEnds ==
 /\ got \subseteq (IF Rule = "LateJoins" THEN got ELSE aim)
 /\ aim # {} => leaving \/ Missing # {} \/ Sealable \/ Droppable
Proven == \A p \in posted : Times(p) > 0
NotToARefusedAccount == \A b \in Open : to[b] = 0 \/ to[b] \notin refusedAt
ToTheAccountOfNow == ~strayed
HoldStands == ~crossed
NoOtherPaidBesideAHold == ~(held = 1 /\ state[1] = "refused" /\ state[2] = "moved")
NoCarriedPaid == ~(\E a, b \in Batches :
 a < b /\ state[a] = "refused" /\ state[b] = "moved" /\ items[a] \cap items[b] # {})
NoUngrantedPaid == ~(\E a, b \in Batches :
 a < b /\ state[a] = "refused" /\ to[a] = 0 /\ state[b] = "moved" /\ items[a] \cap items[b] # {})
NoDraftDropped == ~leaving
NoLateRecordPaid == ~(state[1] = "moved" /\ state[2] = "moved")
NoPaidAfterLoss == ~(stranded /\ state[1] = "moved")
NoReturnBeforeItsPayments == ~(\E b \in returned : posted \cap items[b] = {} /\ held = b)
NoNextAfterReturn == ~(1 \in returned /\ state[2] = "moved")
=============================================================================
