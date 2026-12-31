mod support;

use jaypay_common::metrics::Gauge;
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::MerchantReconciliations,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::Payment;

const STAFF: &str = "operator-kim";

struct Merchants {
    service: Payment,
    off: String,
    other: String,
    off_payment: i64,
    other_payment: i64,
}

impl Merchants {
    async fn paid() -> Self {
        let service = Payment::start().await;
        let off = service.merchant_with_account("jaybank", "100-1").await;
        let other = service.merchant_with_account("otherbank", "200-2").await;
        let off_payment = service.paid(&off, 9700).await;
        let other_payment = service.paid(&other, 4850).await;
        Self {
            service,
            off,
            other,
            off_payment,
            other_payment,
        }
    }

    async fn settled_and_paid_again(mut self) -> Self {
        self.service.settle().await;
        assert_eq!(self.service.status_of(self.off_payment).await, "SETTLED");
        assert_eq!(self.service.status_of(self.other_payment).await, "SETTLED");
        self.off_payment = self.service.paid(&self.off, 970).await;
        self.other_payment = self.service.paid(&self.other, 485).await;
        self
    }

    async fn reconciled(&self) -> Value {
        self.service
            .payments
            .reconcile_merchants()
            .await
            .unwrap()
            .unwrap();
        self.mismatches().await
    }

    async fn mismatches(&self) -> Value {
        let (status, body) = self
            .service
            .get("/settlement/merchant-reconciliation")
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn status_of(&self, merchant: &str) -> Value {
        let (status, body) = self
            .service
            .get(&format!("/merchants/{merchant}/reconciliation"))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn reason_of(&self, payment: i64) -> Option<String> {
        let (status, body) = self.service.get("/settlement/unpaid-payments").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["payments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|waiting| waiting["paymentId"] == payment)
            .map(|waiting| waiting["reason"].as_str().unwrap().to_owned())
    }

    async fn holds_only_the_merchant_that_is_off(&self, equation: &str) {
        let listed = self.reconciled().await;
        let mismatches = listed["mismatches"].as_array().unwrap();
        assert_eq!(mismatches.len(), 1, "{listed}");
        assert_eq!(mismatches[0]["merchantId"], self.off.as_str(), "{listed}");
        assert_eq!(mismatches[0]["equation"], equation, "{listed}");
        assert_eq!(mismatches[0]["holdsPayouts"], true, "{listed}");
        assert!(listed["checkedAt"].is_string(), "{listed}");

        self.service.settle().await;

        assert_eq!(self.service.status_of(self.off_payment).await, "PAID");
        assert_eq!(
            self.reason_of(self.off_payment).await.as_deref(),
            Some("MERCHANT_NOT_RECONCILED")
        );
        assert_eq!(self.service.status_of(self.other_payment).await, "SETTLED");
        assert_eq!(self.status_of(&self.off).await["status"], "NOT_RECONCILED");
        assert_eq!(self.status_of(&self.other).await["status"], "RECONCILED");
        let metrics = self.service.metrics().await;
        assert_eq!(
            series(
                &metrics,
                "jaypay_merchant_reconciliation_mismatched_merchants"
            )
            .as_deref(),
            Some("1"),
            "{metrics}"
        );
        assert!(
            series(
                &metrics,
                "jaypay_merchant_reconciliation_oldest_mismatch_age_seconds"
            )
            .is_some(),
            "{metrics}"
        );
        assert!(
            series(&metrics, "jaypay_merchant_reconciliation_timestamp_seconds").is_some(),
            "{metrics}"
        );
    }

    async fn pays_out_once_it_reconciles_again(&self) {
        self.service.payments.reconcile_merchants().await.unwrap();
        self.service.settle().await;

        assert_eq!(self.service.status_of(self.off_payment).await, "SETTLED");
        assert_eq!(self.mismatches().await["mismatches"], json!([]));
        assert_eq!(self.status_of(&self.off).await["status"], "RECONCILED");
        let resolved: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM merchant_reconciliation_mismatch WHERE resolved_at IS NOT NULL",
        )
        .fetch_one(self.service.database.pool())
        .await
        .unwrap();
        assert_eq!(resolved, 1);
        assert_eq!(
            series(
                &self.service.metrics().await,
                "jaypay_merchant_reconciliation_mismatched_merchants"
            )
            .as_deref(),
            Some("0")
        );
    }
}

fn series(metrics: &str, name: &str) -> Option<String> {
    let prefix = format!("{name} ");
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(str::to_owned)
}

type ReviewAction = (
    Option<i64>,
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
);
#[tokio::test]
async fn payables_the_ledger_holds_apart_from_the_paid_payments_hold_only_that_merchant() {
    let merchants = Merchants::paid().await;
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [-1, 0, 0]);

    merchants
        .holds_only_the_merchant_that_is_off("PAYABLES")
        .await;

    merchants
        .service
        .jaypay
        .with(|ledger| ledger.merchant_ledger_shifts.clear());
    merchants.pays_out_once_it_reconciles_again().await;
}

#[tokio::test]
async fn open_payouts_the_ledger_holds_apart_from_the_payouts_tried_hold_only_that_merchant() {
    let merchants = Merchants::paid().await;
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [-9701, 9701, 0]);

