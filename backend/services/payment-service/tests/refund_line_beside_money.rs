mod support;

use std::{
    sync::{Arc, Barrier},
    time::Duration,
};

use jaypay_common::{
    approval::Tiers, database::Database, flow::FlowEvents, http_client::Url, metrics::Metrics,
};
use money_service::{
    DEADLINE_ATTEMPTS, Settings, adapter::web::reconciliation_routes,
    application::ReconciliationTiming,
};
use payment_service::{
    Neighbours,
    application::SettlementRun,
    domain::RefundLineActivation,
    failpoints::{REFUND_AFTER_LEDGER, SETTLEMENT_BEFORE_RECORD},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{JayPay, Payment, Postgres, payment, request_id, serve, test_policy};
use uuid::Uuid;

const NOWHERE: &str = "http://127.0.0.1:9";
const PRICE: i64 = 10_000;
const FEE: i64 = 250;
const REFUNDED: i64 = 2_000;
const SHARE_REFUNDED: i64 = 1_950;

struct Beside {
    service: Arc<Payment>,
    money: Database,
    ledger: Url,
}

struct Paid {
    merchant: String,
    credential: String,
    payment_id: i64,
}

#[derive(Debug, PartialEq)]
struct Sides {
    of_payment: bool,
    of_money: bool,
    owed_by_payment: Option<i64>,
    owed_by_money: Option<i64>,
    receivable: i64,
    payables: i64,
    sent: Vec<i64>,
}

impl Beside {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        sqlx::raw_sql("CREATE DATABASE money")
            .execute(postgres.database().await.pool())
            .await
            .unwrap();
        let money = Database::connect(
            &postgres.url.replace("/payment", "/money"),
            None,
            &Metrics::default(),
        )
        .await
        .unwrap();
        sqlx::raw_sql("CREATE ROLE money_service NOLOGIN")
            .execute(money.pool())
            .await
            .unwrap();
        money
            .migrate(money_service::adapter::persistence::migrations())
            .await
            .unwrap();
        let jaypay = JayPay::default();
        let others = jaypay.start_beside(axum::Router::new()).await;
        let settings = Settings {
            membership: others.clone(),
            banking: Url::parse(NOWHERE).unwrap(),
            request_timeout: Duration::from_secs(5),
            recharge: Default::default(),
            deadline_attempts: DEADLINE_ATTEMPTS,
            tiers: Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(7 * 24 * 60 * 60),
            holds_open: true,
            top_ups_open: true,
            starts_top_ups: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let metrics = Metrics::default();
        let books = Arc::new(
            money_service::money(
                money.clone(),
                &settings,
                FlowEvents::waiting().0,
                metrics.clone(),
                None,
            )
            .unwrap(),
        );
        let approvals = money_service::approvals(books.clone(), &settings, &metrics);
        let reconciliations = Arc::new(money_service::reconciliations(
            &money,
            &settings,
            &metrics,
            "beside-payment",
            2,
            ReconciliationTiming {
                every: Duration::from_secs(60 * 60),
                scheduled_budget: Duration::from_secs(5),
                on_demand_budget: Duration::from_secs(5),
                abandoned_after: Duration::from_millis(200),
                asked: money_service::application::AskedReads {
                    spacing: Duration::ZERO,
                    ..money_service::ASKED_RECONCILIATIONS
                },
            },
        ));
        let ledger = Url::parse(&format!(
            "http://{}",
            serve(
                money_service::router(books, approvals, &settings)
                    .merge(reconciliation_routes(reconciliations))
            )
            .await
        ))
        .unwrap();
        let neighbours = Neighbours {
            membership: others.clone(),
            banking: others,
            money: ledger.clone(),
        };
        let service = Payment::start_among(postgres, test_policy(), jaypay, neighbours).await;
        assert_eq!(
            service.payments.activate_refund_line().await,
            Ok(RefundLineActivation::Activated)
        );
        Self {
            service: Arc::new(service),
            money,
            ledger,
        }
    }

    async fn ledger(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self
            .service
            .send(
                self.service
                    .client()
                    .post(format!(
                        "{}{path}",
                        self.ledger.as_str().trim_end_matches('/')
                    ))
                    .header("content-type", "application/json")
                    .body(body.to_string()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
        answer
    }

    async fn paid(&self) -> Paid {
        let service = &self.service;
        let payer = service.jaypay.member_with_balance(0);
        self.ledger(
            "/money/create-member-money",
            json!({ "membershipId": payer }),
        )
        .await;
        let credited = self
            .ledger(
                "/money/increase",
                json!({"requestId": request_id(), "targetMembershipId": payer, "amount": PRICE}),
            )
            .await;
        assert_eq!(credited["moneyChangingResultStatus"], 1, "{credited}");
        let merchant = service
            .jaypay
            .merchant_with_account("KB", &format!("acct-{}", Uuid::new_v4().simple()));
        let answer = service
            .pay(&payment(
                &request_id(),
                &payer,
                &merchant,
                &PRICE.to_string(),
            ))
            .await;
        assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
        assert_eq!(answer["fee"], FEE, "{answer}");
        let (status, issued) = service
            .send(
                service.by_staff(
                    service
                        .client()
                        .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
                ),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        Paid {
            merchant,
            credential: issued["key"].as_str().unwrap().to_owned(),
            payment_id: answer["paymentId"].as_i64().unwrap(),
        }
    }

    async fn refunded(&self, paid: &Paid) -> Value {
        let service = &self.service;
        let (status, answer) = service
            .send(
                service
                    .client()
                    .post(format!(
                        "{}/payments/{}/refunds",
                        service.service, paid.payment_id
                    ))
                    .header("content-type", "application/json")
                    .header("Idempotency-Key", Uuid::new_v4().to_string())
                    .bearer_auth(&paid.credential)
                    .body(json!({"amount": REFUNDED, "reason": "DUPLICATE"}).to_string()),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        answer
    }

    async fn in_money<T>(&self, sql: &'static str, of: &str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        sqlx::query_scalar(sql)
            .bind(of)
            .fetch_one(self.money.pool())
            .await
            .unwrap()
    }

    async fn sides(&self, paid: &Paid) -> Sides {
        let payment_id = paid.payment_id.to_string();
        let (of_payment, status): (bool, String) =
            sqlx::query_as("SELECT after_payout, refund_status FROM refund WHERE payment_id = $1")
                .bind(paid.payment_id)
                .fetch_one(self.service.database.pool())
                .await
                .unwrap();
        assert_eq!(status, "SUCCEEDED");
        let owed_by_payment: Option<i64> =
            sqlx::query_scalar("SELECT payout_owed FROM payment WHERE payment_id = $1")
                .bind(paid.payment_id)
                .fetch_one(self.service.database.pool())
                .await
                .unwrap();
        let mut sent: Vec<i64> = self.service.jaypay.with(|ledger| {
            ledger
                .asked
                .iter()
                .filter(|transfer| {
                    transfer
                        .to_string()
                        .contains(&format!("settlement-{payment_id}"))
                })
                .map(|transfer| transfer["moneyAmount"].as_i64().unwrap())
                .collect()
        });
        sent.dedup();
        Sides {
            of_payment,
            of_money: self
                .in_money(
                    "SELECT after_payout FROM payment_refund WHERE payment_id = $1::bigint",
                    &payment_id,
                )
                .await,
            owed_by_payment,
            owed_by_money: self
                .in_money(
                    "SELECT (SELECT owed FROM payout_obligation WHERE payment_id = $1::bigint)",
                    &payment_id,
                )
                .await,
            receivable: self
                .in_money(
                    "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line \
                     WHERE account_type = 'MERCHANT_RECEIVABLES' AND account_owner = $1",
                    &paid.merchant,
                )
                .await,
            payables: self
                .in_money(
                    "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line \
                     WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
                    &paid.merchant,
                )
                .await,
            sent,
        }
    }

    async fn asked_otherwise(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM payment_refund WHERE asked_after_payout <> after_payout",
        )
        .fetch_one(self.money.pool())
        .await
        .unwrap()
    }
}

fn before_the_payout() -> Sides {
    Sides {
        of_payment: false,
        of_money: false,
        owed_by_payment: Some(PRICE - FEE - SHARE_REFUNDED),
        owed_by_money: Some(PRICE - FEE - SHARE_REFUNDED),
        receivable: 0,
        payables: 0,
        sent: vec![PRICE - FEE - SHARE_REFUNDED],
    }
}

fn after_the_payout() -> Sides {
    Sides {
        of_payment: true,
        of_money: true,
        owed_by_payment: Some(PRICE - FEE),
        owed_by_money: Some(PRICE - FEE),
        receivable: SHARE_REFUNDED,
        payables: 0,
        sent: vec![PRICE - FEE],
    }
}

#[tokio::test]
async fn payment_reproduces_the_ledger_controls_and_detects_a_swapped_merchant_or_owner() {
    use payment_service::domain::debit_check::{Boundary, Controls, Entry, Line};

    let beside = Beside::start().await;
    let paid = beside.paid().await;
    let snapshot = money_service::adapter::debit_snapshot::capture(&beside.money, 1, 100)
        .await
        .unwrap();
    let expected = snapshot.controls;
    let boundary = Boundary {
        generation: snapshot.generation,
        watermark: snapshot.watermark,
        cutoff: snapshot.cutoff,
    };
    assert_eq!(snapshot.debits.len(), 1);
    let debit = snapshot.debits.into_iter().next().unwrap();
    let mut entry = Entry {
        key: debit.key,
        merchant: debit.merchant,
        lines: debit
            .lines
            .into_iter()
            .map(|line| Line {
                account: line.account_type,
                owner: line.account_owner,
                currency: line.currency,
                amount: line.amount,
            })
            .collect(),
    };
    assert_eq!(entry.merchant, paid.merchant);
    let original = Controls::ledger(boundary, [&entry]).unwrap();
    assert_eq!(original.boundary.generation, expected.generation);
    assert_eq!(original.boundary.watermark, expected.watermark);
    assert_eq!(original.boundary.cutoff, expected.cutoff);
    assert_eq!(original.digests, expected.digests);
    assert_eq!(
        (original.gross, original.net),
        (expected.gross, expected.net)
    );
    assert_eq!(original.gross, i128::from(PRICE));
    assert_eq!(original.net, i128::from(PRICE - FEE));

    let detects = |changed: &Entry| {
        let controls = Controls::ledger(boundary, [changed]).unwrap();
        assert_eq!(
            (controls.gross, controls.net),
            (expected.gross, expected.net)
        );
        assert_ne!(controls.digests, expected.digests);
    };
    fn wallet_owner(entry: &mut Entry) -> &mut String {
        &mut entry
            .lines
            .iter_mut()
            .find(|line| line.account == "WALLET")
            .unwrap()
            .owner
    }
    entry.merchant = wallet_owner(&mut entry).clone();
    detects(&entry);
    *wallet_owner(&mut entry) = paid.merchant.clone();
    detects(&entry);
    entry.merchant = paid.merchant;
    detects(&entry);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_and_a_payout_of_one_payment_asked_at_once_agree_in_both_databases() {
    let beside = Arc::new(Beside::start().await);
    let mut seen = Vec::new();
    for round in 0..8 {
        let paid = Arc::new(beside.paid().await);
        let at_once = Arc::new(tokio::sync::Barrier::new(2));
        let refunding = {
            let (beside, paid, at_once) = (beside.clone(), paid.clone(), at_once.clone());
            tokio::spawn(async move {
                at_once.wait().await;
                beside.refunded(&paid).await
            })
        };
        let settling = {
            let (beside, at_once) = (beside.clone(), at_once.clone());
            tokio::spawn(async move {
                at_once.wait().await;
                beside.service.settle().await;
            })
        };
        let answer = refunding.await.unwrap();
        settling.await.unwrap();
        beside.service.sweep_refunds().await;
        beside.service.settle().await;
        beside.service.settle().await;

        let sides = beside.sides(&paid).await;
        assert!(
            sides == before_the_payout() || sides == after_the_payout(),
            "round {round}: {sides:?} after {answer}"
        );
        assert_eq!(
            beside.service.status_of(paid.payment_id).await,
            "SETTLED",
            "round {round}: {sides:?}"
        );
        seen.push(sides.of_money);
    }
    beside.service.payments.reconcile_merchants().await.unwrap();
    let (status, found) = beside
        .service
        .get("/settlement/merchant-reconciliation")
        .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["mismatches"], json!([]), "{seen:?}: {found}");
}

struct Suspended {
    resumed: Arc<Barrier>,
    run: tokio::task::JoinHandle<SettlementRun>,
}

impl Suspended {
    async fn before_the_ledger_is_asked(service: &Arc<Payment>) -> Self {
        let reached = Arc::new(Barrier::new(2));
        let resumed = Arc::new(Barrier::new(2));
        let (reaches, waits) = (reached.clone(), resumed.clone());
        fail_parallel::cfg_callback(
            service.payments.failpoints(),
            SETTLEMENT_BEFORE_RECORD,
            move || {
                tokio::task::block_in_place(|| {
                    reaches.wait();
                    waits.wait();
                });
            },
        )
        .unwrap();
        let payments = service.payments.clone();
        let run = tokio::spawn(async move { payments.settle_paid_payments().await.unwrap() });
        tokio::task::spawn_blocking(move || reached.wait())
            .await
            .unwrap();
        Self { resumed, run }
    }

    async fn resume(self, service: &Payment) -> SettlementRun {
        fail_parallel::remove(service.payments.failpoints(), SETTLEMENT_BEFORE_RECORD);
        tokio::task::spawn_blocking(move || self.resumed.wait())
            .await
            .unwrap();
        self.run.await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_the_ledger_takes_before_a_payout_that_only_started_is_before_it_in_both_databases_and_the_next_run_pays_what_is_left()
 {
    let beside = Beside::start().await;
    let paid = beside.paid().await;
    let run = Suspended::before_the_ledger_is_asked(&beside.service).await;

    let refund = beside.refunded(&paid).await;
    run.resume(&beside.service).await;

    assert_eq!(
        (&refund["refundStatus"], &refund["afterPayout"]),
        (&json!("SUCCEEDED"), &json!(false)),
        "{refund}"
    );
    assert_eq!(beside.asked_otherwise().await, 1);
    assert_eq!(beside.service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(beside.service.status_of(paid.payment_id).await, "PAID");
    let hold: Option<String> =
        sqlx::query_scalar("SELECT settlement_hold FROM payment WHERE payment_id = $1")
            .bind(paid.payment_id)
            .fetch_one(beside.service.database.pool())
            .await
            .unwrap();
    assert_eq!(hold, None);
    beside.service.settle().await;

    assert_eq!(beside.sides(&paid).await, before_the_payout());
    assert_eq!(beside.service.status_of(paid.payment_id).await, "SETTLED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_after_the_ledger_recorded_the_payout_is_after_it_in_both_databases() {
    let beside = Beside::start().await;
    let paid = beside.paid().await;
    beside.service.settle().await;

    let refund = beside.refunded(&paid).await;

    assert_eq!(refund["afterPayout"], true, "{refund}");
    assert_eq!(beside.asked_otherwise().await, 0);
    assert_eq!(beside.sides(&paid).await, after_the_payout());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_the_ledger_took_before_a_started_payout_whose_answer_was_lost_raises_no_mismatch_and_ends_before_it()
 {
    let beside = Beside::start().await;
    let paid = beside.paid().await;
    let run = Suspended::before_the_ledger_is_asked(&beside.service).await;
    let failpoints = beside.service.payments.failpoints();
    fail_parallel::cfg(failpoints.clone(), REFUND_AFTER_LEDGER, "panic").unwrap();
    let died = beside
        .service
        .client()
        .post(format!(
            "{}/payments/{}/refunds",
            beside.service.service, paid.payment_id
        ))
        .bearer_auth(&paid.credential)
        .header("Idempotency-Key", Uuid::new_v4().to_string())
        .json(&json!({"amount": REFUNDED, "reason": "DUPLICATE"}))
        .send()
        .await;
    assert!(died.is_err(), "the refund did not die after the ledger");
    fail_parallel::remove(failpoints, REFUND_AFTER_LEDGER);

    beside.service.payments.reconcile_merchants().await.unwrap();
    let (_, found) = beside
        .service
        .get("/settlement/merchant-reconciliation")
        .await;
    assert_eq!(found["mismatches"], json!([]), "{found}");
    run.resume(&beside.service).await;
    beside.service.sweep_refunds().await;
    beside.service.settle().await;

    assert_eq!(beside.sides(&paid).await, before_the_payout());
    assert_eq!(beside.service.status_of(paid.payment_id).await, "SETTLED");
}
