pub mod members_of_before;

use std::time::Duration;

use time::OffsetDateTime;

use crate::domain::{
    ACCOUNT_CHECK, ACCOUNT_CHECK_REASON, AccountAction, AccountCheck, BANK_ACCOUNT_CONFIRMED,
    BANK_ACCOUNT_CONFIRMED_REASON, BY_THIS_SERVICE, ChangedBy, Edit, Field, FieldChange,
    INSIDE_THE_NETWORK, MemberPage, Membership, MembershipId, PageRequest, PendingAccount, Profile,
    RecordedChange, SIGN_UP_UNDONE, SIGN_UP_UNDONE_REASON, Search, SignUp, StoredMember,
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
pub enum AccountMade {
    New,
    Existing,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    Accounts(AccountsFailed),
    StoreFailed,
    EmailUnreadable,
    NoMember(MembershipId),
    CorporateByStaff,
    NotPending,
    SignUpInProgress,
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
    ) -> impl Future<Output = Result<(MembershipId, OffsetDateTime), StoreFailed>> + Send;

    fn remove(
        &self,
        id: MembershipId,
        since: OffsetDateTime,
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

    fn make_valid(
        &self,
        id: MembershipId,
        change: &FieldChange,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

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

    fn merchants_named(
        &self,
        name: Option<&str>,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Membership>, StoreFailed>> + Send;

    fn merchants_with(
        &self,
        ids: &[MembershipId],
    ) -> impl Future<Output = Result<Vec<Membership>, StoreFailed>> + Send;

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
    ) -> impl Future<Output = Result<Option<(Membership, OffsetDateTime)>, StoreFailed>> + Send;

    fn pending_members(
        &self,
    ) -> impl Future<Output = Result<Vec<(Membership, OffsetDateTime)>, StoreFailed>> + Send;

    fn resume<C>(
        &self,
        id: MembershipId,
        since: OffsetDateTime,
        member: &StoredMember,
        changes_from: C,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<Option<OffsetDateTime>, StoreFailed>> + Send
    where
        C: FnOnce(&Membership) -> Vec<FieldChange> + Send;

    fn pending_accounts(
        &self,
    ) -> impl Future<Output = Result<Vec<PendingAccount>, StoreFailed>> + Send;

    fn pending_accounts_after(
        &self,
        after: Option<(OffsetDateTime, MembershipId)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<PendingAccount>, StoreFailed>> + Send;

    fn pending_account_count(&self) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn due_pending_accounts(
        &self,
        after: Duration,
        attempts: i32,
    ) -> impl Future<Output = Result<Vec<MembershipId>, StoreFailed>> + Send;

    fn settle_pending(
        &self,
        id: MembershipId,
        since: OffsetDateTime,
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
    ) -> impl Future<Output = Result<AccountMade, AccountsFailed>> + Send;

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

fn told_of_a_confirmed_bank_account(service: &str, proof: &'static str) -> ChangedBy {
    ChangedBy::System {
        code: BANK_ACCOUNT_CONFIRMED,
        reason: BANK_ACCOUNT_CONFIRMED_REASON,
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
            valid: false,
            corp: sign_up.corp,
        };
        if let Some((pending, since)) = self.pending_with_email(&sign_up.email).await? {
            return self
                .sign_up_again(pending, since, sign_up, stored, by.signing_up_again())
                .await;
        }
        let first = profile_of(&stored);
        let (id, since) = self
            .members
            .add(&stored, &first.changes_from(None), &by)
            .await?;
        self.make_account(id, since, &sign_up, &first.removed())
            .await?;
        self.members.account_made(id).await?;
        Ok(member_of(id, sign_up, stored.valid))
    }

    async fn pending_with_email(
        &self,
        email: &str,
    ) -> Result<Option<(Membership, OffsetDateTime)>, StoreFailed> {
        let email = email.trim();
        Ok(self
            .members
            .pending_members()
            .await?
            .into_iter()
            .find(|(member, _)| {
                member
                    .email
                    .as_deref()
                    .and_then(|sealed| self.encryption.open(sealed))
                    .is_some_and(|opened| opened.trim().eq_ignore_ascii_case(email))
            }))
    }

    async fn sign_up_again(
        &self,
        pending: Membership,
        since: OffsetDateTime,
        sign_up: SignUp,
        stored: StoredMember,
        by: ChangedBy,
    ) -> Result<Membership, Failed> {
        let (id, valid) = (pending.id, pending.valid);
        let changes_from = |before: &Membership| self.changes_to(before, &stored, &sign_up.email);
        let since = self
            .members
            .resume(id, since, &stored, changes_from, &by)
            .await?
            .ok_or(Failed::SignUpInProgress)?;
        let undone = profile_of(&stored).removed();
        match self.make_account(id, since, &sign_up, &undone).await? {
            AccountMade::New => self.members.account_made(id).await?,
            AccountMade::Existing => {
                self.members
                    .settle_pending(
                        id,
                        since,
                        AccountAction::SignUpAgain,
                        AccountCheck::Existed,
                        &[],
                        &by,
                    )
                    .await?;
            }
        }
        Ok(member_of(id, sign_up, valid))
    }

    async fn make_account(
        &self,
        id: MembershipId,
        since: OffsetDateTime,
        sign_up: &SignUp,
        undone: &[FieldChange],
    ) -> Result<AccountMade, Failed> {
        let named = id.to_string();
        match self.accounts.create(&named, sign_up).await {
            Ok(made) => Ok(made),
            Err(AccountsFailed::OutcomeUnknown) => {
                let created = self
                    .accounts
                    .has_account(&named)
                    .await
                    .map_err(|_| AccountsFailed::OutcomeUnknown)?;
                if created {
                    return Ok(AccountMade::New);
                }
                self.members
                    .remove(id, since, undone, &undone_by_this_service())
                    .await?;
                Err(AccountsFailed::NotAvailable.into())
            }
            Err(failed) => {
                self.members
                    .remove(id, since, undone, &undone_by_this_service())
                    .await?;
                Err(failed.into())
            }
        }
    }

    fn changes_to(
        &self,
        before: &Membership,
        member: &StoredMember,
        email: &str,
    ) -> Vec<FieldChange> {
        let after = profile_of(member);
        let opened = Profile {
            email: before
                .email
                .as_deref()
                .and_then(|sealed| self.encryption.open(sealed)),
            ..profile_of_membership(before)
        };
        let unsealed = Profile {
            email: Some(email.to_owned()),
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
    }

    pub async fn pending_accounts_after(
        &self,
        after: Option<(OffsetDateTime, MembershipId)>,
        limit: i64,
    ) -> Result<(Vec<PendingAccount>, i64), StoreFailed> {
        let found = self.members.pending_accounts_after(after, limit).await?;
        Ok((found, self.members.pending_account_count().await?))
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
        let (member, since) = self.members.pending(id).await?.ok_or(Failed::NotPending)?;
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
            .settle_pending(id, since, action, check, &undone, by)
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
        let id = edit.membership_id;
        let stored = self.members.find(id).await?.ok_or(Failed::NoMember(id))?;
        if by == ChangedBy::Member && stored.corp != edit.corp {
            return Err(Failed::CorporateByStaff);
        }
        self.accounts
            .change(&id.to_string(), &edit.email, &edit.name)
            .await?;
        let member = StoredMember {
            name: edit.name.clone(),
            sealed_email: self.encryption.seal(&edit.email),
            address: edit.address.clone(),
            valid: true,
            corp: edit.corp,
        };
        let changes_from = |before: &Membership| self.changes_to(before, &member, &edit.email);
        let valid = self
            .members
            .change(id, &member, changes_from, &by)
            .await?
            .ok_or(Failed::NoMember(id))?;
        Ok((edit, valid))
    }

    pub async fn bank_account_confirmed(
        &self,
        id: MembershipId,
        service: &str,
        proof: &'static str,
    ) -> Result<(), Failed> {
        let made_valid = FieldChange {
            field: Field::Valid,
            before: Some(false.to_string()),
            after: Some(true.to_string()),
        };
        let by = told_of_a_confirmed_bank_account(service, proof);
        if self.members.make_valid(id, &made_valid, &by).await? {
            Ok(())
        } else {
            Err(Failed::NoMember(id))
        }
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

    pub async fn merchants_named(
        &self,
        name: Option<&str>,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Membership>, StoreFailed> {
        let name = name.map(|name| name.trim().to_lowercase());
        self.members
            .merchants_named(
                name.as_deref().filter(|name| !name.is_empty()),
                before,
                limit,
            )
            .await
    }

    pub async fn merchants_with(
        &self,
        ids: &[MembershipId],
    ) -> Result<Vec<Membership>, StoreFailed> {
        self.members.merchants_with(ids).await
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

fn member_of(id: MembershipId, sign_up: SignUp, valid: bool) -> Membership {
    Membership {
        id,
        name: Some(sign_up.name),
        email: Some(sign_up.email),
        address: Some(sign_up.address),
        valid,
        corp: sign_up.corp,
    }
}