    merchants
        .holds_only_the_merchant_that_is_off("OPEN_PAYOUTS")
        .await;

    merchants
        .service
        .jaypay
        .with(|ledger| ledger.merchant_ledger_shifts.clear());
    merchants.pays_out_once_it_reconciles_again().await;
}

#[tokio::test]
async fn confirmed_payouts_the_ledger_holds_apart_from_the_settled_payments_hold_only_that_merchant()
 {
    let merchants = Merchants::paid().await.settled_and_paid_again().await;
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [0, 1, -1]);

    merchants
        .holds_only_the_merchant_that_is_off("CONFIRMED_PAYOUTS")
        .await;

    merchants
        .service
        .jaypay
        .with(|ledger| ledger.merchant_ledger_shifts.clear());
    merchants.pays_out_once_it_reconciles_again().await;
}

#[tokio::test]
async fn sales_that_are_not_the_payouts_and_the_fees_hold_only_that_merchant() {
    let merchants = Merchants::paid().await;
    sqlx::query("ALTER TABLE payment DROP CONSTRAINT payment_fee_and_payout_make_the_price")
        .execute(merchants.service.database.pool())
        .await
        .unwrap();
    let changed =
        sqlx::query("UPDATE payment SET request_price = request_price + 1 WHERE payment_id = $1")
            .bind(merchants.off_payment)
            .execute(merchants.service.database.pool())
            .await
            .unwrap();
    assert_eq!(changed.rows_affected(), 1);

    merchants.holds_only_the_merchant_that_is_off("SALES").await;

    sqlx::query("UPDATE payment SET request_price = request_price - 1 WHERE payment_id = $1")
        .bind(merchants.off_payment)
        .execute(merchants.service.database.pool())
        .await
        .unwrap();
    merchants.pays_out_once_it_reconciles_again().await;
}

#[tokio::test]
async fn a_settled_payment_without_its_one_batch_that_moved_holds_only_that_merchant() {
    let merchants = Merchants::paid().await;
    let settled = merchants.off_payment;
    let merchants = merchants.settled_and_paid_again().await;
    let pool = merchants.service.database.pool();
    sqlx::query("CREATE TABLE link_of_the_settled AS SELECT * FROM payout_batch_payment WHERE payment_id = $1")
        .bind(settled)
        .execute(pool)
        .await
        .unwrap();
    let unlinked = sqlx::query("DELETE FROM payout_batch_payment WHERE payment_id = $1")
        .bind(settled)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(unlinked.rows_affected(), 1);

    merchants
        .holds_only_the_merchant_that_is_off("SETTLED_PAYOUTS")
        .await;

    sqlx::query("INSERT INTO payout_batch_payment SELECT * FROM link_of_the_settled")
        .execute(pool)
        .await
        .unwrap();
    merchants.pays_out_once_it_reconciles_again().await;
}

#[tokio::test]
async fn fees_the_ledger_earned_apart_from_the_paid_payments_are_shown_and_hold_no_merchant() {
    let merchants = Merchants::paid().await;
    merchants
        .service
        .jaypay
        .with(|ledger| ledger.fee_revenue_shift = 5);

    let listed = merchants.reconciled().await;

    let mismatches = listed["mismatches"].as_array().unwrap();
    assert_eq!(mismatches.len(), 1, "{listed}");
    assert_eq!(mismatches[0]["merchantId"], Value::Null, "{listed}");
    assert_eq!(mismatches[0]["equation"], "FEES", "{listed}");
    assert_eq!(mismatches[0]["expected"], 600, "{listed}");
    assert_eq!(mismatches[0]["found"], 605, "{listed}");
    assert_eq!(mismatches[0]["holdsPayouts"], false, "{listed}");
    merchants.service.settle().await;
    assert_eq!(
        merchants.service.status_of(merchants.off_payment).await,
        "SETTLED"
    );
    let metrics = merchants.service.metrics().await;
    assert_eq!(
        series(
            &metrics,
            "jaypay_merchant_reconciliation_mismatched_merchants"
        )
        .as_deref(),
        Some("0")
    );
    assert_ne!(
        series(
            &metrics,
            "jaypay_merchant_reconciliation_oldest_mismatch_age_seconds"
        ),
        None
    );
}

