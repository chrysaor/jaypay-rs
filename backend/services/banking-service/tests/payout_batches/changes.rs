use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::http::HeaderValue;
use banking_service::{NAME, payout_account_routes};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, Verifier, guard},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::{sync::Barrier, time::timeout};

use super::{
    leaving::{not_sent, one_to},
    support::{
        Banking, business_zone,
        clock::Clock,
        identity::{GATEWAY_SUBJECT, PAYMENT, proven, subject},
        payout_sender::{
            Ledger, PAYOUT_DAY, Sender, TEN, answered, batch, on_the_payout_day, paid_to, queued,
            wait_for_claims,
        },
        serve,
    },
};

const MERCHANT: &str = "1";
const HOLDER: &str = "0000000017";
const BEFORE: &str = "1001";
const AFTER: &str = "1002";
const PATIENCE: Duration = Duration::from_secs(30);

struct Instance {
    sender: Sender,
    accounts: SocketAddr,
}

impl Instance {
    async fn start(banking: &Banking, verifier: &Verifier, gate: Option<Arc<Barrier>>) -> Self {
        let database = banking.postgres.database_that_waits_for_locks().await;
        let routes = payout_account_routes(database.clone(), business_zone(), banking.bank.clone());
        let guarded = Guard::proven(NAME, &Metrics::default(), verifier.clone());
        Self {
            sender: Sender::on(banking, database, gate).await,
            accounts: serve(guard(routes, guarded)).await,
        }
    }
}

struct Two {
    banking: Banking,
    clock: Clock,
    instances: [Instance; 2],
    gateway: HeaderValue,
}

impl Two {
    async fn start(gate_of_the_first: Option<Arc<Barrier>>) -> Self {
        let (banking, clock) = on_the_payout_day().await;
        let (verifier, [gateway, payment]) =
            proven(NAME, [GATEWAY_SUBJECT, &subject(PAYMENT)]).await;
        let first = Instance::start(&banking, &verifier, gate_of_the_first).await;
        let second = Instance::start(&banking, &verifier, None).await;
        let two = Self {
            banking,
            clock,
            instances: [first, second],
            gateway,
        };
        two.is_designated_a_week_before_the_payout_day(payment)
            .await;
        two
    }

    fn accounts(at: &Instance, path: &str) -> String {
        format!("http://{}/banking/payout-accounts/{path}", at.accounts)
    }

    async fn is_designated_a_week_before_the_payout_day(&self, payment: HeaderValue) {
        self.clock
            .shows(PAYOUT_DAY - time::Duration::WEEK, TEN)
            .await;
        let (status, first) = answered(
            reqwest::Client::new()
                .post(Self::accounts(
                    &self.instances[0],
                    &format!("{MERCHANT}/designation"),
                ))
                .header(TOKEN_HEADER, payment)
                .json(&json!({
                    "bankCode": "004", "bankAccountNumber": BEFORE,
                    "holderBusinessNumber": HOLDER, "source": "ADMISSION",
                })),
        )
        .await;
        assert_eq!((status, &first["revision"]), (StatusCode::OK, &json!(1)));
        self.clock.shows(PAYOUT_DAY, TEN).await;
    }

    async fn change(&self, at: &Instance) -> (StatusCode, Value) {
        answered(
            reqwest::Client::new()
                .put(Self::accounts(at, MERCHANT))
                .header(TOKEN_HEADER, self.gateway.clone())
                .header("x-jaypay-customer-site", "true")
                .header("x-jaypay-member-id", MERCHANT)
                .json(&json!({
                    "bankCode": "004", "bankAccountNumber": AFTER, "expectedRevision": 1,
                })),
        )
        .await
    }

    async fn designated(&self) -> Vec<(i64, String)> {
        sqlx::query_as(
            "SELECT revision, account_number FROM payout_designation \
             JOIN merchant_bank_account USING (merchant_id, account_id) ORDER BY revision",
        )
        .fetch_all(self.banking.database.pool())
        .await
        .unwrap()
    }

    async fn sends_nothing_more(&self, through: &[&Instance], batches: &[&Value]) {
        let asked = async {
            for instance in through {
                for batch in batches {
                    assert_eq!(instance.sender.prepare(batch).await, StatusCode::ACCEPTED);
                    assert_eq!(instance.sender.inquire(batch).await, StatusCode::ACCEPTED);
                }
            }
        };
        timeout(PATIENCE, asked).await.unwrap();
    }
}

fn only_before() -> [(i64, String); 1] {
    [(1, BEFORE.to_owned())]
}

fn before_and_after() -> [(i64, String); 2] {
    [(1, BEFORE.to_owned()), (2, AFTER.to_owned())]
}

fn changed(answer: &(StatusCode, Value)) -> (StatusCode, &Value) {
    (answer.0, &answer.1["revision"])
}

