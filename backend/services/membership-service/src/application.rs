use crate::domain::{
    Edit, MemberPage, Membership, MembershipId, PageRequest, Search, SignUp, StoredMember,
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
    ) -> impl Future<Output = Result<MembershipId, StoreFailed>> + Send;

    fn remove(&self, id: MembershipId) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn find(
        &self,
        id: MembershipId,
    ) -> impl Future<Output = Result<Option<Membership>, StoreFailed>> + Send;

    fn change(
        &self,
        id: MembershipId,
        member: &StoredMember,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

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

    pub async fn register(&self, sign_up: SignUp) -> Result<Membership, Failed> {
        let id = self
            .members
            .add(&StoredMember {
                name: sign_up.name.clone(),
                sealed_email: self.encryption.seal(&sign_up.email),
                address: sign_up.address.clone(),
                valid: true,
                corp: sign_up.corp,
            })
            .await?;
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
                    self.members.remove(id).await?;
                    return Err(AccountsFailed::NotAvailable.into());
                }
            }
            Err(failed) => {
                self.members.remove(id).await?;
                return Err(failed.into());
            }
        }
        Ok(Membership {
            id,
            name: Some(sign_up.name),
            email: Some(sign_up.email),
            address: Some(sign_up.address),
            valid: true,
            corp: sign_up.corp,
        })
    }

    pub async fn modify(&self, edit: Edit) -> Result<Edit, Failed> {
        self.accounts
            .change(&edit.membership_id, &edit.email, &edit.name)
            .await?;
        let id = MembershipId::parse(&edit.membership_id).ok_or(Failed::NothingToChange)?;
        let member = StoredMember {
            name: edit.name.clone(),
            sealed_email: self.encryption.seal(&edit.email),
            address: edit.address.clone(),
            valid: true,
            corp: edit.corp,
        };
        if !self.members.change(id, &member).await? {
            return Err(Failed::NothingToChange);
        }
        Ok(edit)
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
