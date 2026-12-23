use super::{
    Price, RefundStatus, debit_request_id,
    ledger_check::{Evidence, Finding, Found, cut},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RefundNamed {
    pub payment_id: i64,
    pub refund_id: i64,
}

pub const LARGEST_NUMBER_OF_A_REFUND: i64 = 999_999_999_999_999_999;

impl RefundNamed {
    pub fn by(entry_key: &str) -> Option<Self> {
        let (payment_id, refund_id) = entry_key.strip_prefix("refund:")?.split_once(':')?;
        let number = |text: &str| {
            text.parse()
                .ok()
                .filter(|id| (1..=LARGEST_NUMBER_OF_A_REFUND).contains(id))
        };
        Some(Self {
            payment_id: number(payment_id)?,
            refund_id: number(refund_id)?,
        })
        .filter(|named| named.entry_key() == entry_key)
    }

    pub fn entry_key(self) -> String {
        format!("refund:{}:{}", self.payment_id, self.refund_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundTerms {
    payer: String,
    merchant: String,
    amount: i64,
    fee: i64,
    currency: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundPosted {
    pub debit: String,
    pub terms: RefundTerms,
    pub after_payout: bool,
    pub asked_after_payout: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundKept {
    Nothing,
    Refunded(RefundPosted),
    Disagrees(Evidence),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaymentTerms {
    pub price: Price,
    pub fee: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefundTotal {
    pub refunds: i64,
    pub amount: i64,
    pub fee: i64,
    pub reversed_whole: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundSeen {
    pub named: RefundNamed,
    pub status: RefundStatus,
    pub terms: RefundTerms,
    pub entry_key: Option<String>,
    pub after_payout: bool,
    pub asked_after_payout: Option<bool>,
    pub ledger_attempts: i32,
    pub payment: PaymentTerms,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundVerdict {
    Deferred,
    Open,
    Agrees,
    Differs(Vec<Found>),
}

fn side(after_payout: Option<bool>) -> &'static str {
    match after_payout {
        Some(true) => "after the payout",
        Some(false) => "before the payout",
        None => "not told",
    }
}

impl RefundTerms {
    pub fn new(
        payer: String,
        merchant: String,
        amount: i64,
        fee: i64,
        currency: String,
    ) -> Option<Self> {
        let names_both = !payer.is_empty() && !merchant.is_empty();
        (names_both && (0..=amount).contains(&fee)).then_some(Self {
            payer,
            merchant,
            amount,
            fee,
            currency,
        })
    }

    fn evidence(&self) -> String {
        format!(
            "payer {}, merchant {}, amount {}, fee {}, currency {}",
            self.payer, self.merchant, self.amount, self.fee, self.currency
        )
    }
}

impl RefundKept {
    pub fn evidence(&self) -> String {
        cut(match self {
            Self::Nothing => "NOTHING".to_owned(),
            Self::Refunded(posted) => format!(
                "REFUNDED, debit {}, {}, recorded {}, asked {}",
                posted.debit,
                posted.terms.evidence(),
                side(Some(posted.after_payout)),
                side(posted.asked_after_payout)
            ),
            Self::Disagrees(Evidence { reason, shown }) => {
                format!("DISAGREES, {reason}, {shown}")
            }
        })
    }
}

impl RefundSeen {
    pub fn evidence(&self) -> String {
        format!(
            "{}, {}, entry {}, recorded {}, asked {}",
            self.status.as_str(),
            self.terms.evidence(),
            self.entry_key.as_deref().unwrap_or("none"),
            side(Some(self.after_payout)),
            side(self.asked_after_payout)
        )
    }

    fn agrees_with(&self, posted: &RefundPosted) -> bool {
        let knows_its_entry = self.status == RefundStatus::Succeeded;
        posted.debit == debit_request_id(self.named.payment_id)
            && posted.terms == self.terms
            && (posted.asked_after_payout.is_none()
                || posted.asked_after_payout == self.asked_after_payout)
            && (!knows_its_entry
                || (self.entry_key == Some(self.named.entry_key())
                    && self.after_payout == posted.after_payout))
    }

    fn against(&self, kept: &RefundKept) -> Result<RefundVerdict, Vec<Finding>> {
        use RefundStatus::{AwaitingApproval, NoWalletToReceive, Refused, Requested, Succeeded};
        match (self.status, kept) {
            (_, RefundKept::Disagrees(_)) => Err(vec![Finding::RefundEvidenceBroken]),
            (Succeeded, RefundKept::Nothing) => Err(vec![Finding::RefundWithoutAnEntry]),
            (Refused, RefundKept::Nothing) => Ok(RefundVerdict::Agrees),
            (Requested | AwaitingApproval | NoWalletToReceive, RefundKept::Nothing) => {
                Ok(RefundVerdict::Open)
            }
            (Succeeded, RefundKept::Refunded(posted)) if self.agrees_with(posted) => {
                Ok(RefundVerdict::Agrees)
            }
            (Requested, RefundKept::Refunded(posted)) if self.agrees_with(posted) => {
                Ok(RefundVerdict::Open)
            }
            (Succeeded | Requested, RefundKept::Refunded(_)) => Err(vec![Finding::RefundDiffers]),
            (Refused | AwaitingApproval | NoWalletToReceive, RefundKept::Refunded(posted)) => {
                let mut found = vec![Finding::EntryOfARefundNotMade];
                if !self.agrees_with(posted) {
                    found.push(Finding::RefundDiffers);
                }
                Err(found)
            }
        }
    }
}

pub fn evidence_of_refund(refund: Option<&RefundSeen>) -> String {
    refund.map_or_else(|| "no refund".to_owned(), RefundSeen::evidence)
}

fn without_a_refund(kept: &RefundKept) -> Result<RefundVerdict, Vec<Finding>> {
    match kept {
        RefundKept::Nothing => Ok(RefundVerdict::Agrees),
        RefundKept::Refunded(_) | RefundKept::Disagrees(_) => {
            Err(vec![Finding::RefundEntryWithoutARefund])
        }
    }
}

pub fn judge_refund(
    before: Option<&RefundSeen>,
    kept: &RefundKept,
    after: Option<&RefundSeen>,
) -> RefundVerdict {
    if before != after {
        return RefundVerdict::Deferred;
    }
    before
        .map_or_else(|| without_a_refund(kept), |refund| refund.against(kept))
        .unwrap_or_else(|findings| {
            RefundVerdict::Differs(
                findings
                    .into_iter()
                    .map(|finding| Found {
                        finding,
                        payment_service: evidence_of_refund(before),
                        ledger: kept.evidence(),
                    })
                    .collect(),
            )
        })
}

pub fn over_the_payment(payment: PaymentTerms, total: RefundTotal) -> Option<Found> {
    let price = payment.price.amount();
    let reversed = if total.reversed_whole { price } else { 0 };
    let over = total.amount.saturating_add(reversed) > price || total.fee > payment.fee;
    over.then(|| Found {
        finding: Finding::RefundsOverThePayment,
        payment_service: format!("price {price}, fee {}", payment.fee),
        ledger: format!(
            "refunds {}, amount {}, fee {}, debit reversed whole {}",
            total.refunds, total.amount, total.fee, total.reversed_whole
        ),
    })
}

#[cfg(test)]
mod tests;
