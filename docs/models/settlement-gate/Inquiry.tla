-------------------------- MODULE Inquiry --------------------------
EXTENDS Naturals, Sequences
CONSTANT Rule
VARIABLES replies, history, held
vars == <<replies, history, held>>
Init == replies = <<>> /\ history = <<>> /\ held = TRUE
Observe(answer) ==
 /\ Len(replies) < 2
 /\ replies' = Append(replies, answer)
 /\ history' = IF Rule = "Replace" THEN <<answer>>
              ELSE IF history # <<>> /\ history[Len(history)] = answer THEN history
              ELSE Append(history, answer)
 /\ held' = (held /\ ~(Rule = "Trust" /\ answer = "cancelled"))
Next == (\E a \in {"missing", "cancelled", "moved"} : Observe(a)) \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
RECURSIVE Changes(_)
Changes(s) == IF Len(s) < 2 THEN s
              ELSE IF s[1] = s[2] THEN Changes(Tail(s))
              ELSE <<s[1]>> \o Changes(Tail(s))
EveryChange == history = Changes(replies)
NoRelease == held
NoConflict == history # <<"cancelled", "moved">>
====================================================================
