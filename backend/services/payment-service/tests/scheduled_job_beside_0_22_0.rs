mod support;

use jaypay_common::{
    jobs::{self, Admitted, Asked, Change, StartedBy},
    staff::StaffReason,
};
use payment_service::adapter::ledger_pass::Stepped;
use serde_json::{Value, json};
use sqlx::{Row, postgres::PgRow};
use support::passes::{Stack, Worker};
use uuid::Uuid;

macro_rules! LEASED_BY_0_22_0 {
    () => {
        "pass_id, phase, lease_id, steps, compare_from, compare_until, compared_to, \
         refund_compare_from, refund_compare_until, refund_compared_to, looked_after, looked_after_payment, asks_failed, \
         walk_from, walk_until, walk_after, entry_asked_after, ledger_incarnation, walked, walk_stopped_by, \
         ledger_went_back"
    };
}

const LEASE_OF_0_22_0: &str = concat!(
    "UPDATE payment_ledger_pass SET lease_id = $1, leased_by = $2, leased_until = now() + make_interval(secs => $3) \
     WHERE ended_at IS NULL AND (leased_until IS NULL OR leased_until <= now()) RETURNING ",
    LEASED_BY_0_22_0!()
);
const START_OF_0_22_0: &str = concat!(
    "INSERT INTO payment_ledger_pass (lease_id, leased_by, leased_until, compare_from, compared_to, \
         compare_until, ceiling_id, refund_compare_from, refund_compared_to, refund_compare_until, \
         refund_ceiling_id, ceiling_read_at, walk_from, walk_bound_since, ledger_incarnation) \
     SELECT $1, $2, now() + make_interval(secs => $3), \
         coalesce(before.compared_to, 0), coalesce(before.compared_to, 0), \
         CASE WHEN before.waited THEN before.ceiling_id ELSE coalesce(before.compare_until, 0) END, \
         CASE WHEN before.waited IS NOT FALSE THEN greatest(newest.payment_id, before.ceiling_id, 0) \
             ELSE before.ceiling_id END, \
         coalesce(before.refund_compared_to, 0), coalesce(before.refund_compared_to, 0), \
         CASE WHEN before.waited THEN before.refund_ceiling_id ELSE coalesce(before.refund_compare_until, 0) END, \
         CASE WHEN before.waited IS NOT FALSE THEN greatest(newest.refund_id, before.refund_ceiling_id, 0) \
             ELSE before.refund_ceiling_id END, \
         CASE WHEN before.waited IS NOT FALSE THEN now() ELSE before.ceiling_read_at END, \
         before.place, CASE WHEN before.place IS NOT NULL THEN before.walk_bound_since END, \
         CASE WHEN before.place IS NOT NULL THEN before.ledger_incarnation END \
     FROM (SELECT (SELECT max(payment_id) FROM payment) AS payment_id, \
             (SELECT max(refund_id) FROM refund) AS refund_id) newest \
     LEFT JOIN (SELECT compared_to, compare_until, ceiling_id, ceiling_read_at, \
             refund_compared_to, refund_compare_until, refund_ceiling_id, \
             walk_bound_since, ledger_incarnation, CASE WHEN walked THEN walk_until ELSE walk_from END AS place, \
             ceiling_read_at <= now() - make_interval(secs => $5) AS waited \
         FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1) before ON true \
     WHERE NOT EXISTS (SELECT 1 FROM payment_ledger_pass WHERE started_at > now() - make_interval(secs => $4)) \
     ON CONFLICT DO NOTHING RETURNING ",
    LEASED_BY_0_22_0!()
);
const MOVE_OF_0_22_0: &str = concat!(
    "UPDATE payment_ledger_pass SET leased_until = now() + make_interval(secs => $4), moved_at = now(), \
     steps = steps + 1, phase = $5, compared_to = $6, looked_after = $7, asks_failed = $8, \
     payments_read = payments_read + $9, matched = matched + $10, still_open = still_open + $11, \
     differing = differing + $12, not_compared = not_compared + $13, \
     compare_from = $14, walk_from = $15, walk_until = $16, walk_after = $17, ledger_incarnation = $18, \
     walked = $19, walk_stopped_by = $20, ledger_went_back = $21, \
     walk_bound_since = CASE \
         WHEN $16 IS NULL AND $15 IS NULL THEN NULL \
         WHEN $16 IS NULL THEN walk_bound_since \
         WHEN walk_until IS NULL AND $16 IS DISTINCT FROM $15 THEN now() \
         ELSE coalesce(walk_bound_since, now()) END, \
     entries_read = entries_read + $22, payment_entries = payment_entries + $23, \
     entries_not_asked = entries_not_asked + $24, \
     entries_without_a_transaction_id = entries_without_a_transaction_id OR $25, \
     entry_asked_after = $26, refund_compared_to = $27, \
     refunds_read = refunds_read + $28, refunds_matched = refunds_matched + $29, \
     refunds_open = refunds_open + $30, refunds_differing = refunds_differing + $31, \
     refunds_not_compared = refunds_not_compared + $32, \
     refund_compare_from = $33, refund_entries = refund_entries + $34, looked_after_payment = $35 \
     WHERE pass_id = $1 AND lease_id = $2 AND steps = $3 AND ended_at IS NULL RETURNING ",
    LEASED_BY_0_22_0!()
);
const END_OF_0_22_0: &str = "UPDATE payment_ledger_pass pass SET phase = 'ENDED', ended_at = now(), \
     lease_id = NULL, leased_by = NULL, leased_until = NULL, gave_up = $4, findings = seen.findings, \
     result = CASE WHEN $4 OR pass.not_compared > 0 OR pass.refunds_not_compared > 0 \
             OR pass.entries_not_asked > 0 \
             OR NOT pass.walked OR pass.ledger_went_back OR pass.walk_until = pass.walk_from THEN 'INCOMPLETE' \
         WHEN seen.findings > 0 THEN 'MISMATCH' ELSE 'PASS' END \
     FROM (SELECT count(*) AS findings FROM payment_ledger_finding \
         WHERE last_pass_id = $1 \
             AND kind NOT IN ('STILL_OPEN', 'NOT_COMPARED', 'REFUND_STILL_OPEN', 'REFUND_NOT_COMPARED')) seen \
     WHERE pass.pass_id = $1 AND pass.lease_id = $2 AND pass.steps = $3 AND pass.ended_at IS NULL \
     RETURNING pass.pass_id, pass.result, pass.findings";
