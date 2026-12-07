use std::time::Duration;

use crate::domain::{
    ACCOUNT_CHECK, ACCOUNT_CHECK_REASON, AccountAction, AccountCheck, BY_THIS_SERVICE, ChangedBy,
    Edit, Field, FieldChange, INSIDE_THE_NETWORK, MemberPage, Membership, MembershipId,
    PageRequest, PendingAccount, Profile, RecordedChange, SIGN_UP_UNDONE, SIGN_UP_UNDONE_REASON,
    Search, SignUp, StoredMember,
};

#[derive(Debug, PartialEq, Eq)]
pub struct StoreFailed;

#[derive(Debug, PartialEq, Eq)]
pub enum AccountsFailed {
    Refused {
        error: &'static str,
        message: String,
    },
    NotAvailable,
    OutcomeUnknown,
    RefuseTheService,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    Accounts(AccountsFailed),
    StoreFailed,
    EmailUnreadable,
    NothingToChange,
    CorporateByStaff,
    NotPending,
}

impl From<StoreFailed> for Failed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<AccountsFailed> for Failed {
    fn from(failed: AccountsFailed) -> Self {
        Self::Accounts(failed)
    }
}

pub trait Members {
    fn add(
        &self,
        member: &StoredMember,
        changes: &[FieldChange],
        by: &ChangedBy,
    ) -> impl Future<Output = Result<MembershipId, StoreFailed>> + Send;