#[tokio::test]
async fn the_run_that_first_sees_a_mismatch_holds_the_payouts_of_that_merchant() {
    let merchants = Merchants::paid().await;
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [-1, 0, 0]);

    merchants.service.settle().await;

    let listed = merchants.mismatches().await;
    assert_eq!(listed["mismatches"][0]["equation"], "PAYABLES", "{listed}");
    assert_eq!(listed["mismatches"][0]["holdsPayouts"], true, "{listed}");
    assert_eq!(
        merchants.status_of(&merchants.off).await["status"],
        "NOT_RECONCILED"
    );
    assert_eq!(
        merchants.service.status_of(merchants.off_payment).await,
        "PAID"
    );
    assert_eq!(
        merchants.reason_of(merchants.off_payment).await.as_deref(),
        Some("MERCHANT_NOT_RECONCILED")
    );
    assert_eq!(
        merchants.service.status_of(merchants.other_payment).await,
        "SETTLED"
    );
}

#[tokio::test]
async fn a_merchant_off_for_one_run_only_is_paid_out_by_the_run_after_the_next_check() {
    let merchants = Merchants::paid().await;
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [0, 1, 0]);

    merchants.service.settle().await;

    assert_eq!(
        merchants.service.status_of(merchants.off_payment).await,
        "PAID"
    );
    merchants
        .service
        .jaypay
        .with(|ledger| ledger.merchant_ledger_shifts.clear());

    merchants.service.settle().await;
    assert_eq!(
        merchants.service.status_of(merchants.off_payment).await,
        "PAID"
    );
    merchants
        .service
        .payments
        .reconcile_merchants()
        .await
        .unwrap();
    merchants.service.settle().await;

    assert_eq!(
        merchants.service.status_of(merchants.off_payment).await,
        "SETTLED"
    );
    assert_eq!(merchants.mismatches().await["mismatches"], json!([]));
    let stored: Vec<(String, bool)> = sqlx::query_as(
        "SELECT equation, resolved_at IS NOT NULL FROM merchant_reconciliation_mismatch",
    )
    .fetch_all(merchants.service.database.pool())
    .await
    .unwrap();
    assert_eq!(stored, [("PAYABLES".to_owned(), true)]);
}

#[tokio::test]
async fn payments_in_flight_raise_no_mismatch() {
    let merchants = Merchants::paid().await;
    let requested: i64 = sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at) \
         VALUES ('in-flight', 7, $1, 3000, 300, 90, 2910, 'REQUESTED', now()) RETURNING payment_id",
    )
    .bind(merchants.off.parse::<i64>().unwrap())
    .fetch_one(merchants.service.database.pool())
    .await
    .unwrap();
    assert!(requested > merchants.other_payment);
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [2910 - 9700, 9700, 0]);
    merchants
        .service
        .jaypay
        .with(|ledger| ledger.fee_revenue_shift = 90);

    let listed = merchants.reconciled().await;

    assert_eq!(listed["mismatches"], json!([]), "{listed}");
    assert_eq!(
        merchants.status_of(&merchants.off).await["status"],
        "RECONCILED"
    );
}

#[tokio::test]
async fn a_payment_the_sweep_gave_up_on_is_not_in_flight_and_its_amount_is_shown_on_its_own() {
    let merchants = Merchants::paid().await;
    sqlx::query(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, sweep_attempts) \
         VALUES ('given-up', 7, $1, 3000, 300, 90, 2910, 'REQUESTED', now(), 3)",
    )
    .bind(merchants.off.parse::<i64>().unwrap())
    .execute(merchants.service.database.pool())
    .await
    .unwrap();
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [2910 - 9700, 9700, 0]);
    merchants
        .service
        .jaypay
        .with(|ledger| ledger.fee_revenue_shift = 90);

    let listed = merchants.reconciled().await;

    let payables = listed["mismatches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|mismatch| mismatch["equation"] == "PAYABLES")
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(payables["merchantId"], merchants.off.as_str(), "{listed}");
    assert_eq!(payables["inFlight"], 0, "{listed}");
    assert_eq!(payables["givenUp"], 2910, "{listed}");
    assert_eq!(
        merchants.status_of(&merchants.off).await["status"],
        "NOT_RECONCILED"
    );
}

#[tokio::test]
async fn reads_the_ledger_only_up_to_the_last_payment_it_read() {
    let merchants = Merchants::paid().await;

    merchants
        .service
        .payments
        .reconcile_merchants()
        .await
        .unwrap()
        .unwrap();

    let reads = merchants
        .service
        .jaypay
        .with(|ledger| ledger.merchant_ledger_reads.clone());
    assert_eq!(reads, [merchants.other_payment.to_string()]);
}