const RELEASE_OF_0_22_0: &str = "UPDATE payment_ledger_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL";
const AT_ONCE: f64 = 0.0;
const AN_HOUR: f64 = 3600.0;
const LEASED_FOR: f64 = 300.0;

struct LeasedBy0_22_0 {
    pass_id: i64,
    lease_id: Uuid,
    steps: i64,
    compare_from: i64,
    compare_until: i64,
    refund_compare_from: i64,
    refund_compare_until: i64,
    walk_from: Option<String>,
}

impl LeasedBy0_22_0 {
    fn read(row: &PgRow) -> Self {
        Self {
            pass_id: row.get("pass_id"),
            lease_id: row.get("lease_id"),
            steps: row.get("steps"),
            compare_from: row.get("compare_from"),
            compare_until: row.get("compare_until"),
            refund_compare_from: row.get("refund_compare_from"),
            refund_compare_until: row.get("refund_compare_until"),
            walk_from: row.get("walk_from"),
        }
    }
}

struct Mixed {
    stack: Stack,
    of_0_23_0: Worker,
}

impl Mixed {
    async fn start() -> Self {
        let stack = Stack::start().await;
        let of_0_23_0 = stack.worker("new");
        Self { stack, of_0_23_0 }
    }

    async fn hourly(&self) -> Worker {
        self.stack.timed("hourly", self.stack.hourly().await)
    }

