use std::time::Duration;

use super::{
    CustomerPayment, MembershipId,
    ledger_check::{Evidence, Finding, Found, PaymentSeen, cut, same_to_the_ledger},
    payout_progress::{MissingProof, PayoutAmounts, PayoutProgress},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutKept {
    pub merchant: String,
    pub amount: i64,
    pub offset: i64,
    pub fee: Option<i64>,
    pub confirmed: bool,
    pub returned: bool,
    pub sent_before: usize,
    pub paid_again: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PayoutTold {
    NotTold,
    Nothing,
    Kept(PayoutKept),
    Disagrees(Evidence),
}

pub const A_RETURN_IS_RECORDED_WITHIN: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnEntry {
    CanStillBeRead,
    ShouldHaveBeenRead,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PayoutVerdict {
    NotJudged,
    CanStillStart,
    InProgress,
    Agrees,
    Differs(Found),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bank {
    NotCompared,
    HasNothingToSend,
    DidNotPay,
    Paid,
    PaidAndGotItBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entries {
    NotCompared,
    Compared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OtherFees {
    of_the_payment: i64,
    of_the_ledger: i64,
}

struct Differing {
    finding: Finding,
    bank: Bank,
    entries: Entries,
    fees: Option<OtherFees>,
}

fn shown(fee: Option<i64>) -> String {
    fee.map_or_else(String::new, |fee| format!(", fee {fee}"))
}

const NO_PAYMENT: &str = "no payment";
const NO_PAYOUT: &str = "no payout";

struct Recorded<'a> {
    merchant: &'a str,
    amounts: PayoutAmounts,
    progress: PayoutProgress,
    marked_paid_out: bool,
}

impl Recorded<'_> {
    fn evidence(&self, bank: Bank, fee: Option<i64>) -> String {
        let bank = match bank {
            Bank::NotCompared => "",
            Bank::HasNothingToSend => ", nothing for the bank to pay",
            Bank::DidNotPay => ", not paid by the bank",
            Bank::Paid => ", paid by the bank",
            Bank::PaidAndGotItBack => ", paid by the bank and returned to it",
        };
        format!(
            "merchant {}, owed {}, offset {}, sent {}{}{bank}",
            self.merchant,
            self.amounts.owed,
            self.amounts.offset,
            self.amounts.sent(),
            shown(fee)
        )
    }

    fn other_fees(&self, kept: &PayoutKept) -> Option<OtherFees> {
        self.amounts
            .fee
            .zip(kept.fee)
            .filter(|(of_the_payment, of_the_ledger)| of_the_payment != of_the_ledger)
            .map(|(of_the_payment, of_the_ledger)| OtherFees {
                of_the_payment,
                of_the_ledger,
            })
    }

    fn is_the_one(&self, kept: &PayoutKept) -> bool {
        kept.merchant == self.merchant
            && kept.amount == self.amounts.owed
            && kept.offset == self.amounts.offset
    }

    fn against(&self, kept: &PayoutKept, entry: ReturnEntry) -> Result<PayoutVerdict, Differing> {
        let differs = |finding: Finding, bank: Bank| Differing {
            finding,
            bank,
            entries: Entries::Compared,
            fees: None,
        };
        let marked = self.marked_paid_out;
        if marked && self.amounts.sent() == 0 {
            return if kept.confirmed || kept.returned {
                Err(differs(
                    Finding::EntryOfAPayoutNotMade,
                    Bank::HasNothingToSend,
                ))
            } else {
                Ok(PayoutVerdict::Agrees)
            };
        }
        let old_payout_paid = old_payout_paid(&self.progress);
        if old_payout_paid.is_none() && kept.sent_before != self.progress.came_back_before() {
            return Ok(PayoutVerdict::InProgress);
        }
        match (self.progress, old_payout_paid) {
            (
                PayoutProgress::InABatch {
                    came_back_before: 1..,
                    ..
                },
                _,
            ) => Ok(PayoutVerdict::InProgress),
            (PayoutProgress::Returned { .. }, _) if kept.confirmed && kept.returned => {
                Ok(PayoutVerdict::Agrees)
            }
            (PayoutProgress::Returned { .. }, _) => Err(differs(
                Finding::PayoutWithoutAnEntry,
                Bank::PaidAndGotItBack,
            )),
            (PayoutProgress::PaidOut { .. } | PayoutProgress::PaidAgain { .. }, _)
                if !kept.confirmed =>
            {
                Err(differs(Finding::PayoutWithoutAnEntry, Bank::Paid))
            }
            (PayoutProgress::PaidOut { .. } | PayoutProgress::PaidAgain { .. }, _)
                if kept.returned =>
            {
                match entry {
                    ReturnEntry::CanStillBeRead => Ok(PayoutVerdict::InProgress),
                    ReturnEntry::ShouldHaveBeenRead => {
                        Err(differs(Finding::EntryOfAPayoutNotMade, Bank::Paid))
                    }
                }
            }
            (PayoutProgress::PaidOut { .. } | PayoutProgress::PaidAgain { .. }, _) => {
                Ok(PayoutVerdict::Agrees)
            }
            _ if marked && !kept.confirmed => {
                Err(differs(Finding::PayoutWithoutAnEntry, Bank::Paid))
            }
            (_, None) => Ok(PayoutVerdict::InProgress),
            _ if kept.returned => Err(differs(Finding::EntryOfAPayoutNotMade, Bank::NotCompared)),
            _ if marked => Ok(PayoutVerdict::Agrees),
            (_, Some(false)) if kept.confirmed => {
                Err(differs(Finding::EntryOfAPayoutNotMade, Bank::DidNotPay))
            }
            (_, Some(_)) => Ok(PayoutVerdict::InProgress),
        }
    }
}

fn old_payout_paid(progress: &PayoutProgress) -> Option<bool> {
    use MissingProof::{
        BatchWithoutAPreparation, OffsetNotInTheLedger, OldPayoutNotInTheLedger,
        SettledBeforeItsBatch, SettledWithoutAMovement,
    };
    match *progress {
        PayoutProgress::PaidByAnOldPayout(_) => Some(true),
        PayoutProgress::Recorded { prepared, .. } | PayoutProgress::AllOffset { prepared, .. } => {
            (!prepared).then_some(false)
        }
        PayoutProgress::Unproven { missing, .. } => match missing {
            SettledWithoutAMovement { prepared } | OffsetNotInTheLedger { prepared } => {
                (!prepared).then_some(false)
            }
            BatchWithoutAPreparation { old_payout_paid } => Some(old_payout_paid),
            OldPayoutNotInTheLedger => Some(true),
            SettledBeforeItsBatch => None,
        },
        PayoutProgress::NothingToPay(_)
        | PayoutProgress::NotStarted
        | PayoutProgress::Quoted
        | PayoutProgress::InABatch { .. }
        | PayoutProgress::PaidOut { .. }
        | PayoutProgress::PaidAgain { .. }
        | PayoutProgress::Returned { .. } => None,
    }
}

fn not_in_the_ledger_yet(progress: &PayoutProgress) -> bool {
    matches!(
        progress,
        PayoutProgress::Quoted
            | PayoutProgress::Unproven {
                missing: MissingProof::OldPayoutNotInTheLedger,
                ..
            }
    )
}

pub fn payout_evidence(progress: &PayoutProgress) -> String {
    if not_in_the_ledger_yet(progress) {
        return "a payout that is not recorded".to_owned();
    }
    let Some(amounts) = progress.amounts() else {
        return NO_PAYOUT.to_owned();
    };
    let transfer = match *progress {
        PayoutProgress::PaidOut {
            transaction_number, ..
        }
        | PayoutProgress::PaidAgain {
            transaction_number, ..
        } => format!("moved as {transaction_number}"),
        PayoutProgress::Returned {
            transaction_number,
            return_number,
            ..
        } => format!("moved as {transaction_number} and returned as {return_number}"),
        _ => match old_payout_paid(progress) {
            Some(true) => "paid by an attempt".to_owned(),
            Some(false) => "not paid by an attempt".to_owned(),
            None => "prepared".to_owned(),
        },
    };
    format!(
        "a payout of {} with the offset {}, {transfer}",
        amounts.owed, amounts.offset
    )
}

impl PayoutKept {
    fn evidence(&self, entries: Entries, fee: Option<i64>) -> String {
        let amounts = format!(
            "KEPT, merchant {}, owed {}, offset {}, sent {}{}",
            self.merchant,
            self.amount,
            self.offset,
            self.amount - self.offset,
            shown(fee)
        );
        if entries == Entries::NotCompared {
            return amounts;
        }
        let said = |holds: bool, name: &str| {
            if holds {
                format!(", {name}")
            } else {
                format!(", not {name}")
            }
        };
        let again = if self.paid_again > 0 {
            ", paid again"
        } else {
            ""
        };
        format!(
            "{amounts}{}{}{again}",
            said(self.confirmed, "confirmed"),
            said(self.returned, "returned")
        )
    }
}

impl PayoutTold {
    pub fn merchant(&self) -> Option<i64> {
        match self {
            Self::Kept(kept) => MembershipId::parse(&kept.merchant).map(|named| named.number()),
            Self::NotTold | Self::Nothing | Self::Disagrees(_) => None,
        }
    }

    fn evidence(&self, entries: Entries, fee: Option<i64>) -> String {
        cut(match self {
            Self::NotTold => "NOT TOLD".to_owned(),
            Self::Nothing => "NOTHING".to_owned(),
            Self::Kept(kept) => kept.evidence(entries, fee),
            Self::Disagrees(Evidence { reason, shown }) => format!("DISAGREES, {reason}, {shown}"),
        })
    }
}

enum Held<'a> {
    NoPayment,
    NoPayout { can_still_start: bool },
    Quoted,
    Recorded(Recorded<'a>),
}

impl<'a> Held<'a> {
    fn by(payment: Option<&'a PaymentSeen>) -> Self {
        let Some(payment) = payment else {
            return Self::NoPayment;
        };
        let customer_payment = payment.status.customer_payment();
        if customer_payment != CustomerPayment::Received {
            return Self::NoPayout {
                can_still_start: customer_payment == CustomerPayment::Requested,
            };
        }
        if not_in_the_ledger_yet(&payment.payout) {
            return Self::Quoted;
        }
        match payment.payout.amounts() {
            None => Self::NoPayout {
                can_still_start: true,
            },
            Some(amounts) => Self::Recorded(Recorded {
                merchant: payment.debit.merchant(),
                amounts,
                progress: payment.payout,
                marked_paid_out: payment.status.marked_paid_out(),
            }),
        }
    }

    fn evidence(&self, bank: Bank, fee: Option<i64>) -> String {
        match self {
            Self::NoPayment => NO_PAYMENT.to_owned(),
            Self::NoPayout { .. } | Self::Quoted => NO_PAYOUT.to_owned(),
            Self::Recorded(payout) => payout.evidence(bank, fee),
        }
    }

    fn against(&self, told: &PayoutTold, entry: ReturnEntry) -> Result<PayoutVerdict, Differing> {
        let amounts = |finding: Finding| Differing {
            finding,
            bank: Bank::NotCompared,
            entries: Entries::NotCompared,
            fees: None,
        };
        let entries = |finding: Finding| Differing {
            finding,
            bank: Bank::NotCompared,
            entries: Entries::Compared,
            fees: None,
        };
        let kept = match told {
            PayoutTold::NotTold => return Ok(PayoutVerdict::NotJudged),
            PayoutTold::Disagrees(_) => return Err(amounts(Finding::PayoutDiffers)),
            PayoutTold::Nothing => None,
            PayoutTold::Kept(kept) => Some(kept),
        };
        match (self, kept) {
            (Self::Quoted, _) => Ok(PayoutVerdict::InProgress),
            (
                Self::NoPayout {
                    can_still_start: true,
                },
                None,
            ) => Ok(PayoutVerdict::CanStillStart),
            (Self::NoPayment | Self::NoPayout { .. }, None) => Ok(PayoutVerdict::Agrees),
            (Self::NoPayment | Self::NoPayout { .. }, Some(_)) => {
                Err(entries(Finding::EntryOfAPayoutNotMade))
            }
            (Self::Recorded(_), None) => Err(amounts(Finding::PayoutWithoutAnEntry)),
            (Self::Recorded(payout), Some(kept)) => {
                let fees = payout.other_fees(kept);
                if fees.is_some() || !payout.is_the_one(kept) {
                    return Err(Differing {
                        fees,
                        ..amounts(Finding::PayoutDiffers)
                    });
                }
                if kept.paid_again > 0 && !kept.confirmed {
                    return Err(entries(Finding::PayoutDiffers));
                }
                payout.against(kept, entry)
            }
        }
    }
}

pub fn judge(
    before: Option<&PaymentSeen>,
    told: &PayoutTold,
    entry: ReturnEntry,
    after: Option<&PaymentSeen>,
) -> PayoutVerdict {
    if !same_to_the_ledger(before, after) {
        return PayoutVerdict::NotJudged;
    }
    let held = Held::by(before);
    held.against(told, entry).unwrap_or_else(|differing| {
        PayoutVerdict::Differs(Found {
            finding: differing.finding,
            payment_service: held.evidence(
                differing.bank,
                differing.fees.map(|fees| fees.of_the_payment),
            ),
            ledger: told.evidence(
                differing.entries,
                differing.fees.map(|fees| fees.of_the_ledger),
            ),
        })
    })
}

#[cfg(test)]
mod tests;
