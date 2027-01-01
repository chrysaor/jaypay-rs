use std::borrow::Cow;

use time::{Date, OffsetDateTime};
use uuid::Uuid;

use super::{MembershipId, Payment, PayoutAccountId};

pub const PAYOUTS_NOT_RECORDED: &str = "PAYOUTS_NOT_RECORDED";
pub const HOLIDAYS_NOT_LISTED: &str = "HOLIDAYS_NOT_LISTED";
pub const ACCOUNT_NOT_REGISTERED: &str = "ACCOUNT_NOT_REGISTERED";
pub const ACCOUNT_NOT_ANSWERED: &str = "ACCOUNT_NOT_ANSWERED";
pub const LEDGER_NOT_ANSWERED: &str = "LEDGER_NOT_ANSWERED";
pub const BALANCE_NEGATIVE: &str = "BALANCE_NEGATIVE";
pub const BLOCKED: &str = "BLOCKED";
pub const OPEN_BATCH: &str = "OPEN_BATCH";
pub const BATCH_BEING_MADE: &str = "BATCH_BEING_MADE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchOutcome {
    Moved {
        transaction_number: i64,
        return_number: Option<i64>,
    },
    Refused {
        transaction_number: Option<i64>,
    },
    Cancelled {
        transaction_number: Option<i64>,
    },
    NotSent,
}

impl BatchOutcome {
    pub const OPEN: &str = "OPEN";
    pub const MOVED: &str = "MOVED";
    pub const REFUSED: &str = "REFUSED";
    pub const CANCELLED: &str = "CANCELLED";
    pub const NOT_SENT: &str = "NOT_SENT";

    pub fn named(
        name: &str,
        transaction_number: Option<i64>,
        return_number: Option<i64>,
    ) -> Option<Option<Self>> {
        match (name, transaction_number, return_number) {
            (Self::OPEN, None, None) => Some(None),
            (Self::MOVED, Some(transaction_number), _)
                if return_number != Some(transaction_number) =>
            {
                Some(Some(Self::Moved {
                    transaction_number,
                    return_number,
                }))
            }
            (Self::REFUSED, transaction_number, None) => {
                Some(Some(Self::Refused { transaction_number }))
            }
            (Self::CANCELLED, transaction_number, None) => {
                Some(Some(Self::Cancelled { transaction_number }))
            }
            (Self::NOT_SENT, None, None) => Some(Some(Self::NotSent)),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Moved { .. } => Self::MOVED,
            Self::Refused { .. } => Self::REFUSED,
            Self::Cancelled { .. } => Self::CANCELLED,
            Self::NotSent => Self::NOT_SENT,
        }
    }

    pub fn transaction_number(self) -> Option<i64> {
        match self {
            Self::Moved {
                transaction_number, ..
            } => Some(transaction_number),
            Self::Refused { transaction_number } | Self::Cancelled { transaction_number } => {
                transaction_number
            }
            Self::NotSent => None,
        }
    }

