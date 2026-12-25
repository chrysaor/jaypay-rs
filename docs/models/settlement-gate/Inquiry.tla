-------------------------- MODULE Inquiry --------------------------
EXTENDS Naturals, Sequences
CONSTANT Rule
VARIABLES replies, history, held
vars == <<replies, history, held>>
Init == replies = <<>> /\ history = <<>> /\ held = TRUE
Observe(answer) ==
 /\ Len(replies) < 2
 /\ replies' = Append(replies, answer)
 /\ history' = IF Rule = "Replace" THEN <<answer>> ELSE Append(history, answer)
 /\ held' = (held /\ ~(Rule = "Trust" /\ answer = "cancelled"))
Next == (\E a \in {"missing", "cancelled", "moved"} : Observe(a)) \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
AllAnswers == replies = history
NoRelease == held
NoConflict == history # <<"cancelled", "moved">>
====================================================================
