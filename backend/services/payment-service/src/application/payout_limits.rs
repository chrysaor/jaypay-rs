use tracing::{info, warn};

use super::{MoneyRefusal, SettlementService, StoreFailed};
use crate::domain::{
    Asked, MembershipId,
    payout_limit::{
        ChangeByOnePerson, LimitChanges, LimitChangesAsked, LimitCommand, PayoutLimit, PayoutWait,
        SignIn,
    },
};

pub trait PayoutLimits {
    fn limit_of(&self, merchant: &MembershipId) -> impl Future<Output = Asked<PayoutLimit>> + Send;

    fn change_limit(
        &self,
        command: &LimitCommand,
    ) -> impl Future<Output = Asked<ChangeByOnePerson>> + Send;

    fn limit_changes(
        &self,
        asked: &LimitChangesAsked,
    ) -> impl Future<Output = Asked<LimitChanges>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PayoutStanding {
    NoMerchant,
    WaitsForNothing,
    Waits(PayoutWait),
}

pub trait PayoutStandings {
    fn payout_standing(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<PayoutStanding, StoreFailed>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LimitRefused {
    NoMerchant,
    NotAnswered,
    NotJudged,
    RefusedByMoney(MoneyRefusal),
    SignInNotFresh,
    StoreFailed,
}

impl From<StoreFailed> for LimitRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

fn answered<T>(asked: Asked<T>) -> Result<T, LimitRefused> {
    match asked {
        Asked::Answered(answer) => Ok(answer),
        Asked::NotAnswered => Err(LimitRefused::NotAnswered),
        Asked::Refused {
            status,
            error,
            message,
        } => Err(LimitRefused::RefusedByMoney(MoneyRefusal {
            status,
            error,
            message,
        })),
    }
}

pub trait PayoutLimitUseCases: Send + Sync + 'static {
    fn payout_limit(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<(PayoutLimit, Option<PayoutWait>), LimitRefused>> + Send;

    fn change_payout_limit(
        &self,
        command: LimitCommand,
    ) -> impl Future<Output = Result<ChangeByOnePerson, LimitRefused>> + Send;

    fn payout_limit_changes(
        &self,
        asked: LimitChangesAsked,
    ) -> impl Future<Output = Result<LimitChanges, LimitRefused>> + Send;
}

impl<S, L, B, F> PayoutLimitUseCases for SettlementService<S, L, B, F>
where
    S: PayoutStandings + Send + Sync + 'static,
    L: PayoutLimits + Send + Sync + 'static,
    B: Send + Sync + 'static,
    F: Send + Sync + 'static,
{
    async fn payout_limit(
        &self,
        merchant: &MembershipId,
    ) -> Result<(PayoutLimit, Option<PayoutWait>), LimitRefused> {
        let wait = match self.store.payout_standing(merchant).await? {
            PayoutStanding::NoMerchant => return Err(LimitRefused::NoMerchant),
            PayoutStanding::WaitsForNothing => None,
            PayoutStanding::Waits(wait) => Some(wait),
        };
        Ok((answered(self.money.limit_of(merchant).await)?, wait))
    }

    async fn change_payout_limit(
        &self,
        command: LimitCommand,
    ) -> Result<ChangeByOnePerson, LimitRefused> {
        if self.store.payout_standing(&command.merchant).await? == PayoutStanding::NoMerchant {
            return Err(LimitRefused::NoMerchant);
        }
        if command.sign_in == SignIn::NotFresh {
            let Asked::Answered(limit) = self.money.limit_of(&command.merchant).await else {
                return Err(LimitRefused::NotJudged);
            };
            if command.raises_what_applies(limit.default) {
                warn!(
                    merchant_id = command.merchant.as_str(),
                    staff = command.by.staff,
                    command_key = command.key.as_str(),
                    "a raise of the payout limit of a merchant was not sent to the ledger, because the sign-in is not of the last 5 minutes"
                );
                return Err(LimitRefused::SignInNotFresh);
            }
        }
        let changed = answered(self.money.change_limit(&command).await);
        match &changed {
            Ok(change) => info!(
                merchant_id = command.merchant.as_str(),
                staff = command.by.staff,
                command_key = command.key.as_str(),
                change_number = change.number,
                "money-service keeps the change of the payout limit of a merchant"
            ),
            Err(LimitRefused::NotAnswered) => warn!(
                merchant_id = command.merchant.as_str(),
                staff = command.by.staff,
                command_key = command.key.as_str(),
                "money-service did not answer whether it changed the payout limit of a merchant"
            ),
            Err(_) => {}
        }
        changed
    }

    async fn payout_limit_changes(
        &self,
        asked: LimitChangesAsked,
    ) -> Result<LimitChanges, LimitRefused> {
        answered(self.money.limit_changes(&asked).await)
    }
}
