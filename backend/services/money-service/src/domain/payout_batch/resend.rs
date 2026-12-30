#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReturnedBatch {
    pub on_the_statement: bool,
    pub sent_to: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReturnWaits {
    ForTheStatement,
    ForANewAccount,
}

impl ReturnedBatch {
    pub fn waits(self, account_id: i64) -> Option<ReturnWaits> {
        if !self.on_the_statement {
            Some(ReturnWaits::ForTheStatement)
        } else if account_id == self.sent_to {
            Some(ReturnWaits::ForANewAccount)
        } else {
            None
        }
    }

    pub fn may_leave_again_to(self, account_id: i64) -> bool {
        self.waits(account_id).is_none()
    }
}

pub fn first_wait(
    returned: impl IntoIterator<Item = ReturnedBatch>,
    account_id: i64,
) -> Option<ReturnWaits> {
    returned
        .into_iter()
        .filter_map(|batch| batch.waits(account_id))
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENT_TO: i64 = 7;
    const ANOTHER: i64 = 8;

    const RETURNED: ReturnedBatch = ReturnedBatch {
        on_the_statement: true,
        sent_to: SENT_TO,
    };

    const UNPROVEN: ReturnedBatch = ReturnedBatch {
        on_the_statement: false,
        ..RETURNED
    };

    #[test]
    fn returned_money_leaves_again_to_every_account_but_the_one_it_came_back_from() {
        assert_eq!(RETURNED.waits(ANOTHER), None);
        assert!(RETURNED.may_leave_again_to(ANOTHER));
        assert_eq!(RETURNED.waits(SENT_TO), Some(ReturnWaits::ForANewAccount));
        assert!(!RETURNED.may_leave_again_to(SENT_TO));
    }

    #[test]
    fn a_return_that_no_line_of_a_statement_proves_waits_for_it_whatever_the_account() {
        for account_id in [ANOTHER, SENT_TO] {
            assert_eq!(
                UNPROVEN.waits(account_id),
                Some(ReturnWaits::ForTheStatement)
            );
            assert!(!UNPROVEN.may_leave_again_to(account_id));
        }
    }

    #[test]
    fn every_returned_batch_has_to_be_answered_and_the_statement_is_named_first() {
        let from_another = ReturnedBatch {
            sent_to: ANOTHER,
            ..RETURNED
        };
        assert_eq!(first_wait([], ANOTHER), None);
        assert_eq!(first_wait([RETURNED], ANOTHER), None);
        for account_id in [SENT_TO, ANOTHER] {
            assert_eq!(
                first_wait([RETURNED, from_another], account_id),
                Some(ReturnWaits::ForANewAccount)
            );
        }
        assert_eq!(
            first_wait([from_another, UNPROVEN], ANOTHER),
            Some(ReturnWaits::ForTheStatement)
        );
    }
}