    pub fn return_number(self) -> Option<i64> {
        match self {
            Self::Moved { return_number, .. } => return_number,
            Self::Refused { .. } | Self::Cancelled { .. } | Self::NotSent => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutBatch {
    pub batch_id: Uuid,
    pub merchant: MembershipId,
    pub payout_day: Date,
    pub amount: i64,
    pub payments: i64,
    pub made_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchTold {
    pub batch: PayoutBatch,
    pub outcome: Option<BatchOutcome>,
    pub every_payment_confirmed: bool,
    pub held_for: Option<String>,
}

impl BatchTold {
    pub fn payments_may_settle(&self) -> bool {
        let moved_for_good = matches!(
            self.outcome,
            Some(BatchOutcome::Moved {
                return_number: None,
                ..
            })
        );
        moved_for_good && self.every_payment_confirmed && self.held_for.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchPage {
    pub told: BatchTold,
    pub payments: Vec<i64>,
    pub next: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchFollowed {
    pub batch: PayoutBatch,
    pub stage: BatchStage,
    pub may_be_sent: bool,
}

impl BatchFollowed {
    pub fn moved_before(&self) -> bool {
        matches!(self.stage, BatchStage::Settling | BatchStage::Settled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchStage {
    Linking { after: Option<i64> },
    Open,
    Settling,
    Settled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageSettled {
    Page { settled: Vec<Payment>, more: bool },
    OfOtherFacts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchAsked<'a> {
    pub merchant: &'a MembershipId,
    pub payout_day: Date,
    pub account: PayoutAccountId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchWait {
    pub reason: Cow<'static, str>,
    pub since: Option<OffsetDateTime>,
    pub amount: i64,
    pub waits_for: Option<Uuid>,
    pub account: Option<PayoutAccountId>,
}

impl BatchWait {
    pub fn because(reason: &'static str, amount: i64) -> Self {
        Self {
            reason: Cow::Borrowed(reason),
            since: None,
            amount,
            waits_for: None,
            account: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchAnswer {
    Ready,
    Batch(BatchTold),
    Making(BatchWait),
    NothingToSend,
    Waits(BatchWait),
    Blocked,
    NotAnswered,
}

impl BatchAnswer {
    pub fn a_reading_may_release(&self) -> bool {
        match self {
            Self::Blocked => true,
            Self::Making(_)
            | Self::Ready
            | Self::Batch(_)
            | Self::NothingToSend
            | Self::Waits(_)
            | Self::NotAnswered => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantDue {
    pub merchant: MembershipId,
    pub new_payments: i64,
    pub new_amount: i64,
    pub started_amount: i64,
    pub open_batch: bool,
}

impl MerchantDue {
    pub fn amount(&self) -> i64 {
        self.new_amount.saturating_add(self.started_amount)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuotedForBatch {
    Payouts(Vec<Payment>),
    NothingLeft,
    BalanceNegative,
    AnotherRunQuotes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchKept {
    Changed,
    KnownBefore,
    OfOtherFacts,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payments_settle_only_after_a_movement_that_is_confirmed_whole_and_neither_returned_nor_held()
    {
        let moved = |return_number| {
            Some(BatchOutcome::Moved {
                transaction_number: 7,
                return_number,
            })
        };
        let refused = Some(BatchOutcome::Refused {
            transaction_number: Some(7),
        });
        let cancelled = Some(BatchOutcome::Cancelled {
            transaction_number: Some(7),
        });
        let not_sent = Some(BatchOutcome::NotSent);
        for outcome in [
            None,
            moved(None),
            moved(Some(8)),
            refused,
            cancelled,
            not_sent,
        ] {
            for every_payment_confirmed in [false, true] {
                for held_for in [None, Some("TOLD_BY_BANKING".to_owned())] {
                    let settles =
                        outcome == moved(None) && every_payment_confirmed && held_for.is_none();
                    let told = BatchTold {
                        batch: PayoutBatch {
                            batch_id: Uuid::nil(),
                            merchant: MembershipId::parse("1042").unwrap(),
                            payout_day: Date::MIN,
                            amount: 1,
                            payments: 1,
                            made_at: OffsetDateTime::UNIX_EPOCH,
                        },
                        outcome,
                        every_payment_confirmed,
                        held_for,
                    };
                    assert_eq!(told.payments_may_settle(), settles, "{told:?}");
                }
            }
        }
    }

    #[test]
    fn a_reading_of_the_ledger_releases_a_blocked_answer_and_no_wait_that_the_ledger_named() {
        let wait = |reason| BatchWait::because(reason, 1);
        assert!(BatchAnswer::Blocked.a_reading_may_release());
        for answer in [
            BatchAnswer::Making(wait(BATCH_BEING_MADE)),
            BatchAnswer::Ready,
            BatchAnswer::NothingToSend,
            BatchAnswer::NotAnswered,
            BatchAnswer::Waits(wait("LIMIT_NOT_APPROVED")),
            BatchAnswer::Waits(wait("HELD_BY_EVIDENCE")),
        ] {
            assert!(!answer.a_reading_may_release(), "{answer:?}");
        }
    }

    #[test]
    fn an_outcome_is_read_only_with_the_numbers_it_can_have() {
        let moved = |return_number| {
            Some(Some(BatchOutcome::Moved {
                transaction_number: 7,
                return_number,
            }))
        };
        assert_eq!(BatchOutcome::named("OPEN", None, None), Some(None));
        assert_eq!(BatchOutcome::named("MOVED", Some(7), None), moved(None));
        assert_eq!(
            BatchOutcome::named("MOVED", Some(7), Some(8)),
            moved(Some(8))
        );
        assert_eq!(
            BatchOutcome::named("NOT_SENT", None, None),
            Some(Some(BatchOutcome::NotSent))
        );
        for (name, transaction, returned) in [
            ("OPEN", Some(7), None),
            ("OPEN", None, Some(8)),
            ("MOVED", None, None),
            ("MOVED", Some(7), Some(7)),
            ("REFUSED", Some(7), Some(8)),
            ("CANCELLED", None, Some(8)),
            ("NOT_SENT", Some(7), None),
            ("NOT_SENT", None, Some(8)),
            ("SENT", None, None),
        ] {
            assert_eq!(
                BatchOutcome::named(name, transaction, returned),
                None,
                "{name} {transaction:?} {returned:?}"
            );
        }
    }
}
