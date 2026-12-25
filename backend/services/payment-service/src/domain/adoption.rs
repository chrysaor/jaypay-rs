use std::collections::BTreeSet;

use time::OffsetDateTime;

use super::MoneyControl;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotAdoptedAgainFor {
    AnotherIncarnation,
    NotEnforced,
    NoReconciliation,
    PayoutsNotStopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockReadBefore {
    pub block_id: i64,
    pub merchant_number: i64,
    pub cause: String,
    pub opened_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdoptionRecord {
    pub from: Option<String>,
    pub staff: String,
    pub adopted_at: OffsetDateTime,
}

impl MoneyControl {
    pub fn adopted_again_as(&self, incarnation: &str) -> Result<(), NotAdoptedAgainFor> {
        if self.incarnation != incarnation {
            return Err(NotAdoptedAgainFor::AnotherIncarnation);
        }
        if !self.enforced {
            return Err(NotAdoptedAgainFor::NotEnforced);
        }
        if self.evidence_read_at.is_none() {
            return Err(NotAdoptedAgainFor::NoReconciliation);
        }
        if !self.stopped_by_staff_for_every_merchant() {
            return Err(NotAdoptedAgainFor::PayoutsNotStopped);
        }
        Ok(())
    }

    pub fn stopped_by_staff_for_every_merchant(&self) -> bool {
        self.blocks
            .iter()
            .any(|block| block.of_every_merchant() && block.by_staff())
    }

    pub fn merchants_not_stopped_again(&self, read_before: &[BlockReadBefore]) -> Vec<i64> {
        let stopped: BTreeSet<i64> = self
            .blocks
            .iter()
            .filter_map(|block| block.merchant_id.as_deref()?.parse().ok())
            .collect();
        read_before
            .iter()
            .map(|block| block.merchant_number)
            .filter(|merchant| !stopped.contains(merchant))
            .collect::<BTreeSet<i64>>()
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ControlBlock;

    const ADOPTED: &str = "the-incarnation-of-the-restore";

    fn block(block_id: i64, merchant: Option<&str>, cause: &str) -> ControlBlock {
        ControlBlock {
            block_id,
            scope: merchant.map_or("GLOBAL", |_| "MERCHANT").to_owned(),
            merchant_id: merchant.map(str::to_owned),
            cause: cause.to_owned(),
            opened_at: "2026-12-25T00:00:00Z".to_owned(),
            staff: None,
            reason_code: None,
            reason: None,
            reference: None,
        }
    }

    fn control(blocks: Vec<ControlBlock>) -> MoneyControl {
        MoneyControl {
            incarnation: ADOPTED.to_owned(),
            revision: 7,
            enforced: true,
            activation: None,
            evidence_max_age_seconds: Some(300),
            evidence_read_at: Some("2026-12-25T00:00:00Z".to_owned()),
            runs_past_their_deadline: 0,
            blocks,
        }
    }

    fn read_before(block_id: i64, merchant_number: i64) -> BlockReadBefore {
        BlockReadBefore {
            block_id,
            merchant_number,
            cause: "STAFF".to_owned(),
            opened_at: "2026-12-24T00:00:00Z".to_owned(),
        }
    }

    #[test]
    fn a_control_is_adopted_again_only_under_a_stop_of_every_merchant_by_staff() {
        let stopped = control(vec![block(1, None, "STAFF")]);
        assert_eq!(stopped.adopted_again_as(ADOPTED), Ok(()));

        for held_otherwise in [
            vec![],
            vec![block(1, None, "LEDGER")],
            vec![block(1, None, "EVIDENCE_GAP")],
            vec![block(1, Some("1009001"), "STAFF")],
        ] {
            assert_eq!(
                control(held_otherwise).adopted_again_as(ADOPTED),
                Err(NotAdoptedAgainFor::PayoutsNotStopped)
            );
        }
    }

    #[test]
    fn a_control_names_the_first_thing_that_keeps_it_from_being_adopted_again() {
        let stopped = control(vec![block(1, None, "STAFF")]);
        assert_eq!(
            stopped.adopted_again_as("another"),
            Err(NotAdoptedAgainFor::AnotherIncarnation)
        );
        let not_enforced = MoneyControl {
            enforced: false,
            evidence_read_at: None,
            ..stopped.clone()
        };
        assert_eq!(
            not_enforced.adopted_again_as(ADOPTED),
            Err(NotAdoptedAgainFor::NotEnforced)
        );
        let not_reconciled = MoneyControl {
            evidence_read_at: None,
            ..stopped
        };
        assert_eq!(
            not_reconciled.adopted_again_as(ADOPTED),
            Err(NotAdoptedAgainFor::NoReconciliation)
        );
    }

    #[test]
    fn a_stop_is_put_back_by_the_number_of_its_merchant_whatever_its_block() {
        let now = control(vec![
            block(1, None, "STAFF"),
            block(40, Some("01009001"), "STAFF"),
            block(41, Some("1009003"), "LEDGER"),
        ]);

        assert_eq!(
            now.merchants_not_stopped_again(&[
                read_before(4, 1_009_001),
                read_before(41, 1_009_002),
                read_before(5, 1_009_003),
                read_before(6, 1_009_002),
            ]),
            [1_009_002]
        );
        assert_eq!(now.merchants_not_stopped_again(&[]), Vec::<i64>::new());
    }
}