    fn remove(
        &self,
        id: MembershipId,
        changes: &[FieldChange],
        by: &ChangedBy,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn find(
        &self,
        id: MembershipId,
    ) -> impl Future<Output = Result<Option<Membership>, StoreFailed>> + Send;

    fn change<C>(
        &self,
        id: MembershipId,
        member: &StoredMember,
        changes_from: C,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<Option<bool>, StoreFailed>> + Send
    where
        C: FnOnce(&Membership) -> Vec<FieldChange> + Send;

    fn changes_of(
        &self,
        id: MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<RecordedChange>, StoreFailed>> + Send;

    fn at_address(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Vec<Membership>, StoreFailed>> + Send;

    fn merchants(&self) -> impl Future<Output = Result<Vec<Membership>, StoreFailed>> + Send;

    fn named_like(
        &self,
        name: &str,
        page: PageRequest,
    ) -> impl Future<Output = Result<(Vec<Membership>, i64), StoreFailed>> + Send;

    fn account_made(
        &self,
        id: MembershipId,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn pending(
        &self,
        id: MembershipId,
    ) -> impl Future<Output = Result<Option<Membership>, StoreFailed>> + Send;

    fn pending_accounts(
        &self,
    ) -> impl Future<Output = Result<Vec<PendingAccount>, StoreFailed>> + Send;

    fn due_pending_accounts(
        &self,
        after: Duration,
        attempts: i32,
    ) -> impl Future<Output = Result<Vec<MembershipId>, StoreFailed>> + Send;

    fn settle_pending(
        &self,
        id: MembershipId,
        action: AccountAction,
        check: AccountCheck,
        undone: &[FieldChange],
        by: &ChangedBy,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;
}

pub trait Encryption {
    fn seal(&self, plain: &str) -> String;

    fn open(&self, sealed: &str) -> Option<String>;
}

pub trait CustomerAccounts {
    fn create(
        &self,
        membership_id: &str,
        sign_up: &SignUp,
    ) -> impl Future<Output = Result<(), AccountsFailed>> + Send;

    fn has_account(
        &self,
        membership_id: &str,
    ) -> impl Future<Output = Result<bool, AccountsFailed>> + Send;

    fn change(
        &self,
        membership_id: &str,
        email: &str,
        name: &str,
    ) -> impl Future<Output = Result<(), AccountsFailed>> + Send;
}

fn checked_by_this_service() -> ChangedBy {
    ChangedBy::System {
        code: ACCOUNT_CHECK,
        reason: ACCOUNT_CHECK_REASON,
        service: crate::NAME.to_owned(),
        proof: BY_THIS_SERVICE,
    }
}

fn undone_by_this_service() -> ChangedBy {
    ChangedBy::System {
        code: SIGN_UP_UNDONE,
        reason: SIGN_UP_UNDONE_REASON,
        service: crate::NAME.to_owned(),
        proof: BY_THIS_SERVICE,
    }
}

pub fn signed_up_inside(reason: &'static str, service: &str, proof: &'static str) -> ChangedBy {
    ChangedBy::System {
        code: INSIDE_THE_NETWORK,
        reason,
        service: service.to_owned(),
        proof,
    }
}

fn profile_of(member: &StoredMember) -> Profile {
    Profile {
        name: Some(member.name.clone()),
        email: Some(member.sealed_email.clone()),
        address: Some(member.address.clone()),
        valid: member.valid,
        corp: member.corp,
    }
}

fn profile_of_membership(member: &Membership) -> Profile {
    Profile {
        name: member.name.clone(),
        email: member.email.clone(),
        address: member.address.clone(),
        valid: member.valid,
        corp: member.corp,
    }
}

pub struct MembershipService<M, E, A> {
    members: M,
    encryption: E,
    accounts: A,
}

impl<M, E, A> MembershipService<M, E, A>
where
    M: Members + Sync,
    E: Encryption + Sync,
    A: CustomerAccounts + Sync,
{
    pub fn new(members: M, encryption: E, accounts: A) -> Self {
        Self {
            members,
            encryption,
            accounts,
        }
    }

    pub async fn register(&self, sign_up: SignUp, by: ChangedBy) -> Result<Membership, Failed> {
        let stored = StoredMember {
            name: sign_up.name.clone(),
            sealed_email: self.encryption.seal(&sign_up.email),
            address: sign_up.address.clone(),
            valid: true,
            corp: sign_up.corp,
        };
        let first = profile_of(&stored);
        let id = self
            .members
            .add(&stored, &first.changes_from(None), &by)
            .await?;
        let undone = first.removed();
        let named = id.to_string();
        match self.accounts.create(&named, &sign_up).await {
            Ok(()) => {}
            Err(AccountsFailed::OutcomeUnknown) => {
                let created = self
                    .accounts
                    .has_account(&named)
                    .await
                    .map_err(|_| AccountsFailed::OutcomeUnknown)?;
                if !created {
                    self.members
                        .remove(id, &undone, &undone_by_this_service())
                        .await?;
                    return Err(AccountsFailed::NotAvailable.into());
                }
            }
            Err(failed) => {
                self.members
                    .remove(id, &undone, &undone_by_this_service())
                    .await?;
                return Err(failed.into());
            }
        }
        self.members.account_made(id).await?;
        Ok(Membership {
            id,
            name: Some(sign_up.name),
            email: Some(sign_up.email),
            address: Some(sign_up.address),
            valid: true,
            corp: sign_up.corp,
        })
    }

    pub async fn pending_accounts(&self) -> Result<Vec<PendingAccount>, StoreFailed> {
        self.members.pending_accounts().await
    }

    pub async fn check_pending_accounts(
        &self,
        after: Duration,
        attempts: i32,
    ) -> Result<usize, StoreFailed> {
        for id in self.members.due_pending_accounts(after, attempts).await? {
            if let Err(Failed::StoreFailed) = self
                .check_account(id, AccountAction::Check, &checked_by_this_service())
                .await
            {
                return Err(StoreFailed);
            }
        }
        Ok(self
            .members
            .pending_accounts()
            .await?
            .iter()
            .filter(|pending| pending.checks >= attempts)
            .count())
    }

    pub async fn check_account_again(
        &self,
        id: MembershipId,
        by: ChangedBy,
    ) -> Result<AccountCheck, Failed> {
        self.check_account(id, AccountAction::CheckAgain, &by).await
    }

    async fn check_account(
        &self,
        id: MembershipId,
        action: AccountAction,
        by: &ChangedBy,
    ) -> Result<AccountCheck, Failed> {
        let member = self.members.pending(id).await?.ok_or(Failed::NotPending)?;
        let check = match self.accounts.has_account(&id.to_string()).await {
            Ok(true) => AccountCheck::Created,
            Ok(false) => AccountCheck::Missing,
            Err(_) => AccountCheck::NotAnswered,
        };
        let undone = profile_of_membership(&member).removed();
        let undone_by = match by {
            ChangedBy::System { .. } => undone_by_this_service(),
            _ => by.clone(),
        };
        let by = if check == AccountCheck::Missing {
            &undone_by
        } else {
            by
        };
        if !self
            .members
            .settle_pending(id, action, check, &undone, by)
            .await?
        {
            return Err(Failed::NotPending);
        }
        if check == AccountCheck::NotAnswered {
            return Err(AccountsFailed::NotAvailable.into());
        }
        Ok(check)
    }

    pub async fn modify(&self, edit: Edit, by: ChangedBy) -> Result<(Edit, bool), Failed> {
        let id = MembershipId::parse(&edit.membership_id);
        if by == ChangedBy::Member
            && let Some(id) = id
            && let Some(stored) = self.members.find(id).await?
            && stored.corp != edit.corp
        {
            return Err(Failed::CorporateByStaff);
        }
        self.accounts
            .change(&edit.membership_id, &edit.email, &edit.name)
            .await?;
        let id = id.ok_or(Failed::NothingToChange)?;
        let member = StoredMember {
            name: edit.name.clone(),
            sealed_email: self.encryption.seal(&edit.email),
            address: edit.address.clone(),
            valid: true,
            corp: edit.corp,
        };
        let after = profile_of(&member);
        let changes_from = |before: &Membership| {
            let opened = Profile {
                email: before
                    .email
                    .as_deref()
                    .and_then(|sealed| self.encryption.open(sealed)),
                ..profile_of_membership(before)
            };
            let unsealed = Profile {
                email: Some(edit.email.clone()),
                valid: before.valid,
                ..after.clone()
            };
            unsealed
                .changes_from(Some(&opened))
                .into_iter()
                .map(|change| match change.field {
                    Field::Email => FieldChange {
                        before: before.email.clone(),
                        after: after.email.clone(),
                        ..change
                    },
                    _ => change,
                })
                .collect()
        };
        let valid = self
            .members
            .change(id, &member, changes_from, &by)
            .await?
            .ok_or(Failed::NothingToChange)?;
        Ok((edit, valid))
    }

    pub async fn changes(
        &self,
        id: MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Option<Vec<RecordedChange>>, Failed> {
        if self.members.find(id).await?.is_none() {
            return Ok(None);
        }
        self.members
            .changes_of(id, before, limit)
            .await?
            .into_iter()
            .map(|recorded| self.opened_change(recorded))
            .collect::<Result<_, _>>()
            .map(Some)
    }

    fn opened_change(&self, recorded: RecordedChange) -> Result<RecordedChange, Failed> {
        if recorded.change.field != Field::Email {
            return Ok(recorded);
        }
        let open = |sealed: Option<String>| {
            sealed
                .map(|sealed| self.encryption.open(&sealed).ok_or(Failed::EmailUnreadable))
                .transpose()
        };
        let change = FieldChange {
            before: open(recorded.change.before.clone())?,
            after: open(recorded.change.after.clone())?,
            ..recorded.change
        };
        Ok(RecordedChange { change, ..recorded })
    }

    pub async fn find(&self, id: MembershipId) -> Result<Option<Membership>, Failed> {
        match self.members.find(id).await? {
            Some(member) => self.opened(member).map(Some),
            None => Ok(None),
        }
    }

    pub async fn public(&self, id: MembershipId) -> Result<Option<Membership>, StoreFailed> {
        Ok(self.members.find(id).await?.filter(|member| member.valid))
    }

    pub async fn merchants(&self) -> Result<Vec<Membership>, StoreFailed> {
        self.members.merchants().await
    }

    pub async fn at_address(&self, address: &str) -> Result<Vec<Membership>, Failed> {
        self.members
            .at_address(address)
            .await?
            .into_iter()
            .map(|member| self.opened(member))
            .collect()
    }

    pub async fn list(&self, search: Search, page: PageRequest) -> Result<MemberPage, StoreFailed> {
        let (members, total) = match search {
            Search::Everyone => self.members.named_like("", page).await?,
            Search::Name(name) => self.members.named_like(&name, page).await?,
            Search::Id(id) => {
                let found: Vec<Membership> = match id {
                    Some(id) => self.members.find(id).await?.into_iter().collect(),
                    None => Vec::new(),
                };
                let total = i64::try_from(found.len()).expect("one member at most");
                (if page.page == 0 { found } else { Vec::new() }, total)
            }
        };
        Ok(MemberPage {
            members,
            page: page.page,
            size: page.size,
            total,
        })
    }

    fn opened(&self, member: Membership) -> Result<Membership, Failed> {
        let email = member
            .email
            .as_deref()
            .and_then(|sealed| self.encryption.open(sealed))
            .ok_or(Failed::EmailUnreadable)?;
        Ok(Membership {
            email: Some(email),
            ..member
        })
    }
}