    async fn starts_by_0_22_0(&self, every: f64) -> Option<LeasedBy0_22_0> {
        sqlx::query(START_OF_0_22_0)
            .bind(Uuid::new_v4())
            .bind("old")
            .bind(LEASED_FOR)
            .bind(every)
            .bind(AT_ONCE)
            .fetch_optional(self.stack.pool())
            .await
            .unwrap()
            .as_ref()
            .map(LeasedBy0_22_0::read)
    }

    async fn started_by_0_22_0(&self) -> LeasedBy0_22_0 {
        self.starts_by_0_22_0(AT_ONCE).await.unwrap()
    }

    async fn leases_by_0_22_0(&self) -> Option<LeasedBy0_22_0> {
        sqlx::query(LEASE_OF_0_22_0)
            .bind(Uuid::new_v4())
            .bind("old")
            .bind(LEASED_FOR)
            .fetch_optional(self.stack.pool())
            .await
            .unwrap()
            .as_ref()
            .map(LeasedBy0_22_0::read)
    }

    async fn walks_and_compares_all_by_0_22_0(
        &self,
        pass: &LeasedBy0_22_0,
    ) -> Option<LeasedBy0_22_0> {
        let walked_from: u64 = pass
            .walk_from
            .as_deref()
            .map_or(0, |from| from.parse().unwrap());
        let incarnation: String =
            sqlx::query_scalar("SELECT incarnation::text FROM payout_control")
                .fetch_one(self.stack.beside.money.pool())
                .await
                .unwrap();
        sqlx::query(MOVE_OF_0_22_0)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .bind(pass.steps)
            .bind(LEASED_FOR)
            .bind("LOOKING_AGAIN_AT_REFUNDS")
            .bind(pass.compare_until)
            .bind(0_i64)
            .bind(0_i16)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(pass.compare_from)
            .bind(&pass.walk_from)
            .bind((walked_from + 1).to_string())
            .bind(None::<&str>)
            .bind(incarnation)
            .bind(true)
            .bind(None::<&str>)
            .bind(false)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(false)
            .bind(None::<&str>)
            .bind(pass.refund_compare_until)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(pass.refund_compare_from)
            .bind(0_i64)
            .bind(0_i64)
            .fetch_optional(self.stack.pool())
            .await
            .unwrap()
            .as_ref()
            .map(LeasedBy0_22_0::read)
    }

    async fn ends_by_0_22_0(&self, pass: &LeasedBy0_22_0) -> u64 {
        sqlx::query(END_OF_0_22_0)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .bind(pass.steps)
            .bind(false)
            .execute(self.stack.pool())
            .await
            .unwrap()
            .rows_affected()
    }

    async fn run_whole_by_0_22_0(&self, pass: &LeasedBy0_22_0) -> Value {
        let compared = self.walks_and_compares_all_by_0_22_0(pass).await.unwrap();
        assert_eq!(self.ends_by_0_22_0(&compared).await, 1);
        self.stack.pass().await
    }

    async fn released_by_0_22_0(&self, pass: &LeasedBy0_22_0) {
        let released = sqlx::query(RELEASE_OF_0_22_0)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .execute(self.stack.pool())
            .await
            .unwrap();
        assert_eq!(released.rows_affected(), 1);
    }

    async fn paused(&self) -> Change {
        let until = sqlx::query_scalar("SELECT clock_timestamp() + interval '1 hour'")
            .fetch_one(self.stack.pool())
            .await
            .unwrap();
        let request_key = Uuid::now_v7().to_string();
        let reason = StaffReason {
            code: "SYSTEM_FAULT",
            note: "the ledger is restored during the rollout".to_owned(),
            reference: None,
            staff: "operator-kim".to_owned(),
        };
        let asked = Asked {
            request_key: &request_key,
            reason: &reason,
        };
        jobs::pause(self.stack.pool(), &*self.of_0_23_0, asked, until)
            .await
            .unwrap()
            .unwrap()
    }