#[tokio::test]
async fn a_change_by_the_merchant_before_the_first_booking_closes_the_batch_at_both_instances() {
    let two = Two::start(None).await;
    let [first, second] = &two.instances;
    let body = batch(5000);
    first.sender.ledger(Ledger::Refuses);
    assert_eq!(first.sender.prepare(&body).await, StatusCode::CONFLICT);
    first.sender.ledger(Ledger::Grants);

    assert_eq!(
        changed(&two.change(second).await),
        (StatusCode::OK, &json!(2))
    );
    two.sends_nothing_more(&[second, first], &[&body, &batch(5000)])
        .await;

    assert_eq!(two.designated().await, before_and_after());
    assert_eq!(queued(&two.banking).await, not_sent(&body));
    assert_eq!(paid_to(&two.banking).await, []);
    assert_eq!((first.sender.asked(), second.sender.asked()), (1, 0));
}

#[tokio::test]
async fn a_change_that_waits_for_a_booking_commits_after_the_one_transfer_to_the_account_of_before()
{
    let two = Two::start(None).await;
    let [changing, booking] = &two.instances;
    let body = batch(5000);
    let mut barrier = two.banking.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE pretend_bank_received_transfer IN SHARE MODE")
        .execute(&mut *barrier)
        .await
        .unwrap();
    let booked = booking.sender.prepare(&body);
    let change = two.change(changing);
    tokio::pin!(booked, change);
    let race = async {
        tokio::select! {
            answer = &mut booked => panic!("the booking passed the barrier {answer}"),
            () = wait_for_claims(&mut barrier, 1) => {}
        }
        tokio::select! {
            answer = &mut booked => panic!("the booking passed the barrier {answer}"),
            answer = &mut change => panic!("the change did not wait for the booking {answer:?}"),
            () = wait_for_claims(&mut barrier, 2) => {}
        }
        assert_eq!(two.designated().await, only_before());
        barrier.commit().await.unwrap();
        tokio::join!(booked, change)
    };

    let (booked, change) = timeout(PATIENCE, race).await.unwrap();

    assert_eq!(booked, StatusCode::ACCEPTED);
    assert_eq!(changed(&change), (StatusCode::OK, &json!(2)));
    assert_eq!(two.designated().await, before_and_after());
    assert_eq!(paid_to(&two.banking).await, one_to(&body, BEFORE));
    two.sends_nothing_more(&[changing, booking], &[&body, &batch(5000)])
        .await;
    assert_eq!(paid_to(&two.banking).await, one_to(&body, BEFORE));
    assert_eq!((booking.sender.asked(), changing.sender.asked()), (1, 0));
}

#[tokio::test]
async fn a_booking_that_waits_for_a_change_sends_nothing_to_the_account_of_before() {
    let gate = Arc::new(Barrier::new(2));
    let two = Two::start(Some(gate.clone())).await;
    let [booking, changing] = &two.instances;
    let body = batch(5000);
    let booked = booking.sender.prepare(&body);
    let change = two.change(changing);
    tokio::pin!(booked, change);
    let race = async {
        tokio::select! {
            answer = &mut booked => panic!("the batch was answered without its grant {answer}"),
            _ = gate.wait() => {}
        }
        let mut barrier = two.banking.database.begin().await.unwrap();
        sqlx::query("LOCK TABLE payout_designation IN SHARE MODE")
            .execute(&mut *barrier)
            .await
            .unwrap();
        tokio::select! {
            answer = &mut change => panic!("the change passed the barrier {answer:?}"),
            () = wait_for_claims(&mut barrier, 1) => {}
        }
        let granted_and_waiting = async {
            gate.wait().await;
            wait_for_claims(&mut barrier, 2).await;
        };
        tokio::select! {
            answer = &mut booked => panic!("the booking did not wait for the change {answer}"),
            answer = &mut change => panic!("the change passed the barrier {answer:?}"),
            () = granted_and_waiting => {}
        }
        assert_eq!(two.designated().await, only_before());
        assert_eq!(paid_to(&two.banking).await, []);
        barrier.commit().await.unwrap();
        tokio::join!(booked, change)
    };

    let (booked, change) = timeout(PATIENCE, race).await.unwrap();

    assert_eq!(booked, StatusCode::ACCEPTED);
    assert_eq!(changed(&change), (StatusCode::OK, &json!(2)));
    assert_eq!(two.designated().await, before_and_after());
    assert_eq!(queued(&two.banking).await, not_sent(&body));
    two.sends_nothing_more(&[changing, booking], &[&body, &batch(5000)])
        .await;
    assert_eq!(paid_to(&two.banking).await, []);
    assert_eq!(queued(&two.banking).await, not_sent(&body));
    assert_eq!((booking.sender.asked(), changing.sender.asked()), (1, 0));
}
