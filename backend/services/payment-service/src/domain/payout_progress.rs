use std::num::NonZeroUsize;

use super::{CustomerPayment, PaymentStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutAmounts {
    pub owed: i64,
    pub offset: i64,
    pub fee: Option<i64>,
}

impl PayoutAmounts {
    pub fn sent(&self) -> i64 {
        self.owed - self.offset
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatestBatch {
    Open,
    Moved,
    SettledThePayment {
        transaction_number: i64,
    },
    Returned {
        transaction_number: i64,
        return_number: i64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutRecords {
    pub started: bool,
    pub in_the_ledger: bool,
    pub amounts: PayoutAmounts,
    pub prepared: bool,
    pub old_payout_paid: bool,
    pub batch: Option<LatestBatch>,
    pub came_back_before: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NothingToPay {
    NotReceived,
    NothingLeft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingProof {
    SettledWithoutAMovement { prepared: bool },
    SettledBeforeItsBatch,
    BatchWithoutAPreparation { old_payout_paid: bool },
    OffsetNotInTheLedger { prepared: bool },
    OldPayoutNotInTheLedger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutProgress {
    NothingToPay(NothingToPay),
    NotStarted,
    Quoted,
    Recorded {
        amounts: PayoutAmounts,
        prepared: bool,
    },
    InABatch {
        amounts: PayoutAmounts,
        moved_by_the_bank: bool,
        came_back_before: usize,
    },
    PaidOut {
        amounts: PayoutAmounts,
        transaction_number: i64,
    },
    PaidAgain {
        amounts: PayoutAmounts,
        transaction_number: i64,
        came_back_before: NonZeroUsize,
    },
    Returned {
        amounts: PayoutAmounts,
        transaction_number: i64,
        return_number: i64,
        came_back_before: usize,
    },
    AllOffset {
        owed: i64,
        fee: Option<i64>,
        prepared: bool,
    },
    PaidByAnOldPayout(PayoutAmounts),
    Unproven {
        amounts: PayoutAmounts,
        missing: MissingProof,
    },
}

impl PayoutProgress {
    pub fn read(status: PaymentStatus, records: &PayoutRecords) -> Self {
        let marked = status.marked_paid_out();
        if !records.started && !marked {
            return match status.customer_payment() {
                CustomerPayment::Requested | CustomerPayment::Failed => {
                    Self::NothingToPay(NothingToPay::NotReceived)
                }
                CustomerPayment::Received if records.amounts.owed <= 0 => {
                    Self::NothingToPay(NothingToPay::NothingLeft)
                }
                CustomerPayment::Received => Self::NotStarted,
            };
        }
        if !records.in_the_ledger && !marked {
            return if records.old_payout_paid && !records.prepared {
                records.without(MissingProof::OldPayoutNotInTheLedger)
            } else {
                Self::Quoted
            };
        }
        if records.prepared {
            records.of_the_batches(marked)
        } else {
            records.of_the_old_payouts(marked)
        }
    }

    pub fn amounts(&self) -> Option<PayoutAmounts> {
        match *self {
            Self::NothingToPay(_) | Self::NotStarted | Self::Quoted => None,
            Self::AllOffset { owed, fee, .. } => Some(PayoutAmounts {
                owed,
                offset: owed,
                fee,
            }),
            Self::Recorded { amounts, .. }
            | Self::InABatch { amounts, .. }
            | Self::PaidOut { amounts, .. }
            | Self::PaidAgain { amounts, .. }
            | Self::Returned { amounts, .. }
            | Self::PaidByAnOldPayout(amounts)
            | Self::Unproven { amounts, .. } => Some(amounts),
        }
    }

    pub fn came_back_before(&self) -> usize {
        match *self {
            Self::PaidAgain {
                came_back_before, ..
            } => came_back_before.get(),
            Self::InABatch {
                came_back_before, ..
            }
            | Self::Returned {
                came_back_before, ..
            } => came_back_before,
            _ => 0,
        }
    }

    pub fn as_the_ledger_can_tell(self) -> Self {
        match self {
            Self::NothingToPay(_) => Self::NotStarted,
            Self::InABatch {
                amounts,
                came_back_before: 0,
                ..
            } => Self::Recorded {
                amounts,
                prepared: true,
            },
            Self::InABatch {
                amounts,
                came_back_before,
                ..
            } => Self::InABatch {
                amounts,
                moved_by_the_bank: false,
                came_back_before,
            },
            Self::Unproven {
                amounts,
                missing: MissingProof::SettledBeforeItsBatch,
            } => Self::Unproven {
                amounts,
                missing: MissingProof::SettledWithoutAMovement { prepared: true },
            },
            Self::Unproven {
                amounts,
                missing: MissingProof::OffsetNotInTheLedger { prepared },
            } => Self::AllOffset {
                owed: amounts.owed,
                fee: amounts.fee,
                prepared,
            },
            Self::Unproven {
                missing: MissingProof::OldPayoutNotInTheLedger,
                ..
            } => Self::Quoted,
            told => told,
        }
    }
}

impl PayoutRecords {
    fn without(&self, missing: MissingProof) -> PayoutProgress {
        PayoutProgress::Unproven {
            amounts: self.amounts,
            missing,
        }
    }

    fn of_the_batches(&self, marked: bool) -> PayoutProgress {
        let Self {
            amounts,
            came_back_before,
            ..
        } = *self;
        match self.batch {
            Some(LatestBatch::Returned {
                transaction_number,
                return_number,
            }) => PayoutProgress::Returned {
                amounts,
                transaction_number,
                return_number,
                came_back_before,
            },
            Some(LatestBatch::SettledThePayment { transaction_number }) => {
                match NonZeroUsize::new(came_back_before) {
                    None => PayoutProgress::PaidOut {
                        amounts,
                        transaction_number,
                    },
                    Some(came_back_before) => PayoutProgress::PaidAgain {
                        amounts,
                        transaction_number,
                        came_back_before,
                    },
                }
            }
            Some(LatestBatch::Open | LatestBatch::Moved) if marked && came_back_before == 0 => {
                self.without(MissingProof::SettledBeforeItsBatch)
            }
            Some(batch) => PayoutProgress::InABatch {
                amounts,
                moved_by_the_bank: batch == LatestBatch::Moved,
                came_back_before,
            },
            None => self.of_no_movement(marked),
        }
    }

    fn of_the_old_payouts(&self, marked: bool) -> PayoutProgress {
        let old_payout_paid = self.old_payout_paid;
        if self.batch.is_some() {
            return self.without(MissingProof::BatchWithoutAPreparation { old_payout_paid });
        }
        if old_payout_paid {
            return PayoutProgress::PaidByAnOldPayout(self.amounts);
        }
        self.of_no_movement(marked)
    }

    fn of_no_movement(&self, marked: bool) -> PayoutProgress {
        let Self {
            amounts, prepared, ..
        } = *self;
        if !marked {
            return PayoutProgress::Recorded { amounts, prepared };
        }
        if amounts.sent() != 0 {
            return self.without(MissingProof::SettledWithoutAMovement { prepared });
        }
        if amounts.owed > 0 && self.in_the_ledger {
            return PayoutProgress::AllOffset {
                owed: amounts.owed,
                fee: amounts.fee,
                prepared,
            };
        }
        self.without(MissingProof::OffsetNotInTheLedger { prepared })
    }
}

#[cfg(test)]
mod tests;
