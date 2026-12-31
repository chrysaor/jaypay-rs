use std::{ops::Deref, time::Duration};

use jaypay_common::{jobs, metrics::Metrics};
use money_service::domain::Entry;
use payment_service::{
    adapter::ledger_pass::{LedgerPass, Pass, PassTiming, Phase, Stepped},
    domain::debit_request_id,
    ledger_pass,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use tokio::time::{sleep, timeout};

use super::beside::{Beside, PRICE, Terms};

pub const FEE: i64 = 250;
pub const ENDS_WITHIN: Duration = Duration::from_secs(60);
pub const AT_ONCE: PassTiming = PassTiming {
    start_every: Duration::ZERO,
    start_after: Duration::ZERO,
    leased_for: Duration::from_secs(300),
    ceiling_waits_for: Duration::ZERO,
    ledger_silent_at_most: Duration::from_secs(1800),
    reads_again_for: Duration::ZERO,
    reads_again_until_it_is: Duration::ZERO,
};
pub const READS_AGAIN: PassTiming = PassTiming {
    reads_again_for: Duration::from_secs(1200),
    reads_again_until_it_is: Duration::from_secs(3300),
    ..AT_ONCE
};

#[derive(Clone)]
pub struct Worker {
    pool: PgPool,
    pass: LedgerPass,
}

impl Worker {
    pub async fn leased(&self) -> Result<Option<Pass>, sqlx::Error> {
        jobs::admit(&self.pool, &self.pass).await?;
        self.pass.leased().await
    }

    pub async fn turn(&self) -> Result<Option<Stepped>, sqlx::Error> {
        jobs::admit(&self.pool, &self.pass).await?;
        self.pass.turn().await
    }
}

impl Deref for Worker {
    type Target = LedgerPass;

    fn deref(&self) -> &LedgerPass {
        &self.pass
    }
}

pub struct Stack {
    pub beside: Beside,
    pub terms: Terms,
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Finding {
    pub payment_id: i64,
    pub kind: String,
    pub passes_seen: i64,
    pub first_pass_id: i64,
    pub last_pass_id: i64,
    pub cleared_pass_id: Option<i64>,
}

pub fn count(pass: &Value, column: &str) -> i64 {
    pass[column]
        .as_i64()
        .unwrap_or_else(|| panic!("{column} of {pass}"))
}

pub fn counts(pass: &Value) -> [i64; 5] {
    [
        "payments_read",
        "matched",
        "still_open",
        "differing",
        "not_compared",
    ]
    .map(|column| count(pass, column))
}

pub fn range(pass: &Value) -> [i64; 4] {
    ["compare_from", "compared_to", "compare_until", "ceiling_id"].map(|column| count(pass, column))
}

pub fn moved(stepped: Stepped) -> Pass {
    match stepped {
        Stepped::Moved(pass) => *pass,
        other => panic!("{other:?}"),
    }
}

pub fn named(kinds: &[(i64, &str)]) -> Vec<(i64, String)> {
    kinds
        .iter()
        .map(|(id, kind)| (*id, (*kind).to_owned()))
        .collect()
}

impl Stack {
    pub async fn settled_by_the_new_sender(&self) -> i64 {
        let id = self.beside.paid_to(&self.beside.a_merchant().await).await;
        self.beside.service.settle().await;
        assert_eq!(self.beside.service.status_of(id).await, "SETTLED");
        id
    }

    pub async fn settled_by_the_old_sender(&self) -> i64 {
        let id = self.settled_by_the_new_sender().await;
        let mut together = self.pool().begin().await.unwrap();
        for sql in [
            "DELETE FROM payout_batch_payment WHERE payment_id = $1",
            "INSERT INTO old_payout (payout_id, public_id, request_id, payment_id, attempt, \
                 merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at, \
                 answered_at, closed_without_the_bank) \
             SELECT payment_id, uuidv7(), 'settlement-' || payment_id, payment_id, 1, franchise_id, \
                 payout_owed - payout_offset, 'KB', 'account', 'PAID', now(), now(), false \
             FROM payment WHERE payment_id = $1",
        ] {
            let changed = sqlx::query(sql)
                .bind(id)
                .execute(&mut *together)
                .await
                .unwrap();
            assert_eq!(changed.rows_affected(), 1, "{sql}");
        }
        together.commit().await.unwrap();
        id
    }

    pub async fn the_ledger_booked_the_return(&self, id: i64, minutes_ago: i32) {
        let returned = format!("returned:payout:{id}");
        let mut together = self.beside.money.pool().begin().await.unwrap();
        sqlx::query(
            "INSERT INTO ledger_entry (entry_key, recorded_at) \
         VALUES ($1, now() - make_interval(mins => $2))",
        )
        .bind(&returned)
        .bind(minutes_ago)
        .execute(&mut *together)
        .await
        .unwrap();
        let copied = sqlx::query(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         SELECT $1, account_type, account_owner, -amount FROM ledger_line WHERE entry_key = $2 \
         ORDER BY line_id",
        )
        .bind(&returned)
        .bind(format!("confirmed:payout:{id}"))
        .execute(&mut *together)
        .await
        .unwrap();
        assert_eq!(copied.rows_affected(), 2);
        together.commit().await.unwrap();
        self.every_entry_is_behind_the_bound().await;
    }

    pub async fn start() -> Self {
        let beside = Beside::start().await;
        let terms = Terms {
            payer: beside.payer_with(20 * PRICE).await,
            merchant: beside.a_merchant().await,
            price: PRICE,
            fee: FEE,
        };
        Self { beside, terms }
    }

    pub fn pool(&self) -> &PgPool {
        self.beside.service.database.pool()
    }

    pub fn timed(&self, instance: &str, timing: PassTiming) -> Worker {
        let pass = ledger_pass(
            self.pool().clone(),
            self.beside.ledger.clone(),
            &Metrics::default(),
            instance.to_owned(),
            timing,
        )
        .unwrap();
        Worker {
            pool: self.pool().clone(),
            pass,
        }
    }

    pub async fn hourly(&self) -> PassTiming {
        let into_the_hour: f64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM clock_timestamp() - date_trunc('hour', clock_timestamp()))::float8",
        )
        .fetch_one(self.pool())
        .await
        .unwrap();
        let half_an_hour_ago = (into_the_hour as u64 + 30 * 60) % (60 * 60);
        PassTiming {
            start_every: Duration::from_secs(60 * 60),
            start_after: Duration::from_secs(half_an_hour_ago),
            ..AT_ONCE
        }
    }

    pub fn worker(&self, instance: &str) -> Worker {
        self.timed(instance, AT_ONCE)
    }

    pub fn reader(&self, instance: &str) -> Worker {
        self.timed(instance, READS_AGAIN)
    }

    pub async fn laps(&self) -> Vec<Value> {
        sqlx::query_scalar("SELECT to_jsonb(lap) FROM payment_ledger_lap lap ORDER BY lap_id")
            .fetch_all(self.pool())
            .await
            .unwrap()
    }

    pub async fn lap(&self) -> Value {
        self.laps().await.pop().expect("no lap began")
    }

    pub async fn reads_of_the_lap(&self, worker: &Worker, mut pass: Pass, reads: i64) -> Pass {
        let read = async || {
            let laps = self.laps().await;
            laps.last().map_or(0, |lap| {
                count(lap, "payments_read") + count(lap, "refunds_read")
            })
        };
        let before = read().await;
        while read().await < before + reads {
            pass = moved(worker.step(&pass).await.unwrap());
        }
        pass
    }

    pub async fn time_for_the_old_is_spent(&self) {
        let spent = sqlx::query(
            "UPDATE payment_ledger_pass SET lap_read_since = lap_read_since - interval '20 minutes' \
             WHERE ended_at IS NULL AND lap_id IS NOT NULL",
        )
        .execute(self.pool())
        .await
        .unwrap();
        assert_eq!(spent.rows_affected(), 1);
    }

    pub async fn these(&self, status: &str, many: i32) -> Vec<i64> {
        self.these_of(&self.terms, status, many).await
    }

    pub async fn these_of(&self, terms: &Terms, status: &str, many: i32) -> Vec<i64> {
        let mut ids: Vec<i64> = sqlx::query_scalar(
            "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
             fee_rate_basis_points, fee, payout, payment_status, requested_at) \
             SELECT gen_random_uuid()::text, $1::bigint, $2::bigint, $3, 250, $4, $3 - $4, $5, now() \
             FROM generate_series(1, $6) RETURNING payment_id",
        )
        .bind(&terms.payer)
        .bind(&terms.merchant)
        .bind(terms.price)
        .bind(terms.fee)
        .bind(status)
        .bind(many)
        .fetch_all(self.pool())
        .await
        .unwrap();
        ids.sort_unstable();
        ids
    }

    pub async fn one(&self, status: &str) -> i64 {
        self.these(status, 1).await[0]
    }

    pub async fn debited(&self, status: &str) -> i64 {
        let id = self.one(status).await;
        self.beside.is_debited_as(id, &self.terms).await;
        id
    }

    pub async fn is_paid_out(&self, id: i64, terms: &Terms) {
        let payment = id.to_string();
        self.beside
            .ledger(
                "/ledger/payouts",
                json!({
                    "paymentId": payment, "debitRequestId": debit_request_id(id),
                    "merchantId": terms.merchant, "amount": terms.price - terms.fee,
                    "fee": terms.fee, "offset": 0,
                }),
            )
            .await;
        self.beside
            .ledger("/ledger/payouts/confirm", json!({ "paymentId": payment }))
            .await;
    }

    pub async fn costs_another_fee(&self, id: i64) {
        let changed = sqlx::query(
            "UPDATE payment SET fee = fee + 1, payout = payout - 1 WHERE payment_id = $1",
        )
        .bind(id)
        .execute(self.pool())
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
    }

    pub async fn in_the_ledger(&self, sql: &'static str, of: &str) {
        let changed = sqlx::query(sql)
            .bind(of)
            .execute(self.beside.money.pool())
            .await
            .unwrap();
        assert!(changed.rows_affected() > 0, "{sql}");
    }

    pub async fn posts(&self, key: &str, terms: &Terms) {
        let mut together = self.beside.money.pool().begin().await.unwrap();
        self.posts_in(&mut together, key, terms).await;
        together.commit().await.unwrap();
    }

    pub async fn posts_in(&self, to: &mut PgConnection, key: &str, terms: &Terms) {
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(key)
            .execute(&mut *to)
            .await
            .unwrap();
        for (account, owner, amount) in [
            ("WALLET", terms.payer.as_str(), terms.price),
            (
                "MERCHANT_PAYABLES",
                terms.merchant.as_str(),
                terms.fee - terms.price,
            ),
            ("FEE_REVENUE", "", -terms.fee),
        ] {
            sqlx::query(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(key)
            .bind(account)
            .bind(owner)
            .bind(amount)
            .execute(&mut *to)
            .await
            .unwrap();
        }
    }

    pub async fn journals(&self, entry: &Entry) {
        let mut together = self.beside.money.pool().begin().await.unwrap();
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(entry.key())
            .execute(&mut *together)
            .await
            .unwrap();
        for line in entry.lines() {
            sqlx::query(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(entry.key())
            .bind(line.account.kind.name())
            .bind(&line.account.owner)
            .bind(line.amount)
            .execute(&mut *together)
            .await
            .unwrap();
        }
        together.commit().await.unwrap();
    }

    pub async fn waiting_for_their_payout(&self) -> Vec<i64> {
        sqlx::query_scalar("SELECT payment_id FROM payment_ledger_late_payout ORDER BY payment_id")
            .fetch_all(self.pool())
            .await
            .unwrap()
    }

    pub async fn is_taken_out_of_the_journal(&self, key: &str) {
        self.in_the_ledger("DELETE FROM ledger_line WHERE entry_key = $1", key)
            .await;
        self.in_the_ledger("DELETE FROM ledger_entry WHERE entry_key = $1", key)
            .await;
    }

    pub async fn loses_every_record_of(&self, payment_id: i64) {
        let debit = debit_request_id(payment_id);
        for sql in [
            "DELETE FROM ledger_fact WHERE entry_key = $1",
            "DELETE FROM ledger_command WHERE business_id = $1",
            "DELETE FROM outlast_event WHERE payload::text LIKE '%' || $1 || '%'",
            "DELETE FROM wallet_change WHERE request_id = $1",
        ] {
            sqlx::query(sql)
                .bind(&debit)
                .execute(self.beside.money.pool())
                .await
                .unwrap();
        }
        self.is_taken_out_of_the_journal(&debit).await;
    }

    pub async fn was_posted_first(&self, payment_id: i64) {
        self.in_the_ledger(
            "UPDATE ledger_entry SET posting_xid = '3'::xid8 WHERE entry_key = $1",
            &debit_request_id(payment_id),
        )
        .await;
    }

    pub async fn every_entry_is_behind_the_bound(&self) {
        timeout(ENDS_WITHIN, async {
            while !sqlx::query_scalar::<_, bool>(
                "SELECT coalesce((SELECT posting_xid FROM ledger_entry WHERE posting_xid IS NOT NULL \
                 ORDER BY posting_xid DESC LIMIT 1) < pg_snapshot_xmin(pg_current_snapshot()), true)",
            )
            .fetch_one(self.beside.money.pool())
            .await
            .unwrap()
            {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a transaction holds the bound of the ledger");
    }

    pub async fn entries_in_the_journal(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM ledger_entry")
            .fetch_one(self.beside.money.pool())
            .await
            .unwrap()
    }

    pub async fn a_transaction_that_stays_open(&self) -> Transaction<'static, Postgres> {
        let mut open = self.beside.money.pool().begin().await.unwrap();
        for limit in ["idle_in_transaction_session_timeout", "transaction_timeout"] {
            sqlx::query("SELECT set_config($1, '0', true)")
                .bind(limit)
                .execute(&mut *open)
                .await
                .unwrap();
        }
        open
    }

    pub async fn fills_the_journal(&self, entries: i64) {
        let mut together = self.beside.money.pool().begin().await.unwrap();
        self.fills(&mut together, entries).await;
        together.commit().await.unwrap();
    }

    pub async fn fills(&self, to: &mut PgConnection, entries: i64) {
        sqlx::query(
            "WITH entry AS (INSERT INTO ledger_entry (entry_key, recorded_at) \
                 SELECT gen_random_uuid()::text, now() FROM generate_series(1, $1) RETURNING entry_key) \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT entry_key, account, '', amount FROM entry \
             CROSS JOIN (VALUES ('BANK', 1), ('FEE_REVENUE', -1)) AS line (account, amount)",
        )
        .bind(entries)
        .execute(to)
        .await
        .unwrap();
    }

    pub async fn everything_kept(&self) -> Value {
        sqlx::query_scalar(
            "SELECT jsonb_build_array( \
                 (SELECT jsonb_agg(pass ORDER BY pass_id) FROM payment_ledger_pass pass), \
                 (SELECT jsonb_agg(kept ORDER BY finding_id) FROM payment_ledger_finding kept), \
                 (SELECT jsonb_agg(late ORDER BY payment_id) FROM payment_ledger_late_debit late), \
                 (SELECT jsonb_agg(late ORDER BY refund_id, payment_id) FROM payment_ledger_late_refund late), \
                 (SELECT jsonb_agg(late ORDER BY payment_id) FROM payment_ledger_late_payout late), \
                 (SELECT jsonb_agg(lap ORDER BY lap_id) FROM payment_ledger_lap lap))",
        )
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    pub async fn entries_found(&self) -> Vec<(String, i64, String)> {
        sqlx::query_as(
            "SELECT entry_key, passes_seen, ledger FROM payment_ledger_finding \
             WHERE cleared_at IS NULL AND payment_id IS NULL ORDER BY entry_key COLLATE \"C\"",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    pub async fn become_(&self, ids: &[i64], status: &str) {
        let changed =
            sqlx::query("UPDATE payment SET payment_status = $2 WHERE payment_id = ANY($1)")
                .bind(ids)
                .bind(status)
                .execute(self.pool())
                .await
                .unwrap();
        assert_eq!(changed.rows_affected(), ids.len() as u64);
    }

    pub async fn pass(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(pass) FROM payment_ledger_pass pass ORDER BY pass_id DESC LIMIT 1",
        )
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    pub async fn passes(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM payment_ledger_pass")
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    pub async fn findings(&self) -> Vec<Finding> {
        sqlx::query_as(
            "SELECT payment_id, kind, passes_seen, first_pass_id, last_pass_id, cleared_pass_id \
             FROM payment_ledger_finding WHERE payment_id IS NOT NULL ORDER BY finding_id",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    pub async fn open(&self) -> Vec<(i64, String)> {
        assert!(self.entries_found().await.is_empty());
        self.open_payments().await
    }

    pub async fn open_payments(&self) -> Vec<(i64, String)> {
        sqlx::query_as(
            "SELECT payment_id, kind FROM payment_ledger_finding \
             WHERE cleared_at IS NULL AND payment_id IS NOT NULL ORDER BY payment_id, kind",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    pub async fn evidence(&self, id: i64) -> (String, String) {
        sqlx::query_as(
            "SELECT payment_service, ledger FROM payment_ledger_finding \
             WHERE payment_id = $1 AND cleared_at IS NULL",
        )
        .bind(id)
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    async fn the_bound_moves_on(&self) {
        let last: Option<Option<String>> = sqlx::query_scalar(
            "SELECT walk_until FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1",
        )
        .fetch_optional(self.pool())
        .await
        .unwrap();
        let Some(bound) = last.flatten() else {
            return;
        };
        timeout(ENDS_WITHIN, async {
            while !sqlx::query_scalar::<_, bool>(
                "SELECT pg_snapshot_xmin(pg_current_snapshot()) > $1::text::xid8",
            )
            .bind(&bound)
            .fetch_one(self.beside.money.pool())
            .await
            .unwrap()
            {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a transaction holds the bound of the ledger");
    }

    pub async fn leased(&self, worker: &Worker) -> Pass {
        self.the_bound_moves_on().await;
        worker.leased().await.unwrap().unwrap()
    }

    pub async fn ended(&self, worker: &Worker) -> Value {
        self.the_bound_moves_on().await;
        self.ended_as_it_is(worker).await
    }

    pub async fn ended_as_it_is(&self, worker: &Worker) -> Value {
        let turned = timeout(ENDS_WITHIN, worker.turn())
            .await
            .expect("the pass did not end")
            .unwrap();
        assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
        let pass = self.pass().await;
        assert_eq!(pass["phase"], "ENDED");
        assert_eq!(pass["lease_id"], Value::Null);
        pass
    }

    pub async fn reads_the_ceiling(&self, worker: &Worker) {
        let pass = self.ended(worker).await;
        let newest: Option<i64> = sqlx::query_scalar("SELECT max(payment_id) FROM payment")
            .fetch_one(self.pool())
            .await
            .unwrap();
        assert_eq!(count(&pass, "ceiling_id"), newest.unwrap_or_default());
    }

    pub async fn compared(&self, worker: &Worker) -> Value {
        self.reads_the_ceiling(worker).await;
        self.ended(worker).await
    }

    pub async fn begun_comparing(&self, worker: &Worker) -> Pass {
        let mut pass = self.leased(worker).await;
        while pass.phase != Phase::Comparing {
            pass = moved(worker.step(&pass).await.unwrap());
        }
        pass
    }

    pub async fn finished(&self, worker: &Worker, mut pass: Pass) -> Value {
        timeout(ENDS_WITHIN, async {
            loop {
                match worker.step(&pass).await.unwrap() {
                    Stepped::Moved(next) => pass = *next,
                    Stepped::Ended(_) => return self.pass().await,
                    other => panic!("{other:?}"),
                }
            }
        })
        .await
        .expect("the pass did not end")
    }

    pub async fn step_while_they_become(
        &self,
        worker: &Worker,
        pass: &Pass,
        ids: &[i64],
        status: &str,
    ) -> Pass {
        let answered = &self.beside.faults.answered;
        answered.hold_the_next();
        let stepping = tokio::spawn({
            let (worker, pass) = (worker.clone(), pass.clone());
            async move { worker.step(&pass).await }
        });
        timeout(ENDS_WITHIN, answered.reached())
            .await
            .expect("the step did not ask the ledger");
        self.become_(ids, status).await;
        answered.let_through();
        moved(stepping.await.unwrap().unwrap())
    }

    pub async fn lease_runs_out(&self) {
        let expired = sqlx::query(
            "UPDATE payment_ledger_pass SET leased_until = now() - interval '1 second' \
             WHERE lease_id IS NOT NULL",
        )
        .execute(self.pool())
        .await
        .unwrap();
        assert_eq!(expired.rows_affected(), 1);
    }

    pub async fn the_last_pass_was(&self, seconds: i32) {
        sqlx::query(
            "UPDATE payment_ledger_pass SET started_at = started_at - make_interval(secs => $1), \
             ceiling_read_at = ceiling_read_at - make_interval(secs => $1), \
             walk_bound_since = walk_bound_since - make_interval(secs => $1), \
             moved_at = moved_at - make_interval(secs => $1), \
             ended_at = ended_at - make_interval(secs => $1)",
        )
        .bind(f64::from(seconds))
        .execute(self.pool())
        .await
        .unwrap();
    }

    pub fn sizes_asked(&self) -> Vec<usize> {
        self.beside.faults.asked().iter().map(Vec::len).collect()
    }
}

pub fn gauge(metrics: &Metrics, name: &str) -> i64 {
    let text = metrics.encode();
    let line = text
        .lines()
        .find(|line| line.starts_with(&format!("{name} ")))
        .unwrap_or_else(|| panic!("{name} in {text}"));
    line.rsplit(' ').next().unwrap().parse().unwrap()
}
