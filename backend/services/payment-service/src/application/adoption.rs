use tracing::warn;

use super::{PaymentService, PayoutControl, Store, StoreFailed};
use crate::domain::{
    Asked, MoneyControl, Reason,
    adoption::{AdoptionRecord, NotAdoptedAgainFor},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdoptedAgain {
    Now,
    Before(Option<AdoptionRecord>),
    NothingAdopted,
    AnotherKept(String),
    StopsNotPutBack(Vec<i64>),
}

pub trait Adoptions {
    fn adoption_of(
        &self,
        incarnation: &str,
    ) -> impl Future<Output = Result<Option<AdoptionRecord>, StoreFailed>> + Send;

    fn adopt_again(
        &self,
        from: &str,
        control: &MoneyControl,
        by: &Reason,
    ) -> impl Future<Output = Result<AdoptedAgain, StoreFailed>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IncarnationAdoption {
    Now(MoneyControl),
    Before(Option<AdoptionRecord>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdoptionRefused {
    NothingAdoptedYet,
    AnotherKept(String),
    ControlNotRead,
    NotOfTheControl(String),
    NotEnforced,
    NoReconciliation(String),
    PayoutsNotStopped,
    StopsNotPutBack(Vec<i64>),
    StoreFailed,
}

impl From<StoreFailed> for AdoptionRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub trait AdoptionUseCases: Send + Sync + 'static {
    fn adopt_incarnation(
        &self,
        from: &str,
        to: &str,
        reason: Reason,
    ) -> impl Future<Output = Result<IncarnationAdoption, AdoptionRefused>> + Send;
}

impl<S, M, W, B, F, H, E> AdoptionUseCases for PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Send + Sync + 'static,
    M: Send + Sync + 'static,
    W: PayoutControl + Send + Sync + 'static,
    B: Send + Sync + 'static,
    F: Send + Sync + 'static,
    H: Send + Sync + 'static,
    E: Send + Sync + 'static,
{
    async fn adopt_incarnation(
        &self,
        from: &str,
        to: &str,
        reason: Reason,
    ) -> Result<IncarnationAdoption, AdoptionRefused> {
        let authority = self.store.authority().await?;
        let kept = authority
            .adopted()
            .ok_or(AdoptionRefused::NothingAdoptedYet)?;
        if kept.incarnation == to {
            return Ok(IncarnationAdoption::Before(
                self.store.adoption_of(to).await?,
            ));
        }
        if kept.incarnation != from {
            return Err(AdoptionRefused::AnotherKept(kept.incarnation.clone()));
        }
        let Asked::Answered(control) = self.wallet.control().await else {
            return Err(AdoptionRefused::ControlNotRead);
        };
        control.adopted_again_as(to).map_err(|why| match why {
            NotAdoptedAgainFor::AnotherIncarnation => {
                AdoptionRefused::NotOfTheControl(control.incarnation.clone())
            }
            NotAdoptedAgainFor::NotEnforced => AdoptionRefused::NotEnforced,
            NotAdoptedAgainFor::NoReconciliation => {
                AdoptionRefused::NoReconciliation(control.incarnation.clone())
            }
            NotAdoptedAgainFor::PayoutsNotStopped => AdoptionRefused::PayoutsNotStopped,
        })?;
        match self.store.adopt_again(from, &control, &reason).await? {
            AdoptedAgain::Now => {
                warn!(
                    from,
                    to,
                    staff = reason.staff,
                    reason_code = reason.code.as_str(),
                    revision = control.revision,
                    "{} adopted incarnation {to} of the payout control of money-service in place of {from}, under a stop of every payout that a staff member lifts",
                    reason.staff
                );
                Ok(IncarnationAdoption::Now(control))
            }
            AdoptedAgain::Before(record) => Ok(IncarnationAdoption::Before(record)),
            AdoptedAgain::NothingAdopted => Err(AdoptionRefused::NothingAdoptedYet),
            AdoptedAgain::AnotherKept(kept) => Err(AdoptionRefused::AnotherKept(kept)),
            AdoptedAgain::StopsNotPutBack(merchants) => {
                Err(AdoptionRefused::StopsNotPutBack(merchants))
            }
        }
    }
}
