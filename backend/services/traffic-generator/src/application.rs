use std::{fmt, time::Duration};

use tracing::{info, warn};

use crate::domain::{Action, Balances, Customer, Pace, next};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Refused,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unanswered(pub String);

impl fmt::Display for Unanswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub trait Site {
    fn prepare(&self) -> impl Future<Output = Result<(), Unanswered>> + Send;
    fn balance(&self, customer: Customer) -> impl Future<Output = Result<i64, Unanswered>> + Send;
    fn top_up(
        &self,
        customer: Customer,
        amount: i64,
    ) -> impl Future<Output = Result<Outcome, Unanswered>> + Send;
    fn send(
        &self,
        from: Customer,
        amount: i64,
    ) -> impl Future<Output = Result<Outcome, Unanswered>> + Send;
    fn pay(
        &self,
        payer: Customer,
        price: i64,
    ) -> impl Future<Output = Result<Outcome, Unanswered>> + Send;
}

pub struct Traffic<S> {
    site: S,
    pace: Pace,
    prepared: bool,
    step: u64,
    failures: u32,
}

impl<S: Site + Send + Sync> Traffic<S> {
    pub fn new(site: S, pace: Pace) -> Self {
        Self {
            site,
            pace,
            prepared: false,
            step: 0,
            failures: 0,
        }
    }

    pub async fn run(mut self) {
        info!(
            interval_seconds = self.pace.interval.as_secs_f64(),
            "The traffic starts, one request every {:?}", self.pace.interval
        );
        loop {
            let wait = self.advance().await;
            tokio::time::sleep(wait).await;
        }
    }

    pub async fn advance(&mut self) -> Duration {
        match self.act().await {
            Ok(()) => {
                self.failures = 0;
                self.pace.interval
            }
            Err(unanswered) => {
                self.prepared = false;
                self.failures = self.failures.saturating_add(1);
                let wait = self.pace.wait_after(self.failures);
                warn!(
                    error = %unanswered,
                    failures = self.failures,
                    "The site did not serve the traffic, trying again in {wait:?}"
                );
                wait
            }
        }
    }

    async fn act(&mut self) -> Result<(), Unanswered> {
        if !self.prepared {
            self.site.prepare().await?;
            self.prepared = true;
            info!("The members of the traffic are signed up");
        }
        let balances = Balances {
            first: self.site.balance(Customer::First).await?,
            second: self.site.balance(Customer::Second).await?,
        };
        let action = next(self.step, balances);
        let outcome = match action {
            Action::TopUp { customer, amount } => self.site.top_up(customer, amount).await?,
            Action::Send { from, amount } | Action::SendMoreThanTheWalletHolds { from, amount } => {
                self.site.send(from, amount).await?
            }
            Action::Pay { payer, price } => self.site.pay(payer, price).await?,
        };
        info!(?action, ?outcome, "The traffic made a request");
        if action.moves_on() {
            self.step += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::{PRICE, SENT, TOP_UP};

    #[derive(Clone, Default)]
    struct FakeSite {
        calls: Arc<Mutex<Vec<String>>>,
        balance: Arc<Mutex<i64>>,
        down: Arc<Mutex<bool>>,
    }

    impl FakeSite {
        fn answer<T>(&self, call: String, value: T) -> Result<T, Unanswered> {
            if *self.down.lock().unwrap() {
                return Err(Unanswered("no answer".into()));
            }
            self.calls.lock().unwrap().push(call);
            Ok(value)
        }

        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut self.calls.lock().unwrap())
        }
    }

    impl Site for FakeSite {
        async fn prepare(&self) -> Result<(), Unanswered> {
            self.answer("prepare".into(), ())
        }

        async fn balance(&self, _: Customer) -> Result<i64, Unanswered> {
            let balance = *self.balance.lock().unwrap();
            if *self.down.lock().unwrap() {
                return Err(Unanswered("no answer".into()));
            }
            Ok(balance)
        }

        async fn top_up(&self, customer: Customer, amount: i64) -> Result<Outcome, Unanswered> {
            self.answer(format!("top up {customer:?} {amount}"), Outcome::Done)
        }

        async fn send(&self, from: Customer, amount: i64) -> Result<Outcome, Unanswered> {
            self.answer(format!("send {from:?} {amount}"), Outcome::Done)
        }

        async fn pay(&self, payer: Customer, price: i64) -> Result<Outcome, Unanswered> {
            self.answer(format!("pay {payer:?} {price}"), Outcome::Done)
        }
    }

    const PACE: Pace = Pace {
        interval: Duration::from_secs(10),
        longest: Duration::from_secs(300),
    };

    #[tokio::test]
    async fn signs_the_members_up_once_and_then_makes_one_request_per_interval() {
        let site = FakeSite::default();
        *site.balance.lock().unwrap() = 100_000;
        let mut traffic = Traffic::new(site.clone(), PACE);

        assert_eq!(traffic.advance().await, PACE.interval);
        assert_eq!(traffic.advance().await, PACE.interval);

        assert_eq!(
            site.calls(),
            [
                "prepare".to_string(),
                format!("send First {SENT}"),
                format!("pay Second {PRICE}")
            ]
        );
    }

    #[tokio::test]
    async fn tops_up_until_the_wallet_holds_enough_and_then_does_the_step() {
        let site = FakeSite::default();
        let mut traffic = Traffic::new(site.clone(), PACE);

        traffic.advance().await;
        traffic.advance().await;
        *site.balance.lock().unwrap() = TOP_UP;
        traffic.advance().await;

        assert_eq!(
            site.calls(),
            [
                "prepare".to_string(),
                format!("top up First {TOP_UP}"),
                format!("top up First {TOP_UP}"),
                format!("send First {SENT}")
            ]
        );
    }

    #[tokio::test]
    async fn waits_longer_after_every_failure_and_signs_up_again_when_the_site_is_back() {
        let site = FakeSite::default();
        *site.balance.lock().unwrap() = 100_000;
        let mut traffic = Traffic::new(site.clone(), PACE);
        traffic.advance().await;
        site.calls();

        *site.down.lock().unwrap() = true;
        let waits = [
            traffic.advance().await,
            traffic.advance().await,
            traffic.advance().await,
        ];
        *site.down.lock().unwrap() = false;
        let back = traffic.advance().await;

        assert_eq!(waits.map(|wait| wait.as_secs()), [20, 40, 80]);
        assert_eq!(back, PACE.interval);
        assert_eq!(
            site.calls(),
            ["prepare".to_string(), format!("pay Second {PRICE}")]
        );
    }
}
