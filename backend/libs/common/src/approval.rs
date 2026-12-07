#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tiers {
    second_person_above: i64,
    admin_above: i64,
    alone_daily_limit: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Needed {
    Alone,
    SecondPerson,
    SecondPersonAndAdmin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Amount,
    AloneLimitReached,
    AloneBookUnanswered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AloneToday {
    Total(i64),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub staff: String,
    pub as_admin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalRefused {
    OwnRequest,
    AlreadyApproved,
}

impl Tiers {
    pub fn new(second_person_above: i64, admin_above: i64, alone_daily_limit: i64) -> Option<Self> {
        (0 <= second_person_above && second_person_above <= admin_above && alone_daily_limit >= 0)
            .then_some(Self {
                second_person_above,
                admin_above,
                alone_daily_limit,
            })
    }

    pub fn second_person_above(self) -> i64 {
        self.second_person_above
    }

    pub fn admin_above(self) -> i64 {
        self.admin_above
    }

    pub fn alone_daily_limit(self) -> i64 {
        self.alone_daily_limit
    }

    pub fn by_amount(self, amount: i64) -> Needed {
        if amount > self.admin_above {
            Needed::SecondPersonAndAdmin
        } else if amount > self.second_person_above {
            Needed::SecondPerson
        } else {
            Needed::Alone
        }
    }

    pub fn needed(self, amount: i64, alone_today: AloneToday) -> (Needed, Why) {
        match (self.by_amount(amount), alone_today) {
            (Needed::Alone, AloneToday::Unknown) => {
                (Needed::SecondPerson, Why::AloneBookUnanswered)
            }
            (Needed::Alone, AloneToday::Total(total)) if !self.may_act_alone(total) => {
                (Needed::SecondPerson, Why::AloneLimitReached)
            }
            (needed, _) => (needed, Why::Amount),
        }
    }

    pub fn may_act_alone(self, alone_today: i64) -> bool {
        alone_today <= self.alone_daily_limit
    }
}

impl Needed {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alone => "ALONE",
            Self::SecondPerson => "SECOND_PERSON",
            Self::SecondPersonAndAdmin => "SECOND_PERSON_AND_ADMIN",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Alone, Self::SecondPerson, Self::SecondPersonAndAdmin]
            .into_iter()
            .find(|needed| needed.as_str() == name)
    }
}

impl Why {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Amount => "AMOUNT",
            Self::AloneLimitReached => "ALONE_LIMIT_REACHED",
            Self::AloneBookUnanswered => "ALONE_BOOK_UNANSWERED",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Amount,
            Self::AloneLimitReached,
            Self::AloneBookUnanswered,
        ]
        .into_iter()
        .find(|why| why.as_str() == name)
    }
}

pub fn may_approve(
    requested_by: &str,
    earlier: &[Approval],
    approver: &str,
) -> Result<(), ApprovalRefused> {
    let approver = approver.trim();
    if approver == requested_by.trim() {
        Err(ApprovalRefused::OwnRequest)
    } else if earlier
        .iter()
        .any(|approval| approval.staff.trim() == approver)
    {
        Err(ApprovalRefused::AlreadyApproved)
    } else {
        Ok(())
    }
}

