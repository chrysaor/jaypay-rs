use std::time::Duration;

use super::{
    PaymentStatus,
    ledger_check::{Evidence, Finding, Found, PaymentSeen, cut},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prepared {
    Waiting,
    Moved {
        transaction_number: i64,
    },
    Returned {
        transaction_number: i64,
        return_number: i64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    ByAttempts { paid: bool },
    Prepared(Prepared),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub owed: i64,
    pub offset: i64,
    pub fee: Option<i64>,
    pub transfer: Transfer,
    pub sent_before: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutSeen {
    NotStarted,
    Quoted,
    Recorded(Recorded),
}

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

impl Recorded {
    pub fn sent(&self) -> i64 {
        self.owed - self.offset
    }

    fn evidence(&self, merchant: &str, bank: Bank, fee: Option<i64>) -> String {
        let bank = match bank {
            Bank::NotCompared => "",
            Bank::HasNothingToSend => ", nothing for the bank to pay",
            Bank::DidNotPay => ", not paid by the bank",
            Bank::Paid => ", paid by the bank",
            Bank::PaidAndGotItBack => ", paid by the bank and returned to it",
        };
        format!(
            "merchant {merchant}, owed {}, offset {}, sent {}{}{bank}",
            self.owed,
            self.offset,
            self.sent(),
            shown(fee)
        )
    }

    fn other_fees(&self, kept: &PayoutKept) -> Option<OtherFees> {
        self.fee
            .zip(kept.fee)
            .filter(|(of_the_payment, of_the_ledger)| of_the_payment != of_the_ledger)
            .map(|(of_the_payment, of_the_ledger)| OtherFees {
                of_the_payment,
                of_the_ledger,
            })
    }

    fn is_the_one(&self, merchant: &str, kept: &PayoutKept) -> bool {
        kept.merchant == merchant && kept.amount == self.owed && kept.offset == self.offset
    }

    fn against(
        &self,
        settled: bool,
        kept: &PayoutKept,
        entry: ReturnEntry,
    ) -> Result<PayoutVerdict, Differing> {
        let differs = |finding: Finding, bank: Bank| Differing {
            finding,
            bank,
            entries: Entries::Compared,
            fees: None,
        };
        let moved = kept.confirmed || kept.returned;
        if settled && self.sent() == 0 {
            return if moved {
                Err(differs(
                    Finding::EntryOfAPayoutNotMade,
                    Bank::HasNothingToSend,
                ))
            } else {
                Ok(PayoutVerdict::Agrees)
            };
        }
        if matches!(self.transfer, Transfer::Prepared(_)) && kept.sent_before != self.sent_before {
            return Ok(PayoutVerdict::InProgress);
        }
        match self.transfer {
            Transfer::Prepared(Prepared::Waiting) if self.sent_before > 0 => {
                Ok(PayoutVerdict::InProgress)
            }
            Transfer::Prepared(Prepared::Returned { .. }) if kept.confirmed && kept.returned => {
                Ok(PayoutVerdict::Agrees)
            }
            Transfer::Prepared(Prepared::Returned { .. }) => Err(differs(
                Finding::PayoutWithoutAnEntry,
                Bank::PaidAndGotItBack,
            )),
            Transfer::Prepared(Prepared::Moved { .. }) if !kept.confirmed => {
                Err(differs(Finding::PayoutWithoutAnEntry, Bank::Paid))
            }
            Transfer::Prepared(Prepared::Moved { .. }) if kept.returned => match entry {
                ReturnEntry::CanStillBeRead => Ok(PayoutVerdict::InProgress),
                ReturnEntry::ShouldHaveBeenRead => {
                    Err(differs(Finding::EntryOfAPayoutNotMade, Bank::Paid))
                }
            },
            Transfer::Prepared(Prepared::Moved { .. }) => Ok(PayoutVerdict::Agrees),
            _ if settled && !kept.confirmed => {
                Err(differs(Finding::PayoutWithoutAnEntry, Bank::Paid))
            }
            Transfer::Prepared(Prepared::Waiting) => Ok(PayoutVerdict::InProgress),
            Transfer::ByAttempts { .. } if kept.returned => {
                Err(differs(Finding::EntryOfAPayoutNotMade, Bank::NotCompared))
            }
            Transfer::ByAttempts { .. } if settled => Ok(PayoutVerdict::Agrees),
            Transfer::ByAttempts { paid: false } if kept.confirmed => {
                Err(differs(Finding::EntryOfAPayoutNotMade, Bank::DidNotPay))
            }
            Transfer::ByAttempts { .. } => Ok(PayoutVerdict::InProgress),
        }
    }
}

impl PayoutSeen {
    pub fn evidence(&self) -> String {
        let Self::Recorded(recorded) = self else {
            return match self {
                Self::Quoted => "a payout that is not recorded".to_owned(),
                _ => NO_PAYOUT.to_owned(),
            };
        };
        let transfer = match recorded.transfer {
            Transfer::ByAttempts { paid: true } => "paid by an attempt".to_owned(),
            Transfer::ByAttempts { paid: false } => "not paid by an attempt".to_owned(),
            Transfer::Prepared(Prepared::Waiting) => "prepared".to_owned(),
            Transfer::Prepared(Prepared::Moved { transaction_number }) => {
                format!("moved as {transaction_number}")
            }
            Transfer::Prepared(Prepared::Returned {
                transaction_number,
                return_number,
            }) => format!("moved as {transaction_number} and returned as {return_number}"),
        };
        format!(
            "a payout of {} with the offset {}, {transfer}",
            recorded.owed, recorded.offset
        )
    }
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
    NoPayout {
        can_still_start: bool,
    },
    Quoted,
    Recorded {
        merchant: &'a str,
        payout: &'a Recorded,
        settled: bool,
    },
}

impl<'a> Held<'a> {
    fn by(payment: Option<&'a PaymentSeen>) -> Self {
        let Some(payment) = payment else {
            return Self::NoPayment;
        };
        let pays_out = matches!(payment.status, PaymentStatus::Paid | PaymentStatus::Settled);
        match &payment.payout {
            PayoutSeen::Recorded(payout) if pays_out => Self::Recorded {
                merchant: payment.debit.merchant(),
                payout,
                settled: payment.status == PaymentStatus::Settled,
            },
            PayoutSeen::Quoted if pays_out => Self::Quoted,
            _ => Self::NoPayout {
                can_still_start: payment.status != PaymentStatus::Failed,
            },
        }
    }

    fn evidence(&self, bank: Bank, fee: Option<i64>) -> String {
        match self {
            Self::NoPayment => NO_PAYMENT.to_owned(),
            Self::NoPayout { .. } | Self::Quoted => NO_PAYOUT.to_owned(),
            Self::Recorded {
                merchant, payout, ..
            } => payout.evidence(merchant, bank, fee),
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
            (Self::Recorded { .. }, None) => Err(amounts(Finding::PayoutWithoutAnEntry)),
            (
                Self::Recorded {
                    merchant,
                    payout,
                    settled,
                },
                Some(kept),
            ) => {
                let fees = payout.other_fees(kept);
                if fees.is_some() || !payout.is_the_one(merchant, kept) {
                    return Err(Differing {
                        fees,
                        ..amounts(Finding::PayoutDiffers)
                    });
                }
                if kept.paid_again > 0 && !kept.confirmed {
                    return Err(entries(Finding::PayoutDiffers));
                }
                payout.against(*settled, kept, entry)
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
    if before != after {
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
