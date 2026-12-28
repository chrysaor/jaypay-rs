---------------------------- MODULE PayoutBatch ----------------------------
EXTENDS Naturals, FiniteSets
CONSTANT Rule
VARIABLES recorded, items, state, account, to, refusedAt, flight, moves, fenced,
          returned, posted, oldMoved, view, told, stranded, held, crossed
vars == <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
          returned, posted, oldMoved, view, told, stranded, held, crossed>>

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
 /\ oldMoved = FALSE /\ view = [i \in Instances |-> {}] /\ told = {} /\ stranded = FALSE
 /\ held = 0 /\ crossed = FALSE

Open == {b \in Batches : state[b] = "open"}
Used == {b \in Batches : state[b] # "none"}
Holding == {b \in Batches : state[b] \in {"open", "moved"}
                            /\ ~(Rule = "Returned" /\ b \in returned)}
Taken == IF Rule = "Caller" THEN told ELSE UNION {items[b] : b \in Holding}
Eligible == recorded \cup (IF Rule = "AnyRecord" THEN {Old} ELSE {})
Free == Eligible \ Taken
NoneHeld == held = 0 \/ Rule = "HoldIgnored"
MayMake ==
 /\ NoneHeld
 /\ Free # {} /\ Used # Batches
 /\ Open = {} \/ Rule = "Beside"
 /\ account \notin refusedAt \/ Rule = "SameAccount"
Made(chosen) ==
 LET b == Cardinality(Used) + 1
 IN items' = [items EXCEPT ![b] = chosen] /\ state' = [state EXCEPT ![b] = "open"]

Record(p) ==
 /\ p \notin recorded /\ recorded' = recorded \cup {p}
 /\ UNCHANGED <<items, state, account, to, refusedAt, flight, moves, fenced, returned,
                posted, oldMoved, view, told, stranded, held>>
OldLands ==
 /\ ~oldMoved /\ oldMoved' = TRUE
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, view, told, stranded, held>>
Make ==
 /\ Rule # "Unlocked" /\ MayMake /\ Made(Free)
 /\ UNCHANGED <<recorded, account, to, refusedAt, flight, moves, fenced, returned,
                posted, oldMoved, view, told, stranded, held>>
Read(i) ==
 /\ Rule = "Unlocked" /\ MayMake /\ view[i] = {} /\ view' = [view EXCEPT ![i] = Free]
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, oldMoved, told, stranded, held>>
Write(i) ==
 /\ view[i] # {} /\ Used # Batches /\ Made(view[i])
 /\ view' = [view EXCEPT ![i] = {}]
 /\ UNCHANGED <<recorded, account, to, refusedAt, flight, moves, fenced, returned,
                posted, oldMoved, told, stranded, held>>
Tell(b) ==
 /\ Rule = "Caller" /\ b \in Used /\ ~(items[b] \subseteq told)
 /\ told' = told \cup items[b]
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, oldMoved, view, stranded, held>>
Register ==
 /\ account = 1 /\ account' = 2
 /\ UNCHANGED <<recorded, items, state, to, refusedAt, flight, moves, fenced, returned,
                posted, oldMoved, view, told, stranded, held>>
Grant(i, b) ==
 /\ NoneHeld /\ state[b] = "open" /\ <<i, b>> \notin flight /\ flight' = flight \cup {<<i, b>>}
 /\ to' = [to EXCEPT ![b] = IF @ = 0 THEN account ELSE @]
 /\ UNCHANGED <<recorded, items, state, account, refusedAt, moves, fenced, returned,
                posted, oldMoved, view, told, stranded, held>>
Drop(i, b) ==
 /\ <<i, b>> \in flight /\ flight' = flight \ {<<i, b>>}
 /\ stranded' = (stranded \/ (flight = {<<i, b>>} /\ moves[b] = 0 /\ b \notin fenced))
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, moves, fenced, returned,
                posted, oldMoved, view, told, held>>
Send(i, b) ==
 /\ <<i, b>> \in flight /\ flight' = flight \ {<<i, b>>}
 /\ moves' = IF (b \notin fenced \/ Rule = "Reversed") /\ (moves[b] = 0 \/ (Rule = "Unchecked" /\ moves[b] = 1))
             THEN [moves EXCEPT ![b] = @ + 1] ELSE moves
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, fenced, returned, posted,
                oldMoved, view, told, stranded, held>>
Refuse(i, b) ==
 /\ <<i, b>> \in flight /\ moves[b] = 0 /\ b \notin fenced
 /\ flight' = flight \ {<<i, b>>} /\ fenced' = fenced \cup {b}
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, moves, returned, posted,
                oldMoved, view, told, stranded, held>>
Closable(b) ==
 \/ b \in fenced
 \/ Rule = "Absence" /\ to[b] # 0 /\ moves[b] = 0
 \/ Rule = "Timeout" /\ to[b] # 0
Close(b, ofTheAccount) ==
 /\ held # b /\ state[b] = "open" /\ Closable(b) /\ state' = [state EXCEPT ![b] = "refused"]
 /\ refusedAt' = IF ofTheAccount THEN refusedAt \cup {to[b]} ELSE refusedAt
 /\ UNCHANGED <<recorded, items, account, to, flight, moves, fenced, returned, posted,
                oldMoved, view, told, stranded, held>>
Confirm(b) ==
 /\ held # b /\ state[b] = "open" /\ moves[b] > 0 /\ state' = [state EXCEPT ![b] = "moved"]
 /\ IF Rule = "Piecemeal" THEN \E p \in items[b] : posted' = posted \cup {p}
                          ELSE posted' = posted \cup items[b]
 /\ UNCHANGED <<recorded, items, account, to, refusedAt, flight, moves, fenced, returned,
                oldMoved, view, told, stranded, held>>
Return(b) ==
 /\ held # b /\ state[b] = "moved" /\ b \notin returned /\ returned' = returned \cup {b}
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                posted, oldMoved, view, told, stranded, held>>
Hold(b) ==
 /\ held = 0 /\ b \in Used /\ held' = b
 /\ UNCHANGED <<recorded, items, state, account, to, refusedAt, flight, moves, fenced,
                returned, posted, oldMoved, view, told, stranded>>
Step ==
 \/ OldLands \/ Make \/ Register
 \/ \E p \in New : Record(p)
 \/ \E i \in Instances : Read(i) \/ Write(i)
 \/ \E b \in Batches :
      \/ Tell(b) \/ Confirm(b) \/ Return(b) \/ Hold(b)
      \/ \E cause \in BOOLEAN : Close(b, cause)
      \/ \E i \in Instances : Grant(i, b) \/ Drop(i, b) \/ Send(i, b) \/ Refuse(i, b)
Crosses ==
 /\ held # 0
 /\ \/ Used' # Used \/ ~(flight' \subseteq flight)
    \/ state'[held] # state[held] \/ (held \in returned') # (held \in returned)
