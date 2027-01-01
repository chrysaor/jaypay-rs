use std::collections::BTreeMap;

use super::{MembershipId, MoneyControl};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PayoutsInDoubt {
    first_finding: BTreeMap<Option<i64>, i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopDue {
    pub merchant: Option<i64>,
    pub finding: i64,
}

impl PayoutsInDoubt {
    pub fn of(named: impl IntoIterator<Item = (Option<i64>, i64)>) -> Self {
        let mut first_finding = BTreeMap::new();
        for (merchant, finding) in named {
            first_finding
                .entry(merchant)
                .and_modify(|first: &mut i64| *first = finding.min(*first))
                .or_insert(finding);
        }
        Self { first_finding }
    }

    pub fn of_every_merchant(&self) -> bool {
        self.first_finding.contains_key(&None)
    }

    pub fn of_merchant(&self, merchant: &MembershipId) -> bool {
        self.of_every_merchant() || self.first_finding.contains_key(&Some(merchant.number()))
    }

    pub fn stops_due(&self, control: &MoneyControl) -> Vec<StopDue> {
        let stopped: Vec<Option<i64>> = stops_of_the_check(control)
            .map(|(_, merchant)| merchant)
            .collect();
        self.first_finding
            .iter()
            .filter(|(merchant, _)| !stopped.contains(merchant))
            .map(|(merchant, finding)| StopDue {
                merchant: *merchant,
                finding: *finding,
            })
            .collect()
    }

    pub fn lifts_due(&self, control: &MoneyControl) -> Vec<i64> {
        stops_of_the_check(control)
            .filter(|(_, merchant)| !self.first_finding.contains_key(merchant))
            .map(|(block_id, _)| block_id)
            .collect()
    }
}

fn stops_of_the_check(control: &MoneyControl) -> impl Iterator<Item = (i64, Option<i64>)> {
    control
        .blocks
        .iter()
        .filter(|block| block.by_the_payment_check())
        .filter_map(|block| match &block.merchant_id {
            None => Some((block.block_id, None)),
            Some(merchant) => Some((block.block_id, Some(merchant.parse().ok()?))),
        })
}

#[cfg(test)]
mod tests {
    use super::super::ControlBlock;
    use super::*;

    fn block(block_id: i64, cause: &str, merchant: Option<i64>) -> ControlBlock {
        ControlBlock {
            block_id,
            scope: merchant.map_or("GLOBAL", |_| "MERCHANT").to_owned(),
            merchant_id: merchant.map(|merchant| merchant.to_string()),
            cause: cause.to_owned(),
            opened_at: "2027-01-02T00:00:00Z".to_owned(),
            staff: None,
            reason_code: None,
            reason: None,
            reference: None,
        }
    }

    fn control(blocks: Vec<ControlBlock>) -> MoneyControl {
        MoneyControl {
            incarnation: "the one".to_owned(),
            revision: 7,
            enforced: true,
            activation: None,
            evidence_max_age_seconds: None,
            evidence_read_at: None,
            runs_past_their_deadline: 0,
            blocks,
        }
    }

    fn due(merchant: Option<i64>, finding: i64) -> StopDue {
        StopDue { merchant, finding }
    }

    #[test]
    fn a_merchant_in_doubt_gets_one_stop_that_names_its_first_finding() {
        let in_doubt = PayoutsInDoubt::of([(Some(42), 9), (Some(42), 3), (Some(7), 5), (None, 11)]);

        assert_eq!(
            in_doubt.stops_due(&control(vec![])),
            [due(None, 11), due(Some(7), 5), due(Some(42), 3)]
        );
    }

    #[test]
    fn a_stop_of_another_cause_is_no_stop_of_the_check_and_is_never_lifted_for_it() {
        let control = control(vec![
            block(1, "STAFF", Some(42)),
            block(2, "LEDGER", None),
            block(3, "EVIDENCE_GAP", None),
        ]);

        assert_eq!(
            PayoutsInDoubt::of([(Some(42), 3)]).stops_due(&control),
            [due(Some(42), 3)]
        );
        assert!(PayoutsInDoubt::default().lifts_due(&control).is_empty());
    }

    #[test]
    fn what_is_open_already_is_left_and_what_no_finding_names_any_more_is_lifted() {
        let control = control(vec![
            block(1, "PAYMENT_CHECK", Some(42)),
            block(2, "PAYMENT_CHECK", Some(7)),
            block(3, "PAYMENT_CHECK", None),
        ]);
        let in_doubt = PayoutsInDoubt::of([(Some(42), 3)]);

        assert!(in_doubt.stops_due(&control).is_empty());
        assert_eq!(in_doubt.lifts_due(&control), [2, 3]);
    }

    #[test]
    fn a_finding_without_a_merchant_puts_every_merchant_in_doubt() {
        let merchant = MembershipId::parse("42").unwrap();
        let other = MembershipId::parse("7").unwrap();

        assert!(PayoutsInDoubt::of([(None, 1)]).of_merchant(&merchant));
        let one = PayoutsInDoubt::of([(Some(42), 1)]);
        assert!(one.of_merchant(&merchant));
        assert!(!one.of_merchant(&other));
        assert!(!one.of_every_merchant());
    }
}