    async fn looked(&self, worker: &Worker) -> Admitted {
        jobs::look(self.stack.pool(), &**worker).await.unwrap()
    }

    async fn passes(&self) -> (i64, i64) {
        sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE ended_at IS NULL) FROM payment_ledger_pass",
        )
        .fetch_one(self.stack.pool())
        .await
        .unwrap()
    }

    fn asked(&self) -> usize {
        let faults = &self.stack.beside.faults;
        faults.asked().len() + faults.refunds.asked().len() + faults.walked().len()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_statements_of_0_22_0_run_a_whole_pass_on_the_schema_and_0_23_0_goes_on_from_it() {
    let mixed = Mixed::start().await;
    let paid = mixed.stack.one("FAILED").await;

    let read_the_ceiling = mixed.started_by_0_22_0().await;
    mixed.released_by_0_22_0(&read_the_ceiling).await;
    let taken = mixed.leases_by_0_22_0().await.unwrap();
    assert_eq!(taken.pass_id, read_the_ceiling.pass_id);
    let ended = mixed.run_whole_by_0_22_0(&taken).await;
    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(ended["started_by"], "TIMER", "{ended}");
    assert_eq!(
        [&ended["asked_by_change"], &ended["stop_asked_by_change"]],
        [&Value::Null, &Value::Null]
    );

    let compares = mixed.started_by_0_22_0().await;
    assert_eq!((compares.compare_from, compares.compare_until), (0, paid));
    let ended = mixed.run_whole_by_0_22_0(&compares).await;
    assert_eq!(ended["result"], "PASS", "{ended}");

    let next = mixed.stack.ended(&mixed.of_0_23_0).await;
    assert_eq!(next["compare_from"], json!(paid), "{next}");
    assert_eq!(next["gave_up"], false, "{next}");
    assert_eq!(mixed.passes().await, (3, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_0_22_0_began_and_ended_in_a_slot_is_the_pass_of_that_slot_for_0_23_0() {
    let mixed = Mixed::start().await;
    let hourly = mixed.hourly().await;

    let pass = mixed.started_by_0_22_0().await;
    let ended = mixed.run_whole_by_0_22_0(&pass).await;
    assert_eq!(ended["result"], "PASS", "{ended}");

    assert_eq!(mixed.looked(&hourly).await, Admitted::Rests);
    assert_eq!(mixed.passes().await, (1, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn instances_of_0_22_0_and_0_23_0_that_start_at_once_open_one_pass() {
    let mixed = Mixed::start().await;
    let hourly = mixed.hourly().await;

    for round in 1..=5 {
        let by_0_23_0: Vec<_> = (0..2)
            .map(|_| {
                let (pool, hourly) = (mixed.stack.pool().clone(), hourly.clone());
                tokio::spawn(async move { jobs::admit(&pool, &*hourly).await })
            })
            .collect();
        let by_0_22_0 = mixed.starts_by_0_22_0(AN_HOUR).await;
        let mut began = usize::from(by_0_22_0.is_some());
        for admitted in by_0_23_0 {
            match admitted.await.unwrap().unwrap() {
                Admitted::Began(by) => {
                    assert_eq!(by, StartedBy::Timer);
                    began += 1;
                }
                Admitted::GoesOn => {}
                other => panic!("round {round}: {other:?}"),
            }
        }

        assert_eq!(began, 1, "round {round}");
        assert_eq!(mixed.passes().await, (round, 1), "round {round}");
        sqlx::query(
            "UPDATE payment_ledger_pass SET phase = 'ENDED', ended_at = now(), findings = 0, result = 'INCOMPLETE', \
                 lease_id = NULL, leased_by = NULL, leased_until = NULL WHERE ended_at IS NULL",
        )
        .execute(mixed.stack.pool())
        .await
        .unwrap();
        mixed.stack.the_last_pass_was(3_660).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_0_22_0_starts_while_the_check_is_paused_is_asked_to_stop_and_ended_incomplete_once_its_lease_is_free()
 {
    let mixed = Mixed::start().await;
    mixed.stack.one("FAILED").await;
    let pause = mixed.paused().await;

    let old = mixed.started_by_0_22_0().await;
    mixed.asked();
    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::GoesOn);
    let held = mixed.stack.pass().await;
    assert_eq!(held["ended_at"], Value::Null, "{held}");
    assert_eq!(held["leased_by"], "old", "{held}");
    assert_eq!(held["stop_asked_by_change"], json!(pause.change_id));

    mixed.released_by_0_22_0(&old).await;
    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::GoesOn);
    let ended = mixed.stack.pass().await;
    assert_eq!(ended["pass_id"], json!(old.pass_id));
    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(ended["gave_up"], true, "{ended}");
    assert_eq!(ended["steps"], 0, "{ended}");
    assert_eq!(mixed.asked(), 0);
    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::Paused);
    assert_eq!(mixed.passes().await, (1, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_ended_by_a_stop_is_not_moved_ended_taken_or_begun_again_by_0_22_0_that_held_it_before()
 {
    let mixed = Mixed::start().await;
    mixed.stack.one("FAILED").await;
    let old = mixed.started_by_0_22_0().await;
    let pause = mixed.paused().await;
    mixed.stack.lease_runs_out().await;

    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::GoesOn);
    let stopped = mixed.stack.pass().await;
    assert_eq!(stopped["result"], "INCOMPLETE", "{stopped}");
    assert_eq!(stopped["gave_up"], true, "{stopped}");
    assert_eq!(stopped["stop_asked_by_change"], json!(pause.change_id));

    assert!(mixed.walks_and_compares_all_by_0_22_0(&old).await.is_none());
    assert_eq!(mixed.ends_by_0_22_0(&old).await, 0);
    assert!(mixed.leases_by_0_22_0().await.is_none());
    assert!(mixed.starts_by_0_22_0(AN_HOUR).await.is_none());
    assert_eq!(mixed.stack.pass().await, stopped);
    assert_eq!(mixed.passes().await, (1, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_asked_to_stop_that_0_22_0_takes_first_ends_by_the_rules_of_0_22_0_and_keeps_the_request()
 {
    let mixed = Mixed::start().await;
    let hourly = mixed.hourly().await;
    assert_eq!(
        jobs::admit(mixed.stack.pool(), &*hourly).await.unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let pause = mixed.paused().await;

    let old = mixed.leases_by_0_22_0().await.unwrap();
    let ended = mixed.run_whole_by_0_22_0(&old).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(ended["gave_up"], false, "{ended}");
    assert_eq!(ended["leased_by"], Value::Null, "{ended}");
    assert_eq!(ended["stop_asked_by_change"], json!(pause.change_id));
    assert_eq!(mixed.looked(&hourly).await, Admitted::Paused);
    assert_eq!(mixed.passes().await, (1, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_0_23_0_began_is_taken_and_run_whole_by_0_22_0_and_a_pass_0_22_0_only_started_is_run_by_0_23_0()
 {
    let mixed = Mixed::start().await;
    let hourly = mixed.hourly().await;
    assert_eq!(
        jobs::admit(mixed.stack.pool(), &*hourly).await.unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let begun = mixed.stack.pass().await;
    assert_eq!(begun["lease_id"], Value::Null, "{begun}");

    let old = mixed.leases_by_0_22_0().await.unwrap();
    assert_eq!(json!(old.pass_id), begun["pass_id"]);
    assert_eq!(mixed.run_whole_by_0_22_0(&old).await["result"], "PASS");

    let started = mixed.started_by_0_22_0().await;
    mixed.released_by_0_22_0(&started).await;
    let turned = mixed.of_0_23_0.turn().await.unwrap();
    assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
    let ended = mixed.stack.pass().await;
    assert_eq!(ended["pass_id"], json!(started.pass_id));
    assert_eq!(ended["gave_up"], false, "{ended}");
    assert_eq!(mixed.passes().await, (2, 0));
}
