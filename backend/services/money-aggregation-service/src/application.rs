use crate::domain::{MoneySumNotConfirmed, add_up};

pub const BALANCES_PER_REQUEST: usize = 100;

pub trait MoneySumByAddress {
    fn money_sum_at(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<i64, MoneySumNotConfirmed>> + Send;
}

pub trait Members {
    fn ids_at(
        &self,
        address: &str,
    ) -> impl Future<Output = Result<Vec<String>, MoneySumNotConfirmed>> + Send;
}

pub trait Balances {
    fn of(
        &self,
        membership_ids: &[String],
    ) -> impl Future<Output = Result<Vec<i64>, MoneySumNotConfirmed>> + Send;
}

pub struct GetMoneySum<M, B> {
    members: M,
    balances: B,
}

impl<M, B> GetMoneySum<M, B> {
    pub fn new(members: M, balances: B) -> Self {
        Self { members, balances }
    }
}

impl<M: Members + Sync, B: Balances + Sync> MoneySumByAddress for GetMoneySum<M, B> {
    async fn money_sum_at(&self, address: &str) -> Result<i64, MoneySumNotConfirmed> {
        let membership_ids = self.members.ids_at(address).await?;
        let mut sums = Vec::new();
        for some in membership_ids.chunks(BALANCES_PER_REQUEST) {
            sums.push(add_up(self.balances.of(some).await?));
        }
        Ok(add_up(sums))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct Street(Vec<String>);

    impl Members for Street {
        async fn ids_at(&self, _address: &str) -> Result<Vec<String>, MoneySumNotConfirmed> {
            Ok(self.0.clone())
        }
    }

    #[derive(Default)]
    struct Bank {
        asked: Mutex<Vec<Vec<String>>>,
        fails_on: Option<usize>,
    }

    impl Balances for &Bank {
        async fn of(&self, membership_ids: &[String]) -> Result<Vec<i64>, MoneySumNotConfirmed> {
            let mut asked = self.asked.lock().unwrap();
            asked.push(membership_ids.to_vec());
            if self.fails_on == Some(asked.len()) {
                return Err(MoneySumNotConfirmed);
            }
            Ok(membership_ids
                .iter()
                .map(|id| id.parse().unwrap())
                .collect())
        }
    }

    fn street(members: i64) -> Street {
        Street((1..=members).map(|id| id.to_string()).collect())
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn asks_for_the_balances_a_hundred_members_at_a_time() {
        let bank = Bank::default();

        let sum = block_on(GetMoneySum::new(street(250), &bank).money_sum_at("Seocho"));

        assert_eq!(sum, Ok((1..=250).sum()));
        let sizes: Vec<usize> = bank.asked.lock().unwrap().iter().map(Vec::len).collect();
        assert_eq!(sizes, [100, 100, 50]);
    }

    #[test]
    fn does_not_ask_for_balances_when_nobody_lives_at_the_address() {
        let bank = Bank::default();

        assert_eq!(
            block_on(GetMoneySum::new(street(0), &bank).money_sum_at("Busan")),
            Ok(0)
        );
        assert!(bank.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_part_that_is_not_answered_leaves_the_whole_sum_unconfirmed() {
        let bank = Bank {
            fails_on: Some(2),
            ..Bank::default()
        };

        assert_eq!(
            block_on(GetMoneySum::new(street(250), &bank).money_sum_at("Seocho")),
            Err(MoneySumNotConfirmed)
        );
        assert_eq!(bank.asked.lock().unwrap().len(), 2);
    }
}