Next == Step /\ crossed' = (crossed \/ Crosses)
Spec == Init /\ [][Next]_vars

Times(p) ==
 Cardinality(UNION {{<<b, n>> : n \in 1..moves[b]} : b \in {c \in Batches : p \in items[c]}})
 + (IF p = Old /\ oldMoved THEN 1 ELSE 0)
AtMostOnce == \A p \in Payments : Times(p) <= 1
OneOpen == Cardinality(Open) <= 1
Whole == \A b \in Batches :
 /\ state[b] = "moved" => items[b] \subseteq posted
 /\ state[b] = "open" => items[b] \cap posted = {}
Proven == \A p \in posted : Times(p) > 0
NotToARefusedAccount == \A b \in Open : to[b] = 0 \/ to[b] \notin refusedAt
HoldStands == ~crossed
NoOtherPaidBesideAHold == ~(held = 1 /\ state[1] = "refused" /\ state[2] = "moved")
NoCarriedPaid == ~(\E a, b \in Batches :
 a < b /\ state[a] = "refused" /\ state[b] = "moved" /\ items[a] \cap items[b] # {})
NoLateRecordPaid == ~(state[1] = "moved" /\ state[2] = "moved")
NoPaidAfterLoss == ~(stranded /\ state[1] = "moved")
NoNextAfterReturn == ~(1 \in returned /\ state[2] = "moved")
=============================================================================
