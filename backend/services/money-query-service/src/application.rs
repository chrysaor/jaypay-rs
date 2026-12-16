use std::time::Duration;

use time::OffsetDateTime;
use tokio::time::{Instant, sleep};
use tracing::{info, warn};
use uuid::Uuid;

use crate::domain::Recharge;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFailed {
    Unavailable,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAddress {
    MembershipNotAnswering,
    MemberNotFound,
    MemberWithoutAddress,
}

impl NoAddress {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MembershipNotAnswering => "MEMBERSHIP_NOT_ANSWERING",
            Self::MemberNotFound => "MEMBER_NOT_FOUND",
            Self::MemberWithoutAddress => "MEMBER_WITHOUT_ADDRESS",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub recharge: Recharge,
    pub reason: String,
    pub waiting_since: OffsetDateTime,
    pub tries: i32,
    pub tried_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingList {
    pub count: i64,
    pub oldest: Vec<Waiting>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedBy {
    pub staff: String,
    pub code: String,
    pub note: String,
    pub reference: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    Closed,
    NotWaiting,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Applied {
    Applied {
        at: OffsetDateTime,
    },
    WaitingApplied {
        added_to: String,
    },
    Waiting,
    Closed {
        code: String,
        reference: Option<String>,
        corroborated: bool,
    },
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub applied: Applied,
    pub parked: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Round {
    pub added: u32,
    pub still_waiting: i64,
}

pub trait Members: Send + Sync + 'static {
    fn address_of(
        &self,
        membership_id: &str,
    ) -> impl Future<Output = Result<String, NoAddress>> + Send;
}

pub trait RegionTotals: Send + Sync + 'static {
    fn add(
        &self,
        recharge: &Recharge,
        address: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn keep(
        &self,
        recharge: &Recharge,
        reason: NoAddress,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn due(&self, at_most: i64) -> impl Future<Output = Result<Vec<Waiting>, StoreFailed>> + Send;

    fn tried(
        &self,
        message_id: Uuid,
        reason: NoAddress,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn waiting(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        at_most: i64,
    ) -> impl Future<Output = Result<WaitingList, StoreFailed>> + Send;

    fn close(
        &self,
        message_id: Uuid,
        by: &ClosedBy,
    ) -> impl Future<Output = Result<Closing, StoreFailed>> + Send;

    fn total_at(&self, address: &str) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn evidence_of(
        &self,
        message_id: Uuid,
    ) -> impl Future<Output = Result<Evidence, StoreFailed>> + Send;
}

pub trait RegionTotalUseCases: Send + Sync + 'static {
    fn count(&self, recharge: &Recharge) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn total_at(&self, address: &str) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn add_waiting(&self) -> impl Future<Output = Result<Round, StoreFailed>> + Send;

    fn waiting(&self) -> impl Future<Output = Result<WaitingList, StoreFailed>> + Send;

    fn waiting_page(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        at_most: i64,
    ) -> impl Future<Output = Result<WaitingList, StoreFailed>> + Send;

    fn close(
        &self,
        message_id: Uuid,
        by: &ClosedBy,
    ) -> impl Future<Output = Result<Closing, StoreFailed>> + Send;

    fn evidence_of(
        &self,
        message_id: Uuid,
    ) -> impl Future<Output = Result<Evidence, StoreFailed>> + Send;
}

pub const LISTED_AT_MOST: i64 = 100;
const TRIED_IN_A_ROUND: i64 = 100;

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

    async fn address_within_patience(&self, membership_id: &str) -> Result<String, NoAddress> {
        let give_up_at = Instant::now() + self.patience.give_up_after;
        loop {
            match self.members.address_of(membership_id).await {
                Err(NoAddress::MembershipNotAnswering)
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
        match self.address_within_patience(&recharge.membership_id).await {
            Ok(address) => self.totals.add(recharge, &address).await,
            Err(reason) => {
                warn!(
                    message_id = %recharge.message_id,
                    recharging_request_id = recharge.recharging_request_id,
                    membership_id = recharge.membership_id,
                    amount = recharge.amount,
                    reason = reason.as_str(),
                    "A recharge waits for the address of its member before it is added to the region total"
                );
                self.totals.keep(recharge, reason).await
            }
        }
    }

    async fn total_at(&self, address: &str) -> Result<i64, StoreFailed> {
        self.totals.total_at(address).await
    }

    async fn add_waiting(&self) -> Result<Round, StoreFailed> {
        let mut added = 0;
        for waiting in self.totals.due(TRIED_IN_A_ROUND).await? {
            let recharge = &waiting.recharge;
            match self.members.address_of(&recharge.membership_id).await {
                Ok(address) => {
                    self.totals.add(recharge, &address).await?;
                    added += 1;
                    info!(
                        message_id = %recharge.message_id,
                        recharging_request_id = recharge.recharging_request_id,
                        tries = waiting.tries + 1,
                        "A recharge that waited for the address of its member is added to the region total"
                    );
                }
                Err(reason) => self.totals.tried(recharge.message_id, reason).await?,
            }
        }
        let still_waiting = self.totals.waiting(None, 0).await?.count;
        Ok(Round {
            added,
            still_waiting,
        })
    }

    async fn waiting(&self) -> Result<WaitingList, StoreFailed> {
        self.totals.waiting(None, LISTED_AT_MOST).await
    }

    async fn waiting_page(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        at_most: i64,
    ) -> Result<WaitingList, StoreFailed> {
        self.totals.waiting(after, at_most).await
    }

    async fn close(&self, message_id: Uuid, by: &ClosedBy) -> Result<Closing, StoreFailed> {
        self.totals.close(message_id, by).await
    }

    async fn evidence_of(&self, message_id: Uuid) -> Result<Evidence, StoreFailed> {
        self.totals.evidence_of(message_id).await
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

    use super::*;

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
        async fn address_of(&self, membership_id: &str) -> Result<String, NoAddress> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let failing = self
                .failures
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok();
            if failing {
                return Err(NoAddress::MembershipNotAnswering);
            }
            self.addresses
                .get(membership_id)
                .map(|address| (*address).to_owned())
                .ok_or(NoAddress::MemberNotFound)
        }
    }

    #[derive(Default)]
    struct Totals {
        added: Mutex<Vec<(String, String, i64)>>,
        kept: Mutex<Vec<(Recharge, NoAddress, i32)>>,
        unavailable: bool,
    }

    impl RegionTotals for &'static Totals {
        async fn add(&self, recharge: &Recharge, address: &str) -> Result<(), StoreFailed> {
            if self.unavailable {
                return Err(StoreFailed::Unavailable);
            }
            self.kept
                .lock()
                .unwrap()
                .retain(|(kept, _, _)| kept.message_id != recharge.message_id);
            self.added.lock().unwrap().push((
                recharge.recharging_request_id.clone(),
                address.to_owned(),
                recharge.amount,
            ));
            Ok(())
        }

        async fn keep(&self, recharge: &Recharge, reason: NoAddress) -> Result<(), StoreFailed> {
            if self.unavailable {
                return Err(StoreFailed::Unavailable);
            }
            self.kept
                .lock()
                .unwrap()
                .push((recharge.clone(), reason, 0));
            Ok(())
        }

        async fn due(&self, _at_most: i64) -> Result<Vec<Waiting>, StoreFailed> {
            Ok(self.waiting(None, i64::MAX).await?.oldest)
        }

        async fn tried(&self, message_id: Uuid, reason: NoAddress) -> Result<(), StoreFailed> {
            for kept in self.kept.lock().unwrap().iter_mut() {
                if kept.0.message_id == message_id {
                    kept.1 = reason;
                    kept.2 += 1;
                }
            }
            Ok(())
        }

        async fn waiting(
            &self,
            _after: Option<(OffsetDateTime, Uuid)>,
            at_most: i64,
        ) -> Result<WaitingList, StoreFailed> {
            let kept = self.kept.lock().unwrap();
            Ok(WaitingList {
                count: i64::try_from(kept.len()).unwrap(),
                oldest: kept
                    .iter()
                    .take(usize::try_from(at_most).unwrap())
                    .map(|(recharge, reason, tries)| Waiting {
                        recharge: recharge.clone(),
                        reason: reason.as_str().to_owned(),
                        waiting_since: OffsetDateTime::UNIX_EPOCH,
                        tries: *tries,
                        tried_at: None,
                    })
                    .collect(),
            })
        }

        async fn evidence_of(&self, _message_id: Uuid) -> Result<Evidence, StoreFailed> {
            Ok(Evidence {
                applied: Applied::Unknown,
                parked: false,
            })
        }

        async fn close(&self, _message_id: Uuid, _by: &ClosedBy) -> Result<Closing, StoreFailed> {
            Ok(Closing::Unknown)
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

    fn kept(totals: &Totals) -> Vec<(NoAddress, i32)> {
        totals
            .kept
            .lock()
            .unwrap()
            .iter()
            .map(|(_, reason, tries)| (*reason, *tries))
            .collect()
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
        assert!(kept(totals).is_empty());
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
    fn keeps_a_recharge_when_membership_service_does_not_answer_within_the_patience() {
        let membership = seocho(usize::MAX);
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(membership, totals, QUICK);

        assert_eq!(block_on(service.count(&recharge("7", 3000))), Ok(()));

        let asked = membership.asked.load(Ordering::SeqCst);
        assert!((3..=16).contains(&asked), "{asked}");
        assert!(added(totals).is_empty());
        assert_eq!(kept(totals), [(NoAddress::MembershipNotAnswering, 0)]);
    }

    #[test]
    fn keeps_a_recharge_of_a_member_without_an_address_after_asking_once() {
        let membership = seocho(0);
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(membership, totals, QUICK);

        assert_eq!(block_on(service.count(&recharge("8", 3000))), Ok(()));

        assert_eq!(membership.asked.load(Ordering::SeqCst), 1);
        assert!(added(totals).is_empty());
        assert_eq!(kept(totals), [(NoAddress::MemberNotFound, 0)]);
    }

    #[test]
    fn a_kept_recharge_is_added_in_the_round_after_membership_service_answers_again() {
        let membership = seocho(usize::MAX);
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(membership, totals, QUICK);
        block_on(service.count(&recharge("7", 3000))).unwrap();

        let while_down = block_on(service.add_waiting());
        membership.failures.store(0, Ordering::SeqCst);
        let after = block_on(service.add_waiting());

        assert_eq!(
            while_down,
            Ok(Round {
                added: 0,
                still_waiting: 1
            })
        );
        assert_eq!(
            after,
            Ok(Round {
                added: 1,
                still_waiting: 0
            })
        );
        assert_eq!(
            added(totals),
            [("recharge-1".to_owned(), "Seocho".to_owned(), 3000)]
        );
    }

    #[test]
    fn a_round_notes_each_try_and_the_reason_of_the_last_one() {
        let membership = seocho(usize::MAX);
        let totals = leak(Totals::default());
        let service = RegionTotalService::new(membership, totals, QUICK);
        block_on(service.count(&recharge("8", 3000))).unwrap();
        membership.failures.store(0, Ordering::SeqCst);

        block_on(service.add_waiting()).unwrap();
        block_on(service.add_waiting()).unwrap();

        assert_eq!(kept(totals), [(NoAddress::MemberNotFound, 2)]);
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
        assert_eq!(
            block_on(
                RegionTotalService::new(seocho(usize::MAX), totals, QUICK)
                    .count(&recharge("7", 3000))
            ),
            Err(StoreFailed::Unavailable)
        );
    }
}