pub fn satisfied(needed: Needed, requested_by: &str, approvals: &[Approval]) -> bool {
    let mut others: Vec<&Approval> = Vec::new();
    for approval in approvals {
        if approval.staff.trim() != requested_by.trim()
            && !others
                .iter()
                .any(|other| other.staff.trim() == approval.staff.trim())
        {
            others.push(approval);
        }
    }
    match needed {
        Needed::Alone => true,
        Needed::SecondPerson => !others.is_empty(),
        Needed::SecondPersonAndAdmin => {
            others.len() >= 2 && others.iter().any(|approval| approval.as_admin)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner_tiers() -> Tiers {
        Tiers::new(100_000, 1_000_000, 1_000_000).unwrap()
    }

    fn by(staff: &str, as_admin: bool) -> Approval {
        Approval {
            staff: staff.to_owned(),
            as_admin,
        }
    }

    #[test]
    fn tiers_go_up_and_are_never_negative() {
        assert!(Tiers::new(100_000, 1_000_000, 1_000_000).is_some());
        assert!(Tiers::new(0, 0, 0).is_some());
        assert_eq!(Tiers::new(1_000_001, 1_000_000, 1_000_000), None);
        assert_eq!(Tiers::new(-1, 1_000_000, 1_000_000), None);
        assert_eq!(Tiers::new(100_000, 1_000_000, -1), None);
    }

    #[test]
    fn the_amount_picks_the_tier_at_its_bounds() {
        let tiers = owner_tiers();
        assert_eq!(tiers.by_amount(1), Needed::Alone);
        assert_eq!(tiers.by_amount(100_000), Needed::Alone);
        assert_eq!(tiers.by_amount(100_001), Needed::SecondPerson);
        assert_eq!(tiers.by_amount(1_000_000), Needed::SecondPerson);
        assert_eq!(tiers.by_amount(1_000_001), Needed::SecondPersonAndAdmin);
    }

    #[test]
    fn an_operator_who_acted_alone_on_more_than_the_limit_today_needs_a_second_person_for_any_amount()
     {
        let tiers = owner_tiers();
        assert_eq!(
            tiers.needed(1, AloneToday::Total(1_000_000)),
            (Needed::Alone, Why::Amount)
        );
        assert_eq!(
            tiers.needed(1, AloneToday::Total(1_000_001)),
            (Needed::SecondPerson, Why::AloneLimitReached)
        );
        assert_eq!(
            tiers.needed(100_001, AloneToday::Total(1_000_001)),
            (Needed::SecondPerson, Why::Amount)
        );
        assert_eq!(
            tiers.needed(1_000_001, AloneToday::Total(5_000_000)),
            (Needed::SecondPersonAndAdmin, Why::Amount)
        );
        assert!(tiers.may_act_alone(1_000_000));
        assert!(!tiers.may_act_alone(1_000_001));
    }

    #[test]
    fn an_unknown_total_of_the_day_needs_a_second_person() {
        let tiers = owner_tiers();
        assert_eq!(
            tiers.needed(1, AloneToday::Unknown),
            (Needed::SecondPerson, Why::AloneBookUnanswered)
        );
        assert_eq!(
            tiers.needed(1_000_001, AloneToday::Unknown),
            (Needed::SecondPersonAndAdmin, Why::Amount)
        );
    }

    #[test]
    fn nobody_approves_their_own_request_or_the_same_request_twice() {
        assert_eq!(
            may_approve("kim", &[], "kim"),
            Err(ApprovalRefused::OwnRequest)
        );
        assert_eq!(
            may_approve("kim", &[by("lee", false)], "lee"),
            Err(ApprovalRefused::AlreadyApproved)
        );
        assert_eq!(may_approve("kim", &[by("lee", false)], "park"), Ok(()));
        assert_eq!(
            may_approve(" kim", &[], "kim "),
            Err(ApprovalRefused::OwnRequest)
        );
    }

    #[test]
    fn a_second_person_is_anyone_but_the_requester() {
        assert!(!satisfied(Needed::SecondPerson, "kim", &[]));
        assert!(!satisfied(Needed::SecondPerson, "kim", &[by("kim", true)]));
        assert!(satisfied(Needed::SecondPerson, "kim", &[by("lee", false)]));
        assert!(satisfied(Needed::SecondPerson, "kim", &[by("lee", true)]));
        assert!(satisfied(Needed::Alone, "kim", &[]));
    }

    #[test]
    fn above_the_admin_tier_two_people_besides_the_requester_approve_and_one_of_them_as_admin() {
        let needed = Needed::SecondPersonAndAdmin;
        assert!(!satisfied(needed, "kim", &[by("lee", false)]));
        assert!(!satisfied(needed, "kim", &[by("lee", true)]));
        assert!(!satisfied(
            needed,
            "kim",
            &[by("lee", false), by("park", false)]
        ));
        assert!(!satisfied(
            needed,
            "kim",
            &[by("lee", true), by("lee", false)]
        ));
        assert!(!satisfied(
            needed,
            "kim",
            &[by("kim", true), by("lee", false)]
        ));
        assert!(satisfied(
            needed,
            "kim",
            &[by("lee", false), by("park", true)]
        ));
        assert!(satisfied(
            needed,
            "kim",
            &[by("lee", true), by("park", true)]
        ));
    }
}
