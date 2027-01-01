use super::{
    CustomerPayment, PaymentStatus, Price, debit_request_id, payout_progress::PayoutProgress,
};

pub const CURRENCY: &str = "KRW";
pub const LONGEST_LEDGER_EVIDENCE: usize = 4_000;

pub fn cut(evidence: String) -> String {
    match evidence.char_indices().nth(LONGEST_LEDGER_EVIDENCE) {
        Some((end, _)) => evidence[..end].to_owned(),
        None => evidence,
    }
}

pub fn payment_of(entry_key: &str) -> Option<i64> {
    entry_key
        .strip_prefix("payment-")?
        .strip_suffix("-decrease")?
        .parse()
        .ok()
        .filter(|id| *id > 0 && debit_request_id(*id) == entry_key)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Debit {
    payer: String,
    merchant: String,
    price: Price,
    fee: i64,
    currency: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotDebited {
    pub payer: String,
    pub price: Price,
    pub currency: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub reason: String,
    pub shown: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    Nothing,
    Debited(Debit),
    Failed(NotDebited),
    Voided(NotDebited),
    Disagrees(Evidence),
}

#[derive(Clone, Debug)]
pub struct PaymentSeen {
    pub id: i64,
    pub status: PaymentStatus,
    pub debit: Debit,
    pub refunded: i64,
    pub payout: PayoutProgress,
}

impl PartialEq for PaymentSeen {
    fn eq(&self, other: &Self) -> bool {
        let to_the_ledger =
            |seen: &Self| (seen.id, seen.status, seen.payout.as_the_ledger_can_tell());
        to_the_ledger(self) == to_the_ledger(other) && self.debit == other.debit
    }
}

impl Eq for PaymentSeen {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    PaymentWithoutADebit,
    DebitOfAFailedPayment,
    DebitDiffers,
    DebitWithoutAPayment,
    LedgerEvidenceBroken,
    RefundWithoutAnEntry,
    EntryOfARefundNotMade,
    RefundDiffers,
    RefundEntryWithoutARefund,
    RefundsOverThePayment,
    RefundEvidenceBroken,
    PayoutWithoutAnEntry,
    EntryOfAPayoutNotMade,
    PayoutDiffers,
}

impl Finding {
    pub const OF_A_PAYOUT: [Self; 3] = [
        Self::PayoutWithoutAnEntry,
        Self::EntryOfAPayoutNotMade,
        Self::PayoutDiffers,
    ];

    pub const ALL: [Self; 14] = [
        Self::PaymentWithoutADebit,
        Self::DebitOfAFailedPayment,
        Self::DebitDiffers,
        Self::DebitWithoutAPayment,
        Self::LedgerEvidenceBroken,
        Self::RefundWithoutAnEntry,
        Self::EntryOfARefundNotMade,
        Self::RefundDiffers,
        Self::RefundEntryWithoutARefund,
        Self::RefundsOverThePayment,
        Self::RefundEvidenceBroken,
        Self::PayoutWithoutAnEntry,
        Self::EntryOfAPayoutNotMade,
        Self::PayoutDiffers,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::PaymentWithoutADebit => "PAYMENT_WITHOUT_A_DEBIT",
            Self::DebitOfAFailedPayment => "DEBIT_OF_A_FAILED_PAYMENT",
            Self::DebitDiffers => "DEBIT_DIFFERS",
            Self::DebitWithoutAPayment => "DEBIT_WITHOUT_A_PAYMENT",
            Self::LedgerEvidenceBroken => "LEDGER_EVIDENCE_BROKEN",
            Self::RefundWithoutAnEntry => "REFUND_WITHOUT_AN_ENTRY",
            Self::EntryOfARefundNotMade => "ENTRY_OF_A_REFUND_NOT_MADE",
            Self::RefundDiffers => "REFUND_DIFFERS",
            Self::RefundEntryWithoutARefund => "REFUND_ENTRY_WITHOUT_A_REFUND",
            Self::RefundsOverThePayment => "REFUNDS_OVER_THE_PAYMENT",
            Self::RefundEvidenceBroken => "REFUND_EVIDENCE_BROKEN",
            Self::PayoutWithoutAnEntry => "PAYOUT_WITHOUT_AN_ENTRY",
            Self::EntryOfAPayoutNotMade => "ENTRY_OF_A_PAYOUT_NOT_MADE",
            Self::PayoutDiffers => "PAYOUT_DIFFERS",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub finding: Finding,
    pub payment_service: String,
    pub ledger: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Deferred,
    Open,
    Agrees,
    Differs(Found),
}

impl Debit {
    pub fn new(
        payer: String,
        merchant: String,
        price: Price,
        fee: i64,
        currency: String,
    ) -> Option<Self> {
        let names_both = !payer.is_empty() && !merchant.is_empty();
        (names_both && (0..=price.amount()).contains(&fee)).then_some(Self {
            payer,
            merchant,
            price,
            fee,
            currency,
        })
    }

    pub fn merchant(&self) -> &str {
        &self.merchant
    }

    fn evidence(&self) -> String {
        format!(
            "payer {}, merchant {}, price {}, fee {}, currency {}",
            self.payer,
            self.merchant,
            self.price.amount(),
            self.fee,
            self.currency
        )
    }
}

impl NotDebited {
    fn evidence(&self) -> String {
        format!(
            "payer {}, price {}, currency {}",
            self.payer,
            self.price.amount(),
            self.currency
        )
    }
}

impl Kept {
    pub fn evidence(&self) -> String {
        let shown = match self {
            Self::Nothing => "NOTHING".to_owned(),
            Self::Debited(debit) => format!("DEBITED, {}", debit.evidence()),
            Self::Failed(asked) => format!("FAILED, {}", asked.evidence()),
            Self::Voided(asked) => format!("VOIDED, {}", asked.evidence()),
            Self::Disagrees(Evidence { reason, shown }) => {
                format!("DISAGREES, {reason}, {shown}")
            }
        };
        cut(shown)
    }
}

impl PaymentSeen {
    pub fn evidence(&self) -> String {
        format!("{}, {}", self.status.as_str(), self.debit.evidence())
    }

    fn against(&self, kept: &Kept) -> Result<Verdict, Finding> {
        use CustomerPayment::{Failed, Received, Requested};
        match (self.status.customer_payment(), kept) {
            (_, Kept::Disagrees(_)) => Err(Finding::LedgerEvidenceBroken),
            (Requested, _) => Ok(Verdict::Open),
            (Received, Kept::Debited(debit)) if *debit == self.debit => Ok(Verdict::Agrees),
            (Received, Kept::Debited(_)) => Err(Finding::DebitDiffers),
            (Received, Kept::Nothing | Kept::Failed(_) | Kept::Voided(_)) => {
                Err(Finding::PaymentWithoutADebit)
            }
            (Failed, Kept::Debited(_)) => Err(Finding::DebitOfAFailedPayment),
            (Failed, Kept::Nothing | Kept::Failed(_) | Kept::Voided(_)) => Ok(Verdict::Agrees),
        }
    }
}

fn without_a_payment(kept: &Kept) -> Result<Verdict, Finding> {
    match kept {
        Kept::Debited(_) | Kept::Disagrees(_) => Err(Finding::DebitWithoutAPayment),
        Kept::Nothing | Kept::Failed(_) | Kept::Voided(_) => Ok(Verdict::Agrees),
    }
}

pub fn judge(before: Option<&PaymentSeen>, kept: &Kept, after: Option<&PaymentSeen>) -> Verdict {
    if before != after {
        return Verdict::Deferred;
    }
    before
        .map_or_else(|| without_a_payment(kept), |payment| payment.against(kept))
        .unwrap_or_else(|finding| {
            Verdict::Differs(Found {
                finding,
                payment_service: before
                    .map_or_else(|| "no payment".to_owned(), PaymentSeen::evidence),
                ledger: kept.evidence(),
            })
        })
}

#[cfg(test)]
mod tests;
