------------------------------ MODULE Budget ------------------------------
EXTENDS Naturals, FiniteSets
CONSTANTS Rule, Profile
VARIABLES round, grantedAt, replica, spent, held, resolved, charges, peerRetry
vars == <<round, grantedAt, replica, spent, held, resolved, charges, peerRetry>>

Ids == 1..4
Replicas == 1..2
Merchant == <<"A","A","B","A">>
Currency == <<"X","X","X","Y">>
Price == <<2,1,2,2>>
Currencies == {{i \in Ids : Currency[i] = c} : c \in {"X","Y"}}
Merchants == {{i \in scope : Merchant[i] = m} : scope \in Currencies, m \in {"A","B"}}
Amount(items) == Cardinality(UNION {{<<i,k>> : k \in 1..Price[i]} : i \in items})
CountCap(merchant) ==
 CASE Profile = "Zero" -> 0
   [] Profile = "Count" /\ ~merchant -> 1
   [] Profile = "MerchantCount" /\ merchant -> 1
   [] OTHER -> 2
AmountCap(merchant) ==
 CASE Profile = "Zero" -> 0
   [] merchant /\ Profile # "MerchantCount" -> 2
   [] OTHER -> 3

Fits(items, merchant) ==
 /\ Cardinality(items) <= CountCap(merchant)
 /\ Amount(items) <= AmountCap(merchant)
Bound(items) ==
 /\ \A scope \in Currencies : Fits(items \cap scope, FALSE)
 /\ \A scope \in Merchants : Fits(items \cap scope, TRUE)
Granted == {i \in Ids : grantedAt[i] # 0}
Current == {i \in Ids : grantedAt[i] = round}
RoundBound == Bound(Current)
OpenBound == Bound(Granted \ resolved)
Accurate == spent = Current /\ held = (Granted \ resolved)
OneCharge == charges = Cardinality(Granted)
NoGrant == Granted = {}
NoPeerRetry == ~peerRetry
NoProgress == ~(grantedAt[1] = 1 /\ 1 \in resolved /\ grantedAt[3] = 2)
NoIndependentCurrency == ~({1,4} \subseteq held)

Init ==
 /\ round = 1 /\ grantedAt = [i \in Ids |-> 0] /\ replica = [i \in Ids |-> 0]
 /\ spent = {} /\ held = {} /\ resolved = {} /\ charges = 0 /\ peerRetry = FALSE

Allows(items, merchant) ==
 /\ Rule = "IgnoreCount" \/ Cardinality(items) <= CountCap(merchant)
 /\ Amount(items) <= AmountCap(merchant)
Room(used, i, r) ==
 LET visible == IF Rule = "Local" THEN {j \in used : replica[j] = r} ELSE used
     proposed == visible \cup {i}
 IN /\ \A scope \in Currencies : Allows(proposed \cap scope, FALSE)
    /\ Rule = "IgnoreMerchant" \/ \A scope \in Merchants : Allows((used \cup {i}) \cap scope, TRUE)
Grant(i,r) ==
 /\ grantedAt[i] = 0 /\ Room(spent,i,r) /\ Room(held,i,r)
 /\ grantedAt' = [grantedAt EXCEPT ![i] = round]
 /\ replica' = [replica EXCEPT ![i] = r]
 /\ spent' = spent \cup {i} /\ held' = held \cup {i} /\ charges' = charges + 1
 /\ UNCHANGED <<round, resolved, peerRetry>>
Retry(i,r) ==
 /\ i \in Granted /\ charges <= Cardinality(Ids)
 /\ peerRetry' = (peerRetry \/ replica[i] # r)
 /\ charges' = IF Rule = "Recharge" /\ replica[i] # r THEN charges + 1 ELSE charges
 /\ UNCHANGED <<round, grantedAt, replica, spent, held, resolved>>
Verify ==
 /\ round = 1 /\ round' = 2 /\ spent' = {}
 /\ UNCHANGED <<grantedAt, replica, held, resolved, charges, peerRetry>>
Resolve(i) ==
 /\ i \in held /\ resolved' = resolved \cup {i} /\ held' = held \ {i}
 /\ spent' = IF Rule = "Refund" THEN spent \ {i} ELSE spent
 /\ UNCHANGED <<round, grantedAt, replica, charges, peerRetry>>
Timeout(i) ==
 /\ i \in held /\ held' = IF Rule = "Expire" THEN held \ {i} ELSE held
 /\ UNCHANGED <<round, grantedAt, replica, spent, resolved, charges, peerRetry>>
Next ==
 \/ Verify
 \/ \E i \in Ids : Resolve(i) \/ Timeout(i) \/ (\E r \in Replicas : Grant(i,r) \/ Retry(i,r))
Spec == Init /\ [][Next]_vars
=============================================================================
