----------------------------- MODULE RefundLine -----------------------------
EXTENDS Naturals
CONSTANTS Line, Guard
VARIABLES quote, made, omits, sent, posted, accepted, attempt, stale,
          refund, hint, seen, line, fact, payLine
vars == <<quote,made,omits,sent,posted,accepted,attempt,stale,refund,hint,seen,line,fact,payLine>>
Init ==
 /\ quote = 0 /\ made = 0 /\ omits = [g \in 1..2 |-> TRUE] /\ sent = {}
 /\ posted = 0 /\ accepted = 0 /\ attempt = FALSE /\ stale = {}
 /\ refund = "none" /\ hint = FALSE /\ seen = "none" /\ line = "none"
 /\ fact = FALSE /\ payLine = "none"
Quote ==
 /\ quote = 0 /\ made < 2 /\ refund # "asked"
 /\ made' = made + 1 /\ quote' = made + 1
 /\ omits' = [omits EXCEPT ![made + 1] = (payLine # "before")]
 /\ UNCHANGED <<sent,posted,accepted,attempt,stale,refund,hint,seen,line,fact,payLine>>
Send ==
 /\ quote # 0 /\ sent' = sent \cup {quote}
 /\ UNCHANGED <<quote,made,omits,posted,accepted,attempt,stale,refund,hint,seen,line,fact,payLine>>
Post(g) ==
 /\ g \in sent /\ posted = 0
 /\ IF line = "before" /\ omits[g]
    THEN stale' = stale \cup {g} /\ UNCHANGED posted
    ELSE posted' = g /\ UNCHANGED stale
 /\ UNCHANGED <<quote,made,omits,sent,accepted,attempt,refund,hint,seen,line,fact,payLine>>
Accept ==
 /\ posted # 0 /\ posted = quote /\ accepted' = posted
 /\ UNCHANGED <<quote,made,omits,sent,posted,attempt,stale,refund,hint,seen,line,fact,payLine>>
Attempt ==
 /\ accepted # 0 /\ attempt' = TRUE
 /\ UNCHANGED <<quote,made,omits,sent,posted,accepted,stale,refund,hint,seen,line,fact,payLine>>
Stale(g) ==
 /\ g \in stale
 /\ quote' = IF Guard = "Generation"
             THEN (IF g = quote /\ accepted # g THEN 0 ELSE quote)
             ELSE (IF attempt THEN quote ELSE 0)
 /\ UNCHANGED <<made,omits,sent,posted,accepted,attempt,stale,refund,hint,seen,line,fact,payLine>>
Ask ==
 /\ refund = "none" /\ refund' = "asked" /\ hint' = (quote # 0)
 /\ UNCHANGED <<quote,made,omits,sent,posted,accepted,attempt,stale,seen,line,fact,payLine>>
Read ==
 /\ Line = "Unlocked" /\ refund = "asked" /\ line = "none" /\ seen = "none"
 /\ seen' = IF posted # 0 THEN "after" ELSE "before"
 /\ UNCHANGED <<quote,made,omits,sent,posted,accepted,attempt,stale,refund,hint,line,fact,payLine>>
Record ==
 /\ refund = "asked" /\ line = "none"
 /\ CASE Line = "Locked" -> line' = IF posted # 0 THEN "after" ELSE "before"
      [] Line = "Hint" -> line' = IF hint THEN "after" ELSE "before"
      [] OTHER -> seen # "none" /\ line' = seen
 /\ fact' = (posted # 0)
 /\ UNCHANGED <<quote,made,omits,sent,posted,accepted,attempt,stale,refund,hint,seen,payLine>>
Conclude ==
 /\ refund = "asked" /\ line # "none"
 /\ refund' = "done" /\ payLine' = line
 /\ quote' = IF line = "before" /\ accepted = 0 /\ ~attempt THEN 0 ELSE quote
 /\ UNCHANGED <<made,omits,sent,posted,accepted,attempt,stale,hint,seen,line,fact>>
Next == Quote \/ Send \/ Accept \/ Attempt \/ Ask \/ Read \/ Record \/ Conclude
        \/ (\E g \in 1..2 : Post(g) \/ Stale(g))
Spec == Init /\ [][Next]_vars
LineIsTheFact == line # "none" => ((line = "after") = fact)
Balanced == posted # 0 => (omits[posted] = (line # "before"))
QuoteSurvives == posted # 0 => quote = posted
PaymentAgrees == payLine # "none" => payLine = line
NoReplacementPosted == posted # 2
NoRefundBeforeThePayout == ~(line = "before" /\ posted = 2)
=============================================================================
