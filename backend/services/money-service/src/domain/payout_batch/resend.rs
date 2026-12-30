use time::OffsetDateTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountNow {
    pub id: i64,
    pub current_since: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReturnedBatch {
    pub on_the_statement: bool,
    pub sent_to: i64,
    pub returned_at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReturnWaits {
    ForTheStatement,
    ForANewAccount,
}

impl ReturnedBatch {
    pub fn waits(self, account: AccountNow) -> Option<ReturnWaits> {
        if !self.on_the_statement {
            return Some(ReturnWaits::ForTheStatement);
        }
        let registered_after = account
            .current_since
            .is_some_and(|current_since| current_since > self.returned_at);
        (account.id == self.sent_to || !registered_after).then_some(ReturnWaits::ForANewAccount)
    }

    pub fn may_leave_again_to(self, account_id: i64) -> bool {
        self.on_the_statement && account_id != self.sent_to
    }
}

pub fn first_wait(
    returned: impl IntoIterator<Item = ReturnedBatch>,
    account: AccountNow,
) -> Option<ReturnWaits> {
    returned
        .into_iter()
        .filter_map(|batch| batch.waits(account))
        .min()
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    fn at(minute: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + Duration::minutes(minute)
    }

    const SENT_TO: i64 = 7;

    fn returned() -> ReturnedBatch {
        ReturnedBatch {
            on_the_statement: true,
            sent_to: SENT_TO,
            returned_at: at(10),
        }
    }

    fn account(id: i64, registered: Option<i64>) -> AccountNow {
        AccountNow {
            id,
            current_since: registered.map(at),
        }
    }

    #[test]
    fn returned_money_leaves_again_only_to_an_account_registered_after_the_return() {
        assert_eq!(returned().waits(account(8, Some(11))), None);
        for (id, registered) in [
            (SENT_TO, Some(11)),
            (8, Some(10)),
            (8, Some(9)),
            (8, None),
            (SENT_TO, None),
        ] {
            assert_eq!(
                returned().waits(account(id, registered)),
                Some(ReturnWaits::ForANewAccount),
                "{id} {registered:?}"
            );
        }
    }

    #[test]
    fn a_return_that_no_line_of_a_statement_proves_waits_for_it_whatever_the_account() {
        let unproven = ReturnedBatch {
            on_the_statement: false,
            ..returned()
        };
        for account in [account(8, Some(11)), account(SENT_TO, None)] {
            assert_eq!(unproven.waits(account), Some(ReturnWaits::ForTheStatement));
        }
    }

    #[test]
    fn every_returned_batch_has_to_be_answered_and_the_statement_is_named_first() {
        let new = account(8, Some(11));
        let later = ReturnedBatch {
            returned_at: at(12),
            ..returned()
        };
        let unproven = ReturnedBatch {
            on_the_statement: false,
            ..returned()
        };
        assert_eq!(first_wait([], new), None);
        assert_eq!(first_wait([returned()], new), None);
        assert_eq!(
            first_wait([returned(), later], new),
            Some(ReturnWaits::ForANewAccount)
        );
        assert_eq!(
            first_wait([later, unproven], new),
            Some(ReturnWaits::ForTheStatement)
        );
    }

    #[test]
    fn a_grant_is_refused_for_the_account_the_money_came_back_from_or_an_unproven_return() {
        assert!(returned().may_leave_again_to(8));
        assert!(!returned().may_leave_again_to(SENT_TO));
        let unproven = ReturnedBatch {
            on_the_statement: false,
            ..returned()
        };
        assert!(!unproven.may_leave_again_to(8));
    }
}
