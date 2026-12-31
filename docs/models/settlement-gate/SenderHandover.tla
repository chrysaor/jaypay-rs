--------------------------- MODULE SenderHandover ---------------------------
EXTENDS Naturals
CONSTANT Rule
VARIABLES stop, ledgerClosed, bankClosed, closedOpenly, tried, permit, record, wire, bank,
          hand, early, blind, ledgerBatch, attempt, batchBank, paid, saved, restored
vars == <<stop, ledgerClosed, bankClosed, closedOpenly, tried, permit, record, wire, bank,
          hand, early, blind, ledgerBatch, attempt, batchBank, paid, saved, restored>>
closure == <<ledgerClosed, bankClosed, closedOpenly>>
oldSender == <<tried, permit, record, wire, bank>>
handover == <<hand, early, blind>>
batch == <<ledgerBatch, attempt, batchBank>>
Snapshot == [record |-> record, attempt |-> attempt, bank |-> bank, batchBank |-> batchBank]
Init ==
 /\ stop = FALSE /\ ledgerClosed = FALSE /\ bankClosed = FALSE /\ closedOpenly = FALSE
 /\ tried = FALSE /\ permit = FALSE /\ record = "None" /\ wire = FALSE /\ bank = "None"
 /\ hand = "None" /\ early = FALSE /\ blind = FALSE
 /\ ledgerBatch = "None" /\ attempt = "None" /\ batchBank = "None"
 /\ paid = 0 /\ saved = Snapshot /\ restored = FALSE
Stop == ~stop /\ stop' = TRUE /\ UNCHANGED <<closure, oldSender, handover, batch, paid, saved, restored>>
Lift == stop /\ stop' = FALSE /\ UNCHANGED <<closure, oldSender, handover, batch, paid, saved, restored>>
CloseLedger ==
 /\ ~ledgerClosed /\ (stop \/ Rule = "WithoutTheStop")
 /\ ledgerClosed' = TRUE /\ closedOpenly' = ~stop
 /\ UNCHANGED <<stop, bankClosed, oldSender, handover, batch, paid, saved, restored>>
CloseBank ==
 /\ ~bankClosed /\ (ledgerClosed \/ Rule = "BankFirst")
 /\ bankClosed' = TRUE
 /\ UNCHANGED <<stop, ledgerClosed, closedOpenly, oldSender, handover, batch, paid, saved, restored>>
Permit ==
 /\ ~stop /\ ~permit /\ record = "None" /\ ledgerBatch = "None"
 /\ (hand = "None" \/ Rule = "SendBesideAHandover")
 /\ permit' = TRUE /\ tried' = TRUE
 /\ UNCHANGED <<stop, closure, record, wire, bank, handover, batch, paid, saved, restored>>
Book ==
 /\ permit /\ permit' = FALSE
 /\ IF ~bankClosed /\ record = "None"
       THEN record' = "Pending" /\ wire' = TRUE
       ELSE UNCHANGED <<record, wire>>
 /\ UNCHANGED <<stop, closure, tried, bank, handover, batch, paid, saved, restored>>
Deliver ==
 /\ wire /\ wire' = FALSE
 /\ bank' = IF bank = "None" THEN "Received" ELSE bank
 /\ paid' = IF bank = "Moved" /\ Rule = "BankTakesAKeyTwice" THEN paid + 1 ELSE paid
 /\ UNCHANGED <<stop, closure, tried, permit, record, handover, batch, saved, restored>>
BankMoves ==
 /\ bank = "Received" /\ bank' = "Moved" /\ paid' = paid + 1
 /\ UNCHANGED <<stop, closure, tried, permit, record, wire, handover, batch, saved, restored>>
BankRefuses ==
 /\ bank = "Received" /\ bank' = "Refused"
 /\ UNCHANGED <<stop, closure, tried, permit, record, wire, handover, batch, paid, saved, restored>>
Answer ==
 /\ record = "Pending" /\ ~wire /\ bank \in {"Moved", "Refused"}
 /\ record' = IF bank = "Moved" THEN "Moved" ELSE "Failed"
 /\ UNCHANGED <<stop, closure, tried, permit, wire, bank, handover, batch, paid, saved, restored>>
Ask ==
 /\ hand = "None" /\ ledgerBatch = "None" /\ hand' = "Asked"
 /\ UNCHANGED <<stop, closure, oldSender, early, blind, batch, paid, saved, restored>>
