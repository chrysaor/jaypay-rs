use std::future::Future;

use super::{Bank, StoreFailed};
use crate::domain::{
    AccountCheck, AccountRefusal, BusinessNumber, CompanyAccount,
    payout_account::{
        Decided, Designating, Designation, Destination, Expected, ListedBank, Source,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    Designated(Designation),
    Before(Designation),
    ChangedMeanwhile(Designation),
    NotDesignated,
    OldPayoutSenderOpen,
    HolidaysNotListed { year: i32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotChanged {
    ChangedMeanwhile(Box<Designation>),
    NotDesignated,
    OldPayoutSenderOpen,
    AccountRefused(AccountRefusal),
    AccountNotConfirmed,
    RegistrationNotFound,
    BankNameNotListed,
    HolidaysNotListed { year: i32 },
    StoreFailed,
}

impl From<StoreFailed> for NotChanged {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenAccount {
    pub bank_name: String,
    pub account_number: String,
}

pub enum FirstAccount {
    Named(Destination),
    Registered(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    Ready { registration: i64 },
    Designated,
    NoFundingAccount,
    Refused(NotChanged),
}

pub trait Designations: Send + Sync {
    fn funding_registration(
        &self,
        merchant_id: i64,
    ) -> impl Future<Output = Result<Option<i64>, StoreFailed>> + Send;

    fn registered(
        &self,
        merchant_id: i64,
        registration: i64,
    ) -> impl Future<Output = Result<Option<WrittenAccount>, StoreFailed>> + Send;

    fn current(
        &self,
        merchant_id: i64,
    ) -> impl Future<Output = Result<Option<Designation>, StoreFailed>> + Send;

    fn old_payout_sender_closed(&self) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn designate(
        &self,
        designating: &Designating,
    ) -> impl Future<Output = Result<Kept, StoreFailed>> + Send;
}

pub struct FirstDesignation {
    pub merchant_id: i64,
    pub account: FirstAccount,
    pub holder: BusinessNumber,
    pub source: Source,
    pub actor: String,
}

pub struct PayoutAccounts<S, B> {
    store: S,
    bank: B,
    company: CompanyAccount,
}

impl<S: Designations, B: Bank> PayoutAccounts<S, B> {
    pub fn new(store: S, bank: B, company: CompanyAccount) -> Self {
        Self {
            store,
            bank,
            company,
        }
    }

    pub async fn current(&self, merchant_id: i64) -> Result<Option<Designation>, StoreFailed> {
        self.store.current(merchant_id).await
    }

    pub async fn designate_first(
        &self,
        first: FirstDesignation,
    ) -> Result<Designation, NotChanged> {
        let before = match self.store.current(first.merchant_id).await? {
            Some(before) if first.source != Source::Merchant => return Ok(before),
            before => before,
        };
        let destination = match first.account {
            FirstAccount::Named(destination) => destination,
            FirstAccount::Registered(registration) => {
                self.of_registration(first.merchant_id, registration)
                    .await?
            }
        };
        self.settled(
            Designating {
                merchant_id: first.merchant_id,
                destination,
                holder: first.holder,
                source: first.source,
                actor: first.actor,
                expected: Expected::NoDesignation,
            },
            before,
        )
        .await
    }

    pub async fn preview(
        &self,
        merchant_id: i64,
        holder: &BusinessNumber,
    ) -> Result<Preview, StoreFailed> {
        if self.store.current(merchant_id).await?.is_some() {
            return Ok(Preview::Designated);
        }
        let Some(registration) = self.store.funding_registration(merchant_id).await? else {
            return Ok(Preview::NoFundingAccount);
        };
        let checked = match self.of_registration(merchant_id, registration).await {
            Ok(destination) => self.checked(&destination, holder),
            Err(refused) => Err(refused),
        };
        match checked {
            Ok(()) => Ok(Preview::Ready { registration }),
            Err(NotChanged::StoreFailed) => Err(StoreFailed),
            Err(refused) => Ok(Preview::Refused(refused)),
        }
    }

    async fn of_registration(
        &self,
        merchant_id: i64,
        registration: i64,
    ) -> Result<Destination, NotChanged> {
        let written = self
            .store
            .registered(merchant_id, registration)
            .await?
            .ok_or(NotChanged::RegistrationNotFound)?;
        let bank = ListedBank::written(&written.bank_name).ok_or(NotChanged::BankNameNotListed)?;
        Destination::at(bank, &written.account_number)
            .ok_or(NotChanged::AccountRefused(AccountRefusal::NoSuchAccount))
    }

    pub async fn replace(
        &self,
        merchant_id: i64,
        destination: Destination,
        seen: i64,
    ) -> Result<Designation, NotChanged> {
        let now = self
            .store
            .current(merchant_id)
            .await?
            .ok_or(NotChanged::NotDesignated)?;
        self.settled(
            Designating {
                merchant_id,
                destination,
                holder: now.holder.clone(),
                source: Source::Merchant,
                actor: merchant_id.to_string(),
                expected: Expected::Revision(seen),
            },
            Some(now),
        )
        .await
    }

    async fn settled(
        &self,
        designating: Designating,
        seen: Option<Designation>,
    ) -> Result<Designation, NotChanged> {
        match designating.against(seen) {
            Decided::Designate { .. } => {}
            Decided::Keep(kept) => return Ok(kept),
            Decided::ChangedMeanwhile(now) => {
                return Err(NotChanged::ChangedMeanwhile(Box::new(now)));
            }
            Decided::NotDesignated => return Err(NotChanged::NotDesignated),
        }
        if !self.store.old_payout_sender_closed().await? {
            return Err(NotChanged::OldPayoutSenderOpen);
        }
        self.confirmed(designating).await
    }

    fn checked(
        &self,
        destination: &Destination,
        holder: &BusinessNumber,
    ) -> Result<(), NotChanged> {
        if self.company.is_written_as(destination.account_number()) {
            return Err(NotChanged::AccountRefused(AccountRefusal::CompanyAccount));
        }
        match self.bank.check_account(
            destination.bank().name(),
            destination.account_number(),
            Some(holder),
        ) {
            AccountCheck::Confirmed => Ok(()),
            AccountCheck::Refused(refusal) => Err(NotChanged::AccountRefused(refusal)),
            AccountCheck::NoAnswer => Err(NotChanged::AccountNotConfirmed),
        }
    }

    async fn confirmed(&self, designating: Designating) -> Result<Designation, NotChanged> {
        self.checked(&designating.destination, &designating.holder)?;
        match self.store.designate(&designating).await? {
            Kept::Designated(designation) | Kept::Before(designation) => Ok(designation),
            Kept::ChangedMeanwhile(now) => Err(NotChanged::ChangedMeanwhile(Box::new(now))),
            Kept::NotDesignated => Err(NotChanged::NotDesignated),
            Kept::OldPayoutSenderOpen => Err(NotChanged::OldPayoutSenderOpen),
            Kept::HolidaysNotListed { year } => Err(NotChanged::HolidaysNotListed { year }),
        }
    }
}