#[tokio::test]
async fn a_merchant_reads_only_its_own_reconciliation() {
    let merchants = Merchants::paid().await;

    let before = merchants.status_of(&merchants.off).await;
    assert_eq!(
        before,
        json!({
            "merchantId": merchants.off,
            "status": "NOT_CHECKED",
            "checkedAt": null,
            "since": null,
        })
    );
    merchants.reconciled().await;
    let (status, body) = merchants
        .service
        .send(
            merchants
                .service
                .client()
                .get(format!(
                    "{}/merchants/{}/reconciliation",
                    merchants.service.service, merchants.off
                ))
                .header("x-jaypay-customer-site", "web")
                .header("x-jaypay-member-id", &merchants.other),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "NOT_YOUR_MEMBERSHIP", "{body}");
}

async fn reconcile_again(
    merchants: &Merchants,
    merchant: &str,
    staff: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = merchants
        .service
        .client()
        .post(format!(
            "{}/settlement/merchant-reconciliation/{merchant}/reconcile-again",
            merchants.service.service
        ))
        .json(&json!({
            "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
            "reason": "Money-service corrected the entry by a new one",
            "reference": "TICKET-283",
        }));
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    merchants.service.send(request).await
}

#[tokio::test]
async fn an_operator_reconciles_a_merchant_again_and_the_action_is_recorded() {
    let merchants = Merchants::paid().await;
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [-1, 0, 0]);
    merchants.reconciled().await;
    merchants
        .service
        .jaypay
        .with(|ledger| ledger.merchant_ledger_shifts.clear());

    let (status, body) = reconcile_again(&merchants, &merchants.off, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "STAFF_NOT_NAMED", "{body}");

    let (status, body) = reconcile_again(&merchants, &merchants.off, Some(STAFF)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "RECONCILED", "{body}");
    assert_eq!(body["mismatches"], json!([]), "{body}");
    let actions: Vec<ReviewAction> = sqlx::query_as(
        "SELECT payment_id, merchant_id, action, status_before, reason_code, staff, outcome \
             FROM review_action",
    )
    .fetch_all(merchants.service.database.pool())
    .await
    .unwrap();
    assert_eq!(
        actions,
        [(
            None,
            merchants.off.parse::<i64>().unwrap(),
            "RECONCILE_AGAIN".to_owned(),
            "NOT_RECONCILED".to_owned(),
            "CONFIRMED_WITH_THE_OTHER_SIDE".to_owned(),
            STAFF.to_owned(),
            Some("RECONCILED".to_owned())
        )]
    );
}

#[tokio::test]
async fn reconciling_again_answers_503_while_the_ledger_does_not_answer() {
    let merchants = Merchants::paid().await;
    merchants
        .service
        .jaypay
        .with(|ledger| ledger.merchant_ledgers_unanswered = true);

    let (status, body) = reconcile_again(&merchants, &merchants.off, Some(STAFF)).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "LEDGER_NOT_READ", "{body}");
    let actions: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT action, staff, outcome FROM review_action")
            .fetch_all(merchants.service.database.pool())
            .await
            .unwrap();
    assert_eq!(
        actions,
        [(
            "RECONCILE_AGAIN".to_owned(),
            STAFF.to_owned(),
            Some("LEDGER_NOT_READ".to_owned())
        )]
    );
    merchants.service.settle().await;
    assert_eq!(
        merchants.service.status_of(merchants.off_payment).await,
        "PAID"
    );
}

#[tokio::test]
async fn a_run_after_the_clock_of_the_database_went_back_still_writes_what_it_finds() {
    let merchants = Merchants::paid().await;
    merchants.reconciled().await;
    sqlx::query(
        "UPDATE merchant_reconciliation_run \
         SET snapshot_at = now() + interval '1 hour', checked_at = now() + interval '1 hour'",
    )
    .execute(merchants.service.database.pool())
    .await
    .unwrap();
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [-1, 0, 0]);

    let listed = merchants.reconciled().await;

    assert_eq!(listed["mismatches"][0]["equation"], "PAYABLES", "{listed}");
}

#[tokio::test]
async fn a_run_that_read_an_older_snapshot_and_commits_later_leaves_the_newer_run_as_it_is() {
    let merchants = Merchants::paid().await;
    let store = PgStore::new(
        merchants.service.database.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
        support::batches::tokyo(),
    );
    let older = store.payment_books(3).await.unwrap();
    merchants
        .service
        .jaypay
        .shifts_the_ledger_of(&merchants.off, [-1, 0, 0]);
    let newer = merchants.reconciled().await;
    assert_eq!(newer["mismatches"][0]["equation"], "PAYABLES", "{newer}");

    assert!(!store.note_reconciliation(&older, &[]).await.unwrap());

    let listed = merchants.mismatches().await;
    assert_eq!(listed["mismatches"], newer["mismatches"], "{listed}");
    assert_eq!(listed["checkedAt"], newer["checkedAt"], "{listed}");
    merchants.service.settle().await;
    assert_eq!(
        merchants.service.status_of(merchants.off_payment).await,
        "PAID"
    );
}