RecordSaysNotSent == Rule = "BankOnly" \/ record \in {"None", "Failed"}
BankSaysNotSent == Rule = "RecordOnly" \/ bank \in {"None", "Refused"}
ProvedNotSent == (bankClosed \/ Rule = "ProofWhileOpen") /\ RecordSaysNotSent /\ BankSaysNotSent
ProvedMoved == record = "Moved" /\ bank = "Moved"
Unknown == record = "Pending" \/ wire \/ bank \in {"Received", "Moved"}
HandOver ==
 /\ hand = "Asked" /\ tried /\ ProvedNotSent /\ ledgerClosed /\ stop
 /\ hand' = "HandedOver" /\ early' = ~bankClosed /\ blind' = Unknown
 /\ UNCHANGED <<stop, closure, oldSender, batch, paid, saved, restored>>
Raise ==
 /\ hand = "Asked" /\ ~tried /\ ledgerClosed /\ stop
 /\ hand' = "Raised"
 /\ UNCHANGED <<stop, closure, oldSender, early, blind, batch, paid, saved, restored>>
Refuse ==
 /\ hand = "Asked" /\ ProvedMoved /\ hand' = "Refused"
 /\ UNCHANGED <<stop, closure, oldSender, early, blind, batch, paid, saved, restored>>
MakeBatch ==
 /\ ~stop /\ hand \in {"HandedOver", "Raised"} /\ ledgerBatch = "None"
 /\ ledgerBatch' = "Open"
 /\ UNCHANGED <<stop, closure, oldSender, handover, attempt, batchBank, paid, saved, restored>>
SendBatch ==
 /\ ~stop /\ ledgerBatch = "Open" /\ attempt = "None"
 /\ attempt' = "Moved" /\ batchBank' = "Moved"
 /\ paid' = IF batchBank = "Moved" THEN paid ELSE paid + 1
 /\ UNCHANGED <<stop, closure, oldSender, handover, ledgerBatch, saved, restored>>
BookBatch ==
 /\ ledgerBatch = "Open" /\ attempt = "Moved" /\ ledgerBatch' = "Moved"
 /\ UNCHANGED <<stop, closure, oldSender, handover, attempt, batchBank, paid, saved, restored>>
Backup ==
 /\ ~bankClosed /\ ~restored /\ saved # Snapshot /\ saved' = Snapshot
 /\ UNCHANGED <<stop, closure, oldSender, handover, batch, paid, restored>>
Restore ==
 /\ ~restored /\ ~permit /\ ~wire
 /\ restored' = TRUE /\ bankClosed' = FALSE
 /\ record' = saved.record /\ attempt' = saved.attempt
 /\ bank' = IF Rule = "BankGoesBack" THEN saved.bank ELSE bank
 /\ batchBank' = IF Rule = "BankGoesBack" THEN saved.batchBank ELSE batchBank
 /\ UNCHANGED <<stop, ledgerClosed, closedOpenly, tried, permit, wire, handover, ledgerBatch, paid, saved>>
Next == Stop \/ Lift \/ CloseLedger \/ CloseBank \/ Permit \/ Book \/ Deliver \/ BankMoves
        \/ BankRefuses \/ Answer \/ Ask \/ HandOver \/ Raise \/ Refuse \/ MakeBatch
        \/ SendBatch \/ BookBatch \/ Backup \/ Restore
Spec == Init /\ [][Next]_vars
PaidOnce == paid <= 1
MovedStaysOut == ledgerBatch # "None" => ~wire /\ bank \in {"None", "Refused"}
NotBeforeTheClosure == ~early
UnknownWaits == ~blind
RefusedOnlyWhenMoved == hand = "Refused" => bank = "Moved"
LedgerClosedUnderTheStop == ~closedOpenly
BankAfterLedger == bankClosed => ledgerClosed
NoHandover == hand # "HandedOver"
NoRaise == hand # "Raised"
NoRefusal == hand # "Refused"
NoBatchPaid == ledgerBatch # "Moved"
NoBatchPaidAfterARestore == ~(restored /\ hand = "HandedOver" /\ ledgerBatch = "Moved")
NoOldPayoutAfterARestore == ~(restored /\ ~bankClosed /\ ledgerClosed /\ record = "Moved" /\ paid = 1)
NoWaitForALostRecord == ~(restored /\ bankClosed /\ hand = "Asked" /\ record = "None" /\ bank = "Moved")
=============================================================================
