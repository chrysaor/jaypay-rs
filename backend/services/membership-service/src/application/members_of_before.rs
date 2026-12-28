use super::StoreFailed;
use crate::domain::{ChangedBy, Field, FieldChange, MembershipId, StaffReason};

pub const CONFIRMED_ON_THE_SECOND_CHECK: &str = "BANK_ACCOUNT_CONFIRMED_ON_THE_SECOND_CHECK";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoSuchAccount,
    AccountSuspended,
    HolderMismatch,
    CompanyAccount,
}

impl Refusal {
    pub const ALL: [Self; 4] = [
        Self::NoSuchAccount,
        Self::AccountSuspended,
        Self::HolderMismatch,
        Self::CompanyAccount,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::NoSuchAccount => "NO_SUCH_ACCOUNT",
            Self::AccountSuspended => "ACCOUNT_SUSPENDED",
            Self::HolderMismatch => "HOLDER_MISMATCH",
            Self::CompanyAccount => "COMPANY_ACCOUNT",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|refusal| refusal.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    Confirmed,
    NoBankAccount,
    Refused(Refusal),
    NotAnswered,
}

impl Finding {
    pub fn name(self) -> &'static str {
        match self {
            Self::Confirmed => "CONFIRMED",
            Self::NoBankAccount => "NO_BANK_ACCOUNT",
            Self::Refused(refusal) => refusal.name(),
            Self::NotAnswered => "NOT_ANSWERED",
        }
    }

    fn turns_off(self) -> bool {
        matches!(self, Self::NoBankAccount | Self::Refused(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turned {
    Not,
    Off,
    OffAndValidAgain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    pub id: MembershipId,
    pub finding: Finding,
    pub turned: Turned,
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub members: Vec<Checked>,
    pub next_after: Option<MembershipId>,
}

pub trait ValidMembers {
    fn after(
        &self,
        after: Option<MembershipId>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<MembershipId>, StoreFailed>> + Send;

    fn turn(
        &self,
        id: MembershipId,
        change: &FieldChange,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;
}

pub trait BankAccounts {
    fn current_account_of(&self, id: MembershipId) -> impl Future<Output = Finding> + Send;
}

pub struct MembersOfBefore<M, B> {
    members: M,
    bank: B,
}

fn valid_becomes(valid: bool) -> FieldChange {
    FieldChange {
        field: Field::Valid,
        before: Some((!valid).to_string()),
        after: Some(valid.to_string()),
    }
}

fn asked_by(staff: &StaffReason, found: &str) -> ChangedBy {
    ChangedBy::Staff(StaffReason {
        note: format!("{found}: {}", staff.note),
        ..staff.clone()
    })
}

impl<M, B> MembersOfBefore<M, B>
where
    M: ValidMembers + Sync,
    B: BankAccounts + Sync,
{
    pub fn new(members: M, bank: B) -> Self {
        Self { members, bank }
    }

    pub async fn count(&self, after: Option<MembershipId>, size: i64) -> Result<Page, StoreFailed> {
        self.check(after, size, None).await
    }

    pub async fn bring_in_line(
        &self,
        after: Option<MembershipId>,
        size: i64,
        staff: &StaffReason,
    ) -> Result<Page, StoreFailed> {
        self.check(after, size, Some(staff)).await
    }

    async fn check(
        &self,
        after: Option<MembershipId>,
        size: i64,
        staff: Option<&StaffReason>,
    ) -> Result<Page, StoreFailed> {
        let mut valid = self.members.after(after, size.saturating_add(1)).await?;
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        let more = valid.len() > size;
        valid.truncate(size);
        let mut members = Vec::with_capacity(valid.len());
        for id in valid.iter().copied() {
            let finding = self.bank.current_account_of(id).await;
            let turned = match staff {
                Some(staff) if finding.turns_off() => self.turn_off(id, finding, staff).await?,
                _ => Turned::Not,
            };
            members.push(Checked {
                id,
                finding,
                turned,
                valid: !finding.turns_off()
                    || turned == Turned::OffAndValidAgain
                    || staff.is_none(),
            });
        }
        Ok(Page {
            members,
            next_after: valid.last().copied().filter(|_| more),
        })
    }

    async fn turn_off(
        &self,
        id: MembershipId,
        finding: Finding,
        staff: &StaffReason,
    ) -> Result<Turned, StoreFailed> {
        let off = asked_by(staff, finding.name());
        if !self.members.turn(id, &valid_becomes(false), &off).await? {
            return Ok(Turned::Not);
        }
        if self.bank.current_account_of(id).await != Finding::Confirmed {
            return Ok(Turned::Off);
        }
        let on = asked_by(staff, CONFIRMED_ON_THE_SECOND_CHECK);
        self.members.turn(id, &valid_becomes(true), &on).await?;
        Ok(Turned::OffAndValidAgain)
    }
}
