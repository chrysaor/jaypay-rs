use payment_service::adapter::ledger_pass::{LedgerPass, Pass, Phase};
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use tokio::time::timeout;

use super::passes::{ENDS_WITHIN, Stack, count, moved};

pub const PART: i64 = 1_000;
pub const PART_OF_THE_FEE: i64 = 25;

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct RefundFinding {
    pub finding_id: i64,
    pub payment_id: i64,
    pub refund_id: Option<i64>,
    pub kind: String,
    pub passes_seen: i64,
    pub first_pass_id: i64,
    pub cleared: bool,
}

pub fn refund_counts(pass: &Value) -> [i64; 5] {
    [
        "refunds_read",
        "refunds_matched",
        "refunds_open",
        "refunds_differing",
        "refunds_not_compared",
    ]
    .map(|column| count(pass, column))
}

pub fn refund_range(pass: &Value) -> [i64; 4] {
    [
        "refund_compare_from",
        "refund_compared_to",
        "refund_compare_until",
        "refund_ceiling_id",
    ]
    .map(|column| count(pass, column))
}

pub fn kinds(found: &[(i64, &str)]) -> Vec<(Option<i64>, String)> {
    found
        .iter()
        .map(|(id, kind)| (Some(*id), (*kind).to_owned()))
        .collect()
}

impl Stack {
    pub async fn refunds(&self, payment_id: i64, status: &str, many: i32) -> Vec<i64> {
        let mut ids: Vec<i64> = sqlx::query_scalar(
            "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
                 merchant_share, reason, requester_kind, requester, refund_status, requested_at, \
                 ledger_attempts, line_mode, asked_after_payout) \
             SELECT payment_id, franchise_id, request_membership_id, gen_random_uuid()::text, $3, $4, \
                 $3 - $4, 'DUPLICATE', 'MERCHANT', 'key', $2, now(), 1, 'LEDGER', false \
             FROM payment CROSS JOIN generate_series(1, $5) WHERE payment_id = $1 RETURNING refund_id",
        )
        .bind(payment_id)
        .bind(status)
        .bind(PART)
        .bind(PART_OF_THE_FEE)
        .bind(many)
        .fetch_all(self.pool())
        .await
        .unwrap();
        ids.sort_unstable();
        ids
    }

    pub async fn refund(&self, payment_id: i64, status: &str) -> i64 {
        self.refunds(payment_id, status, 1).await[0]
    }

    pub async fn refund_is_recorded(&self, refund_id: i64) {
        let sent: Value = sqlx::query_scalar(
            "SELECT jsonb_build_object('paymentId', payment_id::text, 'refundId', refund_id::text, \
                 'debitRequestId', 'payment-' || payment_id || '-decrease', 'payerId', payer_id::text, \
                 'merchantId', merchant_id::text, 'amount', amount, 'fee', fee_back, 'afterPayout', false) \
             FROM refund WHERE refund_id = $1",
        )
        .bind(refund_id)
        .fetch_one(self.pool())
        .await
        .unwrap();
        let answer = self.beside.asks("/ledger/refund-decisions", sent).await;
        assert_eq!(answer["afterPayout"], json!(false), "{answer}");
    }

    pub async fn refund_becomes(&self, refund_id: i64, status: &str) {
        self.refund_is_changed(
            refund_id,
            &format!(
                "refund_status = '{status}', ledger_entry_key = CASE WHEN '{status}' = 'SUCCEEDED' \
                 THEN 'refund:' || payment_id || ':' || refund_id END"
            ),
        )
        .await;
    }

    pub async fn refund_is_changed(&self, refund_id: i64, set: &str) {
        let changed = sqlx::query(AssertSqlSafe(format!(
            "UPDATE refund SET {set} WHERE refund_id = $1"
        )))
        .bind(refund_id)
        .execute(self.pool())
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1, "{set}");
    }

    pub async fn refunded(&self, payment_id: i64, status: &str) -> i64 {
        let id = self.refund(payment_id, status).await;
        self.refund_is_recorded(id).await;
        self.refund_becomes(id, status).await;
        id
    }

    pub async fn refund_key(&self, refund_id: i64) -> String {
        sqlx::query_scalar(
            "SELECT 'refund:' || payment_id || ':' || refund_id FROM refund WHERE refund_id = $1",
        )
        .bind(refund_id)
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    pub async fn refund_findings(&self) -> Vec<RefundFinding> {
        sqlx::query_as(
            "SELECT finding_id, payment_id, refund_id, kind, passes_seen, first_pass_id, \
                 cleared_at IS NOT NULL AS cleared \
             FROM payment_ledger_finding WHERE entry_key IS NULL ORDER BY finding_id",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    pub async fn open_of_refunds(&self) -> Vec<(Option<i64>, String)> {
        sqlx::query_as(
            "SELECT refund_id, kind FROM payment_ledger_finding \
             WHERE cleared_at IS NULL AND (refund_id IS NOT NULL OR kind = 'REFUNDS_OVER_THE_PAYMENT') \
             ORDER BY refund_id, kind",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    pub async fn refund_evidence(&self, refund_id: i64, kind: &str) -> (String, String) {
        sqlx::query_as(
            "SELECT payment_service, ledger FROM payment_ledger_finding \
             WHERE refund_id = $1 AND kind = $2 AND cleared_at IS NULL",
        )
        .bind(refund_id)
        .bind(kind)
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    pub async fn begun(&self, worker: &LedgerPass, phase: Phase) -> Pass {
        let mut pass = self.leased(worker).await;
        while pass.phase != phase {
            pass = moved(worker.step(&pass).await.unwrap());
        }
        pass
    }

    pub async fn step_of_the_refunds_while(
        &self,
        worker: &LedgerPass,
        pass: &Pass,
        happens: impl AsyncFnOnce(),
    ) -> Pass {
        let answered = &self.beside.faults.refunds.answered;
        answered.hold_the_next();
        let stepping = tokio::spawn({
            let (worker, pass) = (worker.clone(), pass.clone());
            async move { worker.step(&pass).await }
        });
        timeout(ENDS_WITHIN, answered.reached())
            .await
            .expect("the step did not ask the ledger about refunds");
        happens().await;
        answered.let_through();
        moved(stepping.await.unwrap().unwrap())
    }
}
