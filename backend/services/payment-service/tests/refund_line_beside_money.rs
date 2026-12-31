mod support;

use std::sync::{Arc, Barrier};

use money_service::{
    adapter::{
        payment_records::{Kept, records_of},
        refund_records::{self, RefundAsked, RefundKept},
    },
    domain::PaymentRefund,
    ledger::Command,
};
use payment_service::{
    application::SettlementRun,
    failpoints::{REFUND_AFTER_LEDGER, REFUND_BEFORE_LEDGER, SETTLEMENT_BEFORE_RECORD},
};
use reqwest::StatusCode;
use serde_json::json;
use support::{
    Payment,
    beside::{Beside, FEE, PRICE, Paid, REFUNDED},
};
use uuid::Uuid;

const SHARE_REFUNDED: i64 = 1_950;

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
                .batches_prepared
                .iter()
                .filter(|batch| batch["merchantId"] == paid.merchant.as_str())
                .map(|batch| batch["amount"].as_i64().unwrap())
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
async fn the_ledger_tells_a_payment_with_the_payer_the_merchant_the_price_and_the_fee_it_kept() {
    let beside = Beside::start().await;
    let paid = beside.paid().await;
    let (payer, merchant, price, fee): (String, String, i64, i64) = sqlx::query_as(
        "SELECT request_membership_id::text, franchise_id::text, request_price::bigint, fee::bigint \
         FROM payment WHERE payment_id = $1",
    )
    .bind(paid.payment_id)
    .fetch_one(beside.service.database.pool())
    .await
    .unwrap();

    let read = records_of(
        beside.money.pool(),
        "payment-service",
        &[format!("payment-{}-decrease", paid.payment_id)],
    )
    .await
    .unwrap();

    assert_eq!((price, fee), (PRICE, FEE));
    assert_eq!(read.payments.len(), 1);
    assert_eq!(
        read.payments[0].kept,
        Kept::Debited {
            payer,
            merchant,
            price,
            fee,
        }
    );
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct RefundOfPayment {
    refund_id: i64,
    entry_key: String,
    debit_request_id: String,
    payer_id: String,
    merchant_id: String,
    amount: i64,
    fee: i64,
    after_payout: bool,
    asked_after_payout: Option<bool>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_ledger_tells_a_refund_with_the_values_that_payment_service_kept_of_it() {
    let beside = Beside::start().await;
    for after_payout in [false, true] {
        let paid = beside.paid().await;
        if after_payout {
            beside.service.settle().await;
        }
        beside.refunded(&paid).await;
        let of_payment: RefundOfPayment = sqlx::query_as(
            "SELECT refund_id, ledger_entry_key AS entry_key, \
             'payment-' || payment_id || '-decrease' AS debit_request_id, payer_id::text AS payer_id, \
             merchant_id::text AS merchant_id, amount::bigint AS amount, fee_back::bigint AS fee, \
             after_payout, asked_after_payout FROM refund WHERE payment_id = $1 AND refund_status = 'SUCCEEDED'",
        )
        .bind(paid.payment_id)
        .fetch_one(beside.service.database.pool())
        .await
        .unwrap();
        assert_eq!(of_payment.after_payout, after_payout);
        let asked = RefundAsked {
            payment_id: paid.payment_id,
            refund_id: of_payment.refund_id,
        };

        let read = refund_records::records_of(beside.money.pool(), &[asked].into())
            .await
            .unwrap();

        assert_eq!(read.refunds.len(), 1);
        let RefundKept::Refunded(told) = &read.refunds[0].kept else {
            panic!("{:?}", read.refunds);
        };
        let refund = told.refund.clone();
        assert_eq!(refund.payment_id, paid.payment_id.to_string());
        assert_eq!(
            RefundOfPayment {
                refund_id: refund.refund_id.parse().unwrap(),
                entry_key: told.entry_key.clone(),
                debit_request_id: refund.debit_request_id,
                payer_id: refund.payer_id,
                merchant_id: refund.merchant_id,
                amount: refund.amount,
                fee: refund.fee,
                after_payout: refund.after_payout,
                asked_after_payout: told.asked_after_payout,
            },
            of_payment
        );
        let total = &read.payments[0];
        assert_eq!(
            (total.refund_count, total.amount, total.fee),
            (1, of_payment.amount, of_payment.fee)
        );
    }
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
        service.the_next_payout_day_begins().await;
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
        let run = tokio::spawn(async move {
            payments
                .pay_merchants_by_batch(&support::batches::tokyo(), &support::Unleased)
                .await
                .unwrap()
        });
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

const FIRST_SENT_THE_EARLIER_WAY: &str =
    "UPDATE refund SET line_mode = 'LEGACY' WHERE refund_status = 'REQUESTED'";
const FIRST_SENT_BEFORE_THE_MODE_WAS_KEPT: &str = "UPDATE refund SET line_mode = NULL, asked_after_payout = NULL WHERE refund_status = 'REQUESTED'";
const EARLIER_WAYS: [(Ledger, &str); 4] = [
    (Ledger::HoldsIt, FIRST_SENT_THE_EARLIER_WAY),
    (Ledger::NeverGotIt, FIRST_SENT_THE_EARLIER_WAY),
    (Ledger::HoldsIt, FIRST_SENT_BEFORE_THE_MODE_WAS_KEPT),
    (Ledger::NeverGotIt, FIRST_SENT_BEFORE_THE_MODE_WAS_KEPT),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ledger {
    HoldsIt,
    NeverGotIt,
}

impl Beside {
    async fn refund_sent_the_earlier_way(
        &self,
        paid: &Paid,
        ledger: Ledger,
        earlier_way: &str,
    ) -> i64 {
        let failpoints = self.service.payments.failpoints();
        fail_parallel::cfg(failpoints.clone(), REFUND_BEFORE_LEDGER, "panic").unwrap();
        let died = self
            .service
            .client()
            .post(format!(
                "{}/payments/{}/refunds",
                self.service.service, paid.payment_id
            ))
            .bearer_auth(&paid.credential)
            .header("Idempotency-Key", Uuid::new_v4().to_string())
            .json(&json!({"amount": REFUNDED, "reason": "DUPLICATE"}))
            .send()
            .await;
        assert!(died.is_err(), "the refund did not die before the ledger");
        fail_parallel::remove(failpoints, REFUND_BEFORE_LEDGER);
        sqlx::raw_sql(sqlx::AssertSqlSafe(earlier_way))
            .execute(self.service.database.pool())
            .await
            .unwrap();
        let (refund_id, payer, fee, after_payout): (i64, i64, i64, bool) = sqlx::query_as(
            "SELECT refund_id, payer_id, fee_back, after_payout FROM refund \
             WHERE payment_id = $1 AND line_mode IS DISTINCT FROM 'LEDGER'",
        )
        .bind(paid.payment_id)
        .fetch_one(self.service.database.pool())
        .await
        .unwrap();
        if ledger == Ledger::HoldsIt {
            let chosen = PaymentRefund {
                payment_id: paid.payment_id.to_string(),
                refund_id: refund_id.to_string(),
                debit_request_id: format!("payment-{}-decrease", paid.payment_id),
                payer_id: payer.to_string(),
                merchant_id: paid.merchant.clone(),
                amount: REFUNDED,
                fee,
                after_payout,
            };
            let decided = self
                .ledger(
                    "/ledger/refund-decisions",
                    json!({
                        "paymentId": chosen.payment_id,
                        "refundId": chosen.refund_id,
                        "debitRequestId": chosen.debit_request_id,
                        "payerId": chosen.payer_id,
                        "merchantId": chosen.merchant_id,
                        "amount": chosen.amount,
                        "fee": chosen.fee,
                        "afterPayout": chosen.after_payout,
                    }),
                )
                .await;
            assert_eq!(decided["afterPayout"], false, "{decided}");
            self.kept_as_the_route_that_is_gone_recorded_it(&chosen)
                .await;
        }
        refund_id
    }

    async fn kept_as_the_route_that_is_gone_recorded_it(&self, chosen: &PaymentRefund) {
        let mut statements = vec![
            "UPDATE payment_refund SET after_payout = $4, asked_after_payout = NULL \
             WHERE entry_key = $1 AND $2 <> '' AND $3 <> ''",
        ];
        if chosen.after_payout {
            statements.extend([
                "UPDATE ledger_line SET account_type = 'MERCHANT_RECEIVABLES' \
                 WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES' AND $2 <> '' AND $3 <> '' AND $4",
                "UPDATE ledger_command SET fingerprint = $2 \
                 WHERE business_id = $1 AND operation = 'PAYMENT_REFUND' AND $3 <> '' AND $4",
                "UPDATE account_balance SET booked = (SELECT -sum(amount) FROM ledger_line \
                                                      WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $3) \
                 WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $3 AND $1 <> '' AND $2 <> '' AND $4",
            ]);
        }
        for statement in statements {
            let changed = sqlx::query(statement)
                .bind(chosen.key())
                .bind(Command::payment_refund(None, chosen).fingerprint())
                .bind(&chosen.merchant_id)
                .bind(chosen.after_payout)
                .execute(self.money.pool())
                .await
                .unwrap();
            assert_eq!(changed.rows_affected(), 1, "{statement}");
        }
    }

    async fn settles_and_a_person_settles_again(&self, paid: &Paid) {
        for _ in 0..2 {
            self.service.sweep_refunds().await;
            self.service.settle().await;
            self.service
                .send(
                    self.service
                        .client()
                        .post(format!(
                            "{}/settlement/unpaid-payments/{}/settle-again",
                            self.service.service, paid.payment_id
                        ))
                        .header("x-jaypay-staff", "operator-1")
                        .json(&json!({"reasonCode": "OTHER", "reason": "The payment waits", "reference": "CASE-748"})),
                )
                .await;
        }
    }

    async fn kept_quote(&self, paid: &Paid) -> (Option<i64>, Option<String>, String) {
        sqlx::query_as(
            "SELECT payout_owed, settlement_hold, payment_status FROM payment WHERE payment_id = $1",
        )
        .bind(paid.payment_id)
        .fetch_one(self.service.database.pool())
        .await
        .unwrap()
    }

    async fn counts_after_the_payout(&self, refund_id: i64) -> (String, bool) {
        sqlx::query_as("SELECT refund_status, after_payout FROM refund WHERE refund_id = $1")
            .bind(refund_id)
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_open_refund_sent_the_earlier_way_before_the_payout_keeps_its_payment_from_being_paid_out()
 {
    for (ledger, earlier_way) in EARLIER_WAYS {
        let beside = Beside::start().await;
        let paid = beside.paid().await;
        let refund = beside
            .refund_sent_the_earlier_way(&paid, ledger, earlier_way)
            .await;

        beside.settles_and_a_person_settles_again(&paid).await;

        assert_eq!(
            beside.service.jaypay.sent(),
            Vec::<String>::new(),
            "{ledger:?} {earlier_way}"
        );
        assert_eq!(
            beside.kept_quote(&paid).await,
            (None, None, "PAID".to_owned()),
            "{ledger:?} {earlier_way}"
        );
        assert_eq!(
            beside.counts_after_the_payout(refund).await,
            ("REQUESTED".to_owned(), false),
            "{ledger:?} {earlier_way}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_open_refund_sent_the_earlier_way_after_a_started_payout_leaves_its_amount_and_holds_the_next_payout_of_the_merchant()
 {
    for (ledger, earlier_way) in EARLIER_WAYS {
        let beside = Beside::start().await;
        let paid = beside.paid().await;
        let run = Suspended::before_the_ledger_is_asked(&beside.service).await;
        let refund = beside
            .refund_sent_the_earlier_way(&paid, ledger, earlier_way)
            .await;

        run.resume(&beside.service).await;
        let next = beside.paid_to(&paid.merchant).await;
        beside.settles_and_a_person_settles_again(&paid).await;

        assert_eq!(
            beside.service.status_of(next).await,
            "PAID",
            "{ledger:?} {earlier_way}"
        );
        let sent = beside.service.jaypay.sent();
        assert_eq!(sent.len(), 1, "{ledger:?} {earlier_way}: {sent:?}");
        assert_eq!(
            beside.kept_quote(&paid).await,
            (Some(PRICE - FEE), None, "SETTLED".to_owned()),
            "{ledger:?} {earlier_way}"
        );
        assert_eq!(
            beside.counts_after_the_payout(refund).await,
            ("REQUESTED".to_owned(), true),
            "{ledger:?} {earlier_way}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_later_refund_before_the_payout_beside_an_open_one_sent_the_earlier_way_after_it_keeps_the_quote_and_sends_nothing()
 {
    for (ledger, earlier_way) in EARLIER_WAYS {
        let beside = Beside::start().await;
        let paid = beside.paid().await;
        let run = Suspended::before_the_ledger_is_asked(&beside.service).await;
        let earlier = beside
            .refund_sent_the_earlier_way(&paid, ledger, earlier_way)
            .await;

        let later = beside.refunded(&paid).await;
        let once_decided = beside.kept_quote(&paid).await;
        run.resume(&beside.service).await;
        beside.settles_and_a_person_settles_again(&paid).await;

        assert_eq!(
            (&later["refundStatus"], &later["afterPayout"]),
            (&json!("SUCCEEDED"), &json!(false)),
            "{ledger:?} {earlier_way}: {later}"
        );
        assert_eq!(
            once_decided.0,
            Some(PRICE - FEE),
            "{ledger:?} {earlier_way}"
        );
        assert_eq!(
            beside.counts_after_the_payout(earlier).await,
            ("REQUESTED".to_owned(), true),
            "{ledger:?} {earlier_way}"
        );
        assert_eq!(
            beside.service.jaypay.sent(),
            Vec::<String>::new(),
            "{ledger:?} {earlier_way}"
        );
        assert_eq!(
            beside.kept_quote(&paid).await,
            (
                Some(PRICE - FEE),
                Some("LEDGER_REFUSED".to_owned()),
                "PAID".to_owned()
            ),
            "{ledger:?} {earlier_way}"
        );
    }
}

const STOOD_WITHOUT_A_WALLET: &str =
    "UPDATE refund SET refund_status = 'NO_WALLET_TO_RECEIVE' WHERE refund_status = 'REQUESTED'";

impl Beside {
    async fn paid_by(&self, payer: &str) -> Paid {
        let merchant = self.a_merchant().await;
        let (payment_id, answer) = self.pays(payer, &merchant).await;
        assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
        let (status, issued) = self
            .service
            .send(self.service.by_staff(self.service.client().post(format!(
                "{}/merchants/{merchant}/api-keys",
                self.service.service
            ))))
            .await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        Paid {
            merchant,
            credential: issued["key"].as_str().unwrap().to_owned(),
            payment_id,
        }
    }

    async fn wallet_of(&self, member: &str) -> i64 {
        self.in_money(
            "SELECT balance FROM wallet WHERE membership_id = $1::bigint",
            member,
        )
        .await
    }

    async fn status_of_the_refund(&self, paid: &Paid) -> String {
        sqlx::query_scalar("SELECT refund_status FROM refund WHERE payment_id = $1")
            .bind(paid.payment_id)
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_to_a_payer_who_is_no_longer_valid_succeeds_and_reaches_the_wallet() {
    let beside = Beside::start().await;
    let payer = beside.payer_with(PRICE).await;
    let paid = beside.paid_by(&payer).await;
    beside
        .service
        .jaypay
        .with(|members| members.invalid.insert(payer.clone()));

    let refund = beside.refunded(&paid).await;

    assert_eq!(refund["refundStatus"], "SUCCEEDED", "{refund}");
    assert_eq!(beside.wallet_of(&payer).await, REFUNDED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_that_stood_without_a_wallet_succeeds_when_staff_ask_again_and_not_before() {
    let beside = Beside::start().await;
    let payer = beside.payer_with(PRICE).await;
    let paid = beside.paid_by(&payer).await;
    beside
        .service
        .jaypay
        .with(|members| members.invalid.insert(payer.clone()));
    let failpoints = beside.service.payments.failpoints();
    fail_parallel::cfg(failpoints.clone(), REFUND_BEFORE_LEDGER, "panic").unwrap();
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
    assert!(died.is_err(), "the refund did not die before the ledger");
    fail_parallel::remove(failpoints, REFUND_BEFORE_LEDGER);
    sqlx::raw_sql(STOOD_WITHOUT_A_WALLET)
        .execute(beside.service.database.pool())
        .await
        .unwrap();
    let refund_id: i64 = sqlx::query_scalar(
        "SELECT refund_id FROM refund WHERE payment_id = $1 AND line_mode = 'LEDGER'",
    )
    .bind(paid.payment_id)
    .fetch_one(beside.service.database.pool())
    .await
    .unwrap();

    beside.service.sweep_refunds().await;
    let swept = beside.status_of_the_refund(&paid).await;
    let (status, asked) = beside
        .service
        .send(
            beside
                .service
                .client()
                .post(format!(
                    "{}/settlement/refunds/{refund_id}/ask-again",
                    beside.service.service
                ))
                .header("x-jaypay-staff", "operator-1")
                .json(&json!({"reasonCode": "OTHER", "reason": "The ledger takes returned money now", "reference": "CASE-1095"})),
        )
        .await;

    assert_eq!(swept, "NO_WALLET_TO_RECEIVE");
    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["refundStatus"], "SUCCEEDED", "{asked}");
    assert_eq!(beside.wallet_of(&payer).await, REFUNDED);
}
