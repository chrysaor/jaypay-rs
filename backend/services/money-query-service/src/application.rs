use std::time::Duration;

use tokio::time::{Instant, sleep};
use tracing::{error, warn};

use crate::domain::Recharge;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFailed {
    Unavailable,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddressNotConfirmed;

pub trait Members: Send + Sync + 'static {
    fn address_of(
        &self,
        membership_id: &str,
    ) -> impl Future<Output = Result<Option<String>, AddressNotConfirmed>> + Send;
}

pub trait RegionTotals: Send + Sync + 'static {
    fn add(
        &self,
        recharge: &Recharge,
        address: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn total_at(&self, address: &str) -> impl Future<Output = Result<i64, StoreFailed>> + Send;
}

pub trait RegionTotalUseCases: Send + Sync + 'static {
    fn count(&self, recharge: &Recharge) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn total_at(&self, address: &str) -> impl Future<Output = Result<i64, StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patience {
    pub give_up_after: Duration,
    pub ask_again_after: Duration,
}

pub struct RegionTotalService<M, T> {
    members: M,
    totals: T,
    patience: Patience,
}

impl<M: Members, T: RegionTotals> RegionTotalService<M, T> {
    pub fn new(members: M, totals: T, patience: Patience) -> Self {
        Self {
            members,
            totals,
            patience,
        }
    }

    async fn address_within_patience(
        &self,
        membership_id: &str,
    ) -> Result<Option<String>, AddressNotConfirmed> {
        let give_up_at = Instant::now() + self.patience.give_up_after;
        loop {
            match self.members.address_of(membership_id).await {
                Err(AddressNotConfirmed)
                    if Instant::now() + self.patience.ask_again_after <= give_up_at =>
                {
                    sleep(self.patience.ask_again_after).await;
                }
                answered => return answered,
            }
        }
    }
}

impl<M: Members, T: RegionTotals> RegionTotalUseCases for RegionTotalService<M, T> {
    async fn count(&self, recharge: &Recharge) -> Result<(), StoreFailed> {
        let address = match self.address_within_patience(&recharge.membership_id).await {
            Ok(Some(address)) => address,
            Ok(None) => {
                warn!(
                    recharging_request_id = recharge.recharging_request_id,
                    membership_id = recharge.membership_id,
                    "A recharge is left out of the region total: its member does not exist or has no address"
                );
                return Ok(());
            }
            Err(AddressNotConfirmed) => {
                error!(
                    recharging_request_id = recharge.recharging_request_id,
                    membership_id = recharge.membership_id,
                    amount = recharge.amount,
                    patience = ?self.patience.give_up_after,
                    "A recharge is left out of the region total: membership-service did not give the address in time"
                );
                return Ok(());
            }
        };
        self.totals.add(recharge, &address).await
    }

    async fn total_at(&self, address: &str) -> Result<i64, StoreFailed> {
        self.totals.total_at(address).await
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use uuid::Uuid;

    use super::*;
    use time::OffsetDateTime;

    const QUICK: Patience = Patience {
        give_up_after: Duration::from_millis(300),
        ask_again_after: Duration::from_millis(20),
    };

    #[derive(Default)]
    struct Membership {
        addresses: HashMap<&'static str, &'static str>,
        failures: AtomicUsize,
        asked: AtomicUsize,
    }

    impl Members for &'static Membership {
        async fn address_of(
            &self,
            membership_id: &str,
        ) -> Result<Option<String>, AddressNotConfirmed> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let failing = self
                .failures
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok();
            if failing {
                return Err(AddressNotConfirmed);
            }
            Ok(self
                .addresses
                .get(membership_id)
                .map(|address| (*address).to_owned()))
        }
    }

    #[derive(Default)]
    struct Totals {
        added: Mutex<Vec<(String, String, i64)>>,
        unavailable: bool,
    }

    impl RegionTotals for &'static Totals {
        async fn add(&self, recharge: &Recharge, address: &str) -> Result<(), StoreFailed> {
            if self.unavailable {
                return Err(StoreFailed::Unavailable);
            }
            self.added.lock().unwrap().push((
                recharge.recharging_request_id.clone(),
                address.to_owned(),
                recharge.amount,
            ));
            Ok(())
        }

        async fn total_at(&self, _address: &str) -> Result<i64, StoreFailed> {
            Ok(0)
        }
    }

    fn leak<T>(value: T) -> &'static T {
        Box::leak(Box::new(value))
    }

    fn seocho(failures: usize) -> &'static Membership {
        leak(Membership {
            addresses: HashMap::from([("7", "Seocho")]),
            failures: AtomicUsize::new(failures),
            ..Membership::default()
        })
    }

    fn recharge(membership_id: &str, amount: i64) -> Recharge {
        Recharge {
            message_id: Uuid::new_v4(),
            recharging_request_id: "recharge-1".into(),
            membership_id: membership_id.into(),
            amount,
            recharged_at: OffsetDateTime::now_utc(),
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn added(totals: &Totals) -> Vec<(String, String, i64)> {
        totals.added.lock().unwrap().clone()
    }

    #[test]
    fn adds_a_recharge_to_the_total_of_the_address_of_its_member() {
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(seocho(0), totals, QUICK);

        assert_eq!(block_on(service.count(&recharge("7", 3000))), Ok(()));

        assert_eq!(
            added(totals),
            [("recharge-1".to_owned(), "Seocho".to_owned(), 3000)]
        );
    }

    #[test]
    fn asks_membership_service_again_until_it_answers_and_then_adds_the_recharge() {
        let membership = seocho(2);
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(membership, totals, QUICK);

        assert_eq!(block_on(service.count(&recharge("7", 3000))), Ok(()));

        assert_eq!(membership.asked.load(Ordering::SeqCst), 3);
        assert_eq!(added(totals).len(), 1);
    }

    #[test]
    fn leaves_a_recharge_out_when_membership_service_does_not_answer_within_the_patience() {
        let membership = seocho(usize::MAX);
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(membership, totals, QUICK);

        assert_eq!(block_on(service.count(&recharge("7", 3000))), Ok(()));

        let asked = membership.asked.load(Ordering::SeqCst);
        assert!((3..=16).contains(&asked), "{asked}");
        assert!(added(totals).is_empty());
    }

    #[test]
    fn leaves_a_recharge_of_a_member_without_an_address_out_after_asking_once() {
        let membership = seocho(0);
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(membership, totals, QUICK);

        assert_eq!(block_on(service.count(&recharge("8", 3000))), Ok(()));

        assert_eq!(membership.asked.load(Ordering::SeqCst), 1);
        assert!(added(totals).is_empty());
    }

    #[test]
    fn reports_a_store_that_is_unavailable_so_the_recharge_is_handed_again() {
        let totals = leak(Totals {
            unavailable: true,
            ..Totals::default()
        });
        let service = RegionTotalService::new(seocho(0), totals, QUICK);

        assert_eq!(
            block_on(service.count(&recharge("7", 3000))),
            Err(StoreFailed::Unavailable)
        );
    }
}
