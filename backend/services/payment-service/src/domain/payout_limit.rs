use time::OffsetDateTime;

use super::{Currency, MembershipId, Reason, RequestId, payout_batch::BATCH_BEING_MADE};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutLimit {
    pub merchant: MembershipId,
    pub currency: Currency,
    pub applied: i64,
    pub own: Option<i64>,
    pub default: i64,
    pub largest_by_one_person: i64,
    pub smaller_total: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutWait {
    pub reason: String,
    pub since: OffsetDateTime,
    pub amount: i64,
    pub noted_at: OffsetDateTime,
}

impl PayoutWait {
    pub fn is_stuck(&self) -> bool {
        self.reason != BATCH_BEING_MADE
    }
}

const A_SIGN_IN_IS_FRESH_FOR_SECONDS: i64 = 300;
const THE_CLOCKS_MAY_DIFFER_BY_SECONDS: i64 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    Fresh,
    NotFresh,
}

impl SignIn {
    pub fn judged(signed_in_at: Option<i64>, now: OffsetDateTime) -> Self {
        let fresh = -THE_CLOCKS_MAY_DIFFER_BY_SECONDS..=A_SIGN_IN_IS_FRESH_FOR_SECONDS;
        match signed_in_at.and_then(|second| now.unix_timestamp().checked_sub(second)) {
            Some(age) if fresh.contains(&age) => Self::Fresh,
            _ => Self::NotFresh,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitCommand {
    pub key: RequestId,
    pub merchant: MembershipId,
    pub own: Option<i64>,
    pub seen: Option<i64>,
    pub by: Reason,
    pub sign_in: SignIn,
}

impl LimitCommand {
    pub fn raises_what_applies(&self, default: i64) -> bool {
        self.own.unwrap_or(default) > self.seen.unwrap_or(default)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeByOnePerson {
    pub number: i64,
    pub key: String,
    pub merchant: MembershipId,
    pub currency: Currency,
    pub own_before: Option<i64>,
    pub own_after: Option<i64>,
    pub default_then: i64,
    pub staff: String,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub changed_at: String,
}

impl ChangeByOnePerson {
    pub fn is_of(&self, command: &LimitCommand) -> bool {
        self.key == command.key.as_str()
            && self.merchant.number() == command.merchant.number()
            && self.own_after == command.own
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeByTwoLogins {
    pub key: String,
    pub version: i64,
    pub merchant: MembershipId,
    pub currency: Currency,
    pub own_before: Option<i64>,
    pub own_after: i64,
    pub requested_by: String,
    pub approved_by: String,
    pub reason: String,
    pub reference: String,
    pub changed_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LimitChange {
    OnePerson(ChangeByOnePerson),
    TwoLogins(ChangeByTwoLogins),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitChangesAsked {
    pub merchant: Option<MembershipId>,
    pub before: Option<String>,
    pub size: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitChanges {
    pub changes: Vec<LimitChange>,
    pub next_before: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_799_107_800;

    fn at(second: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(second).unwrap()
    }

    fn signed_in(seconds_ago: i64) -> SignIn {
        SignIn::judged(Some(NOW - seconds_ago), at(NOW))
    }

    fn command(own: Option<i64>, seen: Option<i64>) -> LimitCommand {
        LimitCommand {
            key: RequestId::parse("limit-1").unwrap(),
            merchant: MembershipId::parse("1009001").unwrap(),
            own,
            seen,
            by: Reason {
                code: crate::domain::ReasonCode::Other,
                note: "A reason".to_owned(),
                reference: None,
                staff: "manager-kim".to_owned(),
            },
            sign_in: SignIn::NotFresh,
        }
    }

    #[test]
    fn a_sign_in_is_fresh_up_to_and_with_the_three_hundredth_second() {
        assert_eq!(signed_in(0), SignIn::Fresh);
        assert_eq!(signed_in(299), SignIn::Fresh);
        assert_eq!(signed_in(300), SignIn::Fresh);
        assert_eq!(signed_in(301), SignIn::NotFresh);
        assert_eq!(signed_in(28_800), SignIn::NotFresh);
        assert_eq!(
            SignIn::judged(Some(NOW - 300), at(NOW) + time::Duration::milliseconds(999)),
            SignIn::Fresh
        );
    }

    #[test]
    fn a_sign_in_that_is_not_told_or_lies_ahead_of_the_clock_is_not_fresh() {
        assert_eq!(SignIn::judged(None, at(NOW)), SignIn::NotFresh);
        assert_eq!(signed_in(-1), SignIn::Fresh);
        assert_eq!(signed_in(-5), SignIn::Fresh);
        assert_eq!(signed_in(-6), SignIn::NotFresh);
        assert_eq!(signed_in(-3_600), SignIn::NotFresh);
        assert_eq!(SignIn::judged(Some(i64::MAX), at(NOW)), SignIn::NotFresh);
        assert_eq!(SignIn::judged(Some(i64::MIN), at(NOW)), SignIn::NotFresh);
        assert_eq!(SignIn::judged(Some(0), at(NOW)), SignIn::NotFresh);
    }

    #[test]
    fn a_change_raises_when_more_applies_after_it_than_the_limit_it_expects() {
        let default = 5_000;
        for (own, seen, raises) in [
            (Some(5_001), None, true),
            (Some(5_000), None, false),
            (Some(4_999), None, false),
            (Some(20_001), Some(20_000), true),
            (Some(20_000), Some(20_000), false),
            (Some(19_999), Some(20_000), false),
            (None, Some(4_999), true),
            (None, Some(5_000), false),
            (None, Some(5_001), false),
            (None, None, false),
            (Some(i64::MAX), Some(i64::MAX - 1), true),
        ] {
            assert_eq!(
                command(own, seen).raises_what_applies(default),
                raises,
                "{own:?} after {seen:?}"
            );
        }
    }
}
