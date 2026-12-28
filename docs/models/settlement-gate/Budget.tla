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
Amount(items) == Cardinality(UNION {{<<i,k>> : k \in 1..Price[i]} : i \in items})
RoundCap == IF Profile = "Zero" THEN 0 ELSE 3
OpenCap == CASE Profile = "Zero" -> 0 [] Profile = "Unresolved" -> 2 [] OTHER -> 3
Maximum(merchant) ==
 CASE Profile = "Zero" -> 0
   [] Profile = "Own" /\ merchant = "B" -> 1
   [] OTHER -> 2

Within(items, cap) == \A scope \in Currencies : Amount(items \cap scope) <= cap
Granted == {i \in Ids : grantedAt[i] # 0}
Current == {i \in Ids : grantedAt[i] = round}
RoundBound == Within(Current, RoundCap)
OpenBound == Within(Granted \ resolved, OpenCap)
MaximumBound == \A i \in Granted : Price[i] <= Maximum(Merchant[i])
Accurate == spent = Current /\ held = (Granted \ resolved)
OneCharge == charges = Cardinality(Granted)
NoGrant == Granted = {}
NoPeerRetry == ~peerRetry
NoProgress == ~(grantedAt[1] = 1 /\ 1 \in resolved /\ grantedAt[3] = 2)
NoIndependentCurrency == ~({1,4} \subseteq held)

Init ==
 /\ round = 1 /\ grantedAt = [i \in Ids |-> 0] /\ replica = [i \in Ids |-> 0]
 /\ spent = {} /\ held = {} /\ resolved = {} /\ charges = 0 /\ peerRetry = FALSE

Room(used, i, r, cap) ==
 LET visible == IF Rule = "Local" THEN {j \in used : replica[j] = r} ELSE used
 IN Within(visible \cup {i}, cap)
Grant(i,r) ==
 /\ grantedAt[i] = 0
 /\ Rule = "IgnoreMaximum" \/ Price[i] <= Maximum(Merchant[i])
 /\ Rule = "IgnoreRound" \/ Room(spent, i, r, RoundCap)
 /\ Rule = "IgnoreUnresolved" \/ Room(held, i, r, OpenCap)
 /\ grantedAt' = [grantedAt EXCEPT ![i] = round]
 /\ replica' = [replica EXCEPT ![i] = r]
 /\ spent' = spent \cup {i} /\ held' = held \cup {i} /\ charges' = charges + 1
 /\ UNCHANGED <<round, resolved, peerRetry>>
Regrant(i,r) ==
 /\ i \in held /\ charges <= Cardinality(Ids)
 /\ peerRetry' = (peerRetry \/ replica[i] # r)
 /\ charges' = IF Rule = "ChargeOnRegrant" THEN charges + 1 ELSE charges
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
 \/ \E i \in Ids : Resolve(i) \/ Timeout(i) \/ (\E r \in Replicas : Grant(i,r) \/ Regrant(i,r))
Spec == Init /\ [][Next]_vars
=============================================================================
