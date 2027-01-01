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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitCommand {
    pub key: RequestId,
    pub merchant: MembershipId,
    pub own: Option<i64>,
    pub seen: Option<i64>,
    pub by: Reason,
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
