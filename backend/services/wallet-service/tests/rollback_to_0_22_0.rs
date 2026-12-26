mod support;

use std::time::Duration;

use jaypay_common::{
    jobs::{self, Admitted, Asked, Change, StartedBy},
    metrics::Metrics,
    staff::StaffReason,
};
use outlast::saga::Saga;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool, Row, postgres::PgRow};
use support::{Postgres, ledger::MoneyLedger, passes::Worker};
use uuid::Uuid;
use wallet_service::adapter::{
    history::OPEN,
    ledger::{Held, LedgerAnswer, LedgerStep},
    ledger_pass::{PassTiming, Phase, Stepped},
    top_up::{Stage, TopUp, TopUpOrder},
};

const THE_RELEASE_BEFORE: i64 = 12;
const ADDS_THE_CHECK_OF_A_FINDING: i64 = 15;
const RETIREMENT_AS_0_22_0_READS_IT: &str =
    "SELECT retirement_id FROM old_top_up_copy WHERE certified_at IS NOT NULL";
const KEPT: &str = "\
SELECT jsonb_build_object('copy', to_jsonb(copy), 'comparisons', \
  (SELECT coalesce(jsonb_agg(to_jsonb(run) ORDER BY run.comparison_id), '[]') \
   FROM handover_comparison run)) FROM old_top_up_copy copy";
const KEPT_BY_0_22_0: &str = "\
WITH compared AS ( \
  INSERT INTO handover_comparison (asked_by, ended_at, copy_finished, old_top_ups, \
    old_top_ups_not_copied_yet, differences, money_service_drained, money_service_left) \
  VALUES ('wallet-service', now(), true, 0, 0, 0, true, '{\"version\": 2}') RETURNING comparison_id) \
UPDATE old_top_up_copy SET retirement_id = '0193e2a0-7c1d-7b6a-9d55-3f2a1c0b9e77', certified_at = now(), \
  final_comparison_id = compared.comparison_id, finished_at = now(), drain_version = 2, \
  drain_version_finished_at = now(), revision = revision + 1 FROM compared";
const WITHOUT_A_REASON_TO_CERTIFY: [(&str, &str); 8] = [
    ("0.22.0 or 0.21.0 certified it", KEPT_BY_0_22_0),
    (
        "an old top-up was copied",
        "INSERT INTO top_up (request_id, membership_id, amount, copied_status) VALUES ('old-1', '7', 1000, 'SUCCEEDED')",
    ),
    (
        "a top-up is listed",
        "INSERT INTO top_up (request_id, membership_id, amount) VALUES ('new-1', '7', 1000)",
    ),
    (
        "a top-up runs that no list shows",
        "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('top-up', 'new-1', '{}', 1)",
    ),
    (
        "a copy was started",
        "UPDATE old_top_up_copy SET rounds_started = 1",
    ),
    (
        "a copy counted old top-ups that run",
        "UPDATE old_top_up_copy SET rounds = 1, rounds_started = 1, running = 1, last_round_at = now()",
    ),
    (
        "a copy ended without a certification",
        "UPDATE old_top_up_copy SET rounds = 1, rounds_started = 1, last_round_at = now(), finished_at = now()",
    ),
    (
        "a comparison was asked for",
        "INSERT INTO handover_comparison (asked_by, ended_at, differences) VALUES ('operator-kim', now(), 1)",
    ),
];

macro_rules! LEASED_BY_0_22_0 {
    () => {
        "pass_id, phase, lease_id, walk_after, walk_until, walk_verified, \
     walk_verified AND NOT ledger_went_back AS walked_whole, compare_after, compare_until, asks_failed"
    };
}

const LEASE_OF_0_22_0: &str = concat!(
    "UPDATE top_up_ledger_pass SET lease_id = $1, leased_by = $2, leased_until = now() + make_interval(secs => $3) \
     WHERE ended_at IS NULL AND (leased_until IS NULL OR leased_until <= now()) RETURNING ",
    LEASED_BY_0_22_0!()
);
const START_OF_0_22_0: &str = concat!(
    "INSERT INTO top_up_ledger_pass (lease_id, leased_by, leased_until, ledger_watermark) \
     SELECT $1, $2, now() + make_interval(secs => $3), \
     (SELECT ledger_watermark FROM top_up_ledger_pass ORDER BY pass_id DESC LIMIT 1) \
     WHERE NOT EXISTS (SELECT 1 FROM top_up_ledger_pass WHERE started_at > now() - make_interval(secs => $4)) \
     ON CONFLICT DO NOTHING RETURNING ",
    LEASED_BY_0_22_0!()
);
const MOVE_OF_0_22_0: &str = concat!(
    "UPDATE top_up_ledger_pass SET leased_until = now() + make_interval(secs => $3), moved_at = now(), \
     phase = $4, walk_after = $5, walk_until = $6, walk_verified = $7, compare_after = $8, \
     compare_until = CASE WHEN $9 THEN (SELECT max(request_id) FROM top_up WHERE copied_status IS NULL) \
         ELSE compare_until END, \
     asks_failed = $10, \
     ledger_went_back = ledger_went_back OR coalesce($11::text::numeric < ledger_watermark::numeric, false), \
     ledger_watermark = coalesce($11::text, ledger_watermark), \
     entries_walked = entries_walked + $12, entries_of_top_ups = entries_of_top_ups + $13, \
     top_ups_read = top_ups_read + $14, matched = matched + $15, in_progress = in_progress + $16, \
     refused = refused + $17, differing = differing + $18, not_compared = not_compared + $19 \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL RETURNING ",
    LEASED_BY_0_22_0!()
);
const END_OF_0_22_0: &str = "UPDATE top_up_ledger_pass pass SET phase = 'ENDED', ended_at = now(), \
     lease_id = NULL, leased_by = NULL, leased_until = NULL, findings = seen.findings, \
     result = CASE WHEN pass.ledger_went_back OR NOT pass.walk_verified OR pass.not_compared > 0 THEN 'INCOMPLETE' \
         WHEN seen.findings > 0 THEN 'MISMATCH' ELSE 'PASS' END \
     FROM (SELECT count(*) AS findings FROM top_up_ledger_finding \
         WHERE last_pass_id = $1 AND kind <> 'NOT_COMPARED') seen \
     WHERE pass.pass_id = $1 AND pass.lease_id = $2 AND pass.ended_at IS NULL \
     RETURNING pass.pass_id, pass.result, pass.findings";
const RELEASE_OF_0_22_0: &str = "UPDATE top_up_ledger_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL";
const SEEN_OF_0_22_0: &str = "INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id, wallet_service, ledger) \
     SELECT found.request_id, found.kind, $1, $1, found.wallet_service, found.ledger \
     FROM unnest($2::text[], $3::text[], $4::text[], $5::text[]) AS found (request_id, kind, wallet_service, ledger) \
     ON CONFLICT (request_id, kind) WHERE cleared_at IS NULL DO UPDATE SET \
         passes_seen = top_up_ledger_finding.passes_seen \
             + (top_up_ledger_finding.last_pass_id < EXCLUDED.last_pass_id)::int, \
         last_pass_id = EXCLUDED.last_pass_id, last_seen_at = now(), \
         wallet_service = EXCLUDED.wallet_service, \
         ledger_walked_whole = CASE WHEN EXCLUDED.kind = 'ENTRY_WITHOUT_A_TOP_UP' \
                 AND top_up_ledger_finding.last_pass_id < EXCLUDED.last_pass_id \
                 AND (SELECT before.walk_verified FROM top_up_ledger_pass before \
                     WHERE before.pass_id = top_up_ledger_finding.last_pass_id) \
             THEN top_up_ledger_finding.ledger ELSE top_up_ledger_finding.ledger_walked_whole END, \
         ledger = CASE WHEN EXCLUDED.kind = 'ENTRY_WITHOUT_A_TOP_UP' \
                 AND top_up_ledger_finding.last_pass_id = EXCLUDED.last_pass_id \
             THEN left(concat_ws('; ', top_up_ledger_finding.ledger, EXCLUDED.ledger), $6) \
             ELSE EXCLUDED.ledger END \
     RETURNING request_id, kind, (xmax = 0) AS first_seen";
const CLEAR_ENTRIES_OF_0_22_0: &str = "UPDATE top_up_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE finding_id IN (SELECT finding_id FROM top_up_ledger_finding \
         WHERE kind = 'ENTRY_WITHOUT_A_TOP_UP' AND cleared_at IS NULL AND last_pass_id < $1 \
         ORDER BY last_pass_id, finding_id LIMIT $2)";
const OPEN_OF_0_22_0: &str = "INSERT INTO top_up (request_id, membership_id, amount) VALUES ($1, $2, $3) ON CONFLICT (request_id) DO NOTHING";
const STATE_AS_0_22_0_SHOWS_IT: &str = "SELECT CASE WHEN finding.cleared_at IS NOT NULL THEN 'CLEARED' \
     WHEN finding.kind = 'NOT_COMPARED' THEN 'NOT_COMPARED' \
     WHEN latest.action = 'ACCEPT' AND shown.whole \
         AND latest.accepted_wallet_service IS NOT DISTINCT FROM finding.wallet_service \
         AND latest.accepted_ledger IS NOT DISTINCT FROM shown.ledger \
     THEN 'ACCEPTED' ELSE 'OPEN' END AS state FROM top_up_ledger_finding finding \
     LEFT JOIN top_up_ledger_pass walking ON finding.kind = 'ENTRY_WITHOUT_A_TOP_UP' \
         AND walking.pass_id = finding.last_pass_id AND NOT walking.walk_verified \
     CROSS JOIN LATERAL (SELECT \
         CASE WHEN walking.pass_id IS NULL THEN finding.ledger \
             ELSE coalesce(finding.ledger_walked_whole, finding.ledger) END AS ledger, \
         walking.pass_id IS NULL OR finding.ledger_walked_whole IS NOT NULL AS whole) shown \
     LEFT JOIN LATERAL ( \
         SELECT taken.action_id, taken.action, taken.staff, taken.reason_code, taken.reason, taken.reference, \
             taken.wallet_service AS accepted_wallet_service, taken.ledger AS accepted_ledger, taken.acted_at \
         FROM top_up_ledger_finding_action taken WHERE taken.finding_id = finding.finding_id \
         ORDER BY taken.action_id DESC LIMIT 1) latest ON true \
     WHERE finding.cleared_at IS NULL ORDER BY finding.finding_id";
const AMOUNT: i64 = 7_000;
const MEMBER: &str = "7";
const AT_ONCE: PassTiming = PassTiming {
    start_every: Duration::ZERO,
    leased_for: Duration::from_secs(300),
    walk_waits_at_most: Duration::from_secs(1800),
    reads_again_for: Duration::ZERO,
    reads_again_until_it_is: Duration::from_secs(3300),
};

async fn on_schema(postgres: &Postgres, name: &str, version: i64) -> PgPool {
    let maker = PgPool::connect(&postgres.url("wallet")).await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&maker)
        .await
        .unwrap();
    let pool = PgPool::connect(&postgres.url(name)).await.unwrap();
    let mut connection = pool.acquire().await.unwrap();
    wallet_service::migrations()
        .run_to(version, &mut *connection)
        .await
        .unwrap();
    drop(connection);
    pool
}

async fn kept(pool: &PgPool) -> Value {
    sqlx::query_scalar(KEPT).fetch_one(pool).await.unwrap()
}

async fn starts_top_ups_with_0_22_0(pool: &PgPool) -> bool {
    sqlx::query_scalar::<_, Option<Uuid>>(RETIREMENT_AS_0_22_0_READS_IT)
        .fetch_optional(pool)
        .await
        .unwrap()
        .flatten()
        .is_some()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_database_starts_top_ups_with_0_22_0_beside_a_money_service_without_the_old_route() {
    let postgres = Postgres::start().await;
    let database = postgres.database(&Metrics::default()).await;

    database
        .migrate(wallet_service::migrations())
        .await
        .unwrap();

    assert!(starts_top_ups_with_0_22_0(database.pool()).await);
    let kept = kept(database.pool()).await;
    assert_eq!(kept["copy"]["retirement_id"], Uuid::nil().to_string());
    assert_eq!(kept["copy"]["rounds"], 0);
    let [certified] = kept["comparisons"].as_array().unwrap().as_slice() else {
        panic!("{kept}");
    };
    assert_eq!(certified["asked_by"], "migration 0014");
    assert_eq!(
        kept["copy"]["final_comparison_id"],
        certified["comparison_id"]
    );
    for never_asked in ["old_top_ups", "money_service_drained", "money_service_left"] {
        assert_eq!(certified[never_asked], Value::Null, "{never_asked}");
    }
    postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_the_release_before_is_certified_only_when_nothing_was_ever_copied_or_started()
 {
    let postgres = Postgres::start().await;
    let never_used = on_schema(&postgres, "never_used", THE_RELEASE_BEFORE).await;
    assert!(!starts_top_ups_with_0_22_0(&never_used).await);

    wallet_service::migrations().run(&never_used).await.unwrap();

    assert!(starts_top_ups_with_0_22_0(&never_used).await);
    for (number, (what, made_by)) in WITHOUT_A_REASON_TO_CERTIFY.into_iter().enumerate() {
        let used = on_schema(&postgres, &format!("used_{number}"), THE_RELEASE_BEFORE).await;
        sqlx::raw_sql(made_by).execute(&used).await.unwrap();
        let before = kept(&used).await;

        wallet_service::migrations().run(&used).await.unwrap();

        assert_eq!(kept(&used).await, before, "{what}");
        used.close().await;
    }
    postgres.container.stop().await.unwrap();
}

async fn check_of_the_id_of_a_finding(pool: &PgPool) -> (bool, bool) {
    let validated = sqlx::query_scalar(
        "SELECT convalidated FROM pg_constraint \
         WHERE conname = 'top_up_ledger_finding_names_what_an_entry_names'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let refused = sqlx::query(
        "WITH pass AS (INSERT INTO top_up_ledger_pass DEFAULT VALUES RETURNING pass_id) \
         INSERT INTO top_up_ledger_finding \
             (request_id, kind, first_pass_id, last_pass_id, wallet_service, ledger) \
         SELECT repeat('r', 256), 'MISSING', pass_id, pass_id, 'one', 'other' FROM pass",
    )
    .execute(pool)
    .await
    .unwrap_err();
    let refused_by_the_check = refused.as_database_error().unwrap().constraint()
        == Some("top_up_ledger_finding_names_what_an_entry_names");
    (validated, refused_by_the_check)
}

#[tokio::test]
async fn the_check_of_the_id_of_a_finding_holds_for_new_rows_before_a_later_migration_reads_the_old_ones()
 {
    let postgres = Postgres::start().await;
    let pool = on_schema(&postgres, "findings", ADDS_THE_CHECK_OF_A_FINDING).await;
    assert_eq!(check_of_the_id_of_a_finding(&pool).await, (false, true));

    wallet_service::migrations().run(&pool).await.unwrap();

    assert_eq!(check_of_the_id_of_a_finding(&pool).await, (true, true));
    postgres.container.stop().await.unwrap();
}

struct Mixed {
    postgres: Postgres,
    pool: PgPool,
    money: MoneyLedger,
    of_0_23_0: Worker,
}

struct LeasedBy0_22_0 {
    pass_id: i64,
    lease_id: Uuid,
    phase: String,
    walk_verified: bool,
    compare_until: Option<String>,
}

impl LeasedBy0_22_0 {
    fn read(row: &PgRow) -> Self {
        for column in ["walk_after", "walk_until", "compare_after"] {
            assert_eq!(row.get::<Option<String>, _>(column), None, "{column}");
        }
        Self {
            pass_id: row.get("pass_id"),
            lease_id: row.get("lease_id"),
            phase: row.get("phase"),
            walk_verified: row.get("walk_verified"),
            compare_until: row.get("compare_until"),
        }
    }
}

struct MoveOf0_22_0<'a> {
    phase: &'a str,
    walk_verified: bool,
    compare_after: Option<&'a str>,
    bounds_the_comparison: bool,
    top_ups_read: i64,
    matched: i64,
}

impl Mixed {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let database = postgres.database(&Metrics::default()).await;
        database
            .migrate(wallet_service::migrations())
            .await
            .unwrap();
        let pool = database.pool().clone();
        let money = MoneyLedger::start(&postgres).await;
        Self {
            of_0_23_0: Worker::new(
                pool.clone(),
                money.ledger.clone(),
                "new".to_owned(),
                AT_ONCE,
            ),
            postgres,
            pool,
            money,
        }
    }

    async fn credited(&self, begin: &'static str) -> String {
        let id = Uuid::new_v4().to_string();
        sqlx::query(begin)
            .bind(&id)
            .bind(MEMBER)
            .bind(AMOUNT)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO outlast_saga (kind, id, state, version) VALUES ($1, $2, $3, 4)")
            .bind(TopUp::KIND)
            .bind(&id)
            .bind(json!({"order": TopUpOrder::new(&id, MEMBER, AMOUNT, "bank", "110"), "stage": Stage::Recharged}))
            .execute(&self.pool)
            .await
            .unwrap();
        self.carried(LedgerStep::Credit, &id).await;
        id
    }

    async fn carried(&self, step: LedgerStep, id: &str) {
        let answer = self
            .money
            .ledger
            .carry(step, id, MEMBER, AMOUNT)
            .await
            .unwrap();
        assert_eq!(answer, LedgerAnswer::Carried, "{step:?}");
    }

    fn asked(&self) -> usize {
        let reads = &self.money.faults.reads;
        reads.asked_for_records() + reads.asked_for_entries() + reads.asked_for_named()
    }

    async fn held_alone(&self) -> String {
        let id = Uuid::new_v4().to_string();
        self.carried(LedgerStep::Hold(Held::RefusedCharge), &id)
            .await;
        id
    }

    async fn ended_by_0_23_0(&self) -> Value {
        let turned = self.of_0_23_0.turn().await.unwrap();
        assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
        self.pass().await
    }

    async fn pass(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(pass) FROM top_up_ledger_pass pass ORDER BY pass_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn place_and_list(&self) -> Value {
        sqlx::query_scalar(
            "SELECT jsonb_build_object('place', to_jsonb(place), 'listed', \
               (SELECT coalesce(jsonb_agg(request_id ORDER BY request_id), '[]') FROM top_up_ledger_to_compare)) \
             FROM top_up_ledger_place place",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn states_as_0_22_0_shows_them(&self) -> Vec<String> {
        sqlx::query_scalar(STATE_AS_0_22_0_SHOWS_IT)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    async fn started_by_0_22_0(&self) -> LeasedBy0_22_0 {
        let started = sqlx::query(START_OF_0_22_0)
            .bind(Uuid::new_v4())
            .bind("old")
            .bind(300_f64)
            .bind(0_f64)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        LeasedBy0_22_0::read(&started)
    }

    async fn leased_by_0_22_0(&self) -> LeasedBy0_22_0 {
        let leased = sqlx::query(LEASE_OF_0_22_0)
            .bind(Uuid::new_v4())
            .bind("old")
            .bind(300_f64)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        LeasedBy0_22_0::read(&leased)
    }

    async fn moved_by_0_22_0(&self, pass: &LeasedBy0_22_0, to: &MoveOf0_22_0<'_>) -> PgRow {
        self.moves_by_0_22_0(pass, to).await.unwrap()
    }

    async fn moves_by_0_22_0(&self, pass: &LeasedBy0_22_0, to: &MoveOf0_22_0<'_>) -> Option<PgRow> {
        sqlx::query(MOVE_OF_0_22_0)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .bind(300_f64)
            .bind(to.phase)
            .bind(None::<&str>)
            .bind(None::<&str>)
            .bind(to.walk_verified)
            .bind(to.compare_after)
            .bind(to.bounds_the_comparison)
            .bind(0_i16)
            .bind(None::<&str>)
            .bind(0_i64)
            .bind(0_i64)
            .bind(to.top_ups_read)
            .bind(to.matched)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .fetch_optional(&self.pool)
            .await
            .unwrap()
    }

    async fn released_by_0_22_0(&self, pass: &LeasedBy0_22_0) {
        let released = sqlx::query(RELEASE_OF_0_22_0)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .execute(&self.pool)
            .await
            .unwrap();
        assert_eq!(released.rows_affected(), 1);
    }

    async fn ended_by_0_22_0(&self, pass: &LeasedBy0_22_0) -> Value {
        let ended = sqlx::query(END_OF_0_22_0)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .execute(&self.pool)
            .await
            .unwrap();
        assert_eq!(ended.rows_affected(), 1);
        self.pass().await
    }

    async fn open_findings(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM top_up_ledger_finding WHERE cleared_at IS NULL")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_statements_of_0_22_0_run_a_whole_pass_on_the_schema_and_leave_the_place_and_the_list()
{
    let mixed = Mixed::start().await;
    mixed.ended_by_0_23_0().await;
    let listed = mixed.credited(OPEN).await;
    let not_listed = mixed.credited(OPEN_OF_0_22_0).await;
    let before = mixed.place_and_list().await;
    assert_eq!(before["listed"], json!([listed]));
    assert!(before["place"]["walk_from"].is_string());

    let pass = mixed.started_by_0_22_0().await;
    assert_eq!(
        (pass.phase.as_str(), pass.walk_verified),
        ("WALKING", false)
    );
    let alone = "held-alone";
    let seen = sqlx::query(SEEN_OF_0_22_0)
        .bind(pass.pass_id)
        .bind(vec![alone, not_listed.as_str()])
        .bind(vec!["ENTRY_WITHOUT_A_TOP_UP", "MISSING"])
        .bind(vec![None::<&str>, Some("Recharged")])
        .bind(vec![Some("held-alone 7000"), None])
        .bind(2_000_i32)
        .fetch_all(&mixed.pool)
        .await
        .unwrap();
    assert_eq!(seen.len(), 2);
    let walked = MoveOf0_22_0 {
        phase: "COMPARING",
        walk_verified: true,
        compare_after: None,
        bounds_the_comparison: true,
        top_ups_read: 0,
        matched: 0,
    };
    let moved = mixed.moved_by_0_22_0(&pass, &walked).await;
    assert!(moved.get::<bool, _>("walked_whole"));
    let moved: String = moved.get("compare_until");
    assert_eq!(moved, std::cmp::max(listed.clone(), not_listed.clone()));
    let cleared = sqlx::query(CLEAR_ENTRIES_OF_0_22_0)
        .bind(pass.pass_id)
        .bind(1_000_i64)
        .execute(&mixed.pool)
        .await
        .unwrap();
    assert_eq!(cleared.rows_affected(), 0);
    let compared = MoveOf0_22_0 {
        phase: "LOOKING_AGAIN",
        walk_verified: true,
        compare_after: Some(&moved),
        bounds_the_comparison: false,
        top_ups_read: 2,
        matched: 2,
    };
    mixed.moved_by_0_22_0(&pass, &compared).await;
    let ended = mixed.ended_by_0_22_0(&pass).await;

    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(ended["findings"], 2);
    assert_eq!(mixed.place_and_list().await, before);
    for column in [
        "entries_from",
        "entries_until",
        "entries_after",
        "own_moved_at",
    ] {
        assert_eq!(ended[column], Value::Null, "{column}");
    }
    assert_eq!(
        (&ended["walked"], &ended["entries_not_asked"]),
        (&json!(false), &json!(0))
    );
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_step_of_0_23_0_writes_a_column_that_tells_0_22_0_where_to_go_on_or_that_the_walk_was_whole()
 {
    let mixed = Mixed::start().await;
    mixed.ended_by_0_23_0().await;
    mixed.credited(OPEN).await;
    mixed.held_alone().await;

    let mut pass = mixed.of_0_23_0.leased().await.unwrap().unwrap();
    let mut phases = vec![pass.phase];
    loop {
        let kept = mixed.pass().await;
        for column in ["walk_after", "walk_until", "compare_after", "compare_until"] {
            assert_eq!(kept[column], Value::Null, "{column} in {:?}", pass.phase);
        }
        if kept["phase"] == "ENDED" {
            assert_eq!(kept["walk_verified"], true);
            assert_eq!(kept["result"], "MISMATCH");
            break;
        }
        assert_eq!(kept["walk_verified"], false, "{:?}", pass.phase);
        match mixed.of_0_23_0.step(&pass).await.unwrap() {
            Stepped::Moved(next) => {
                if phases.last() != Some(&next.phase) {
                    phases.push(next.phase);
                }
                pass = next;
            }
            Stepped::Ended(_) => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(
        phases,
        [Phase::Walking, Phase::Comparing, Phase::LookingAgain]
    );
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_0_23_0_left_comparing_is_ended_incomplete_by_0_22_0_and_the_next_pass_compares_the_list()
 {
    let mixed = Mixed::start().await;
    mixed.ended_by_0_23_0().await;
    let listed = mixed.credited(OPEN).await;
    mixed.held_alone().await;

    let mut pass = mixed.of_0_23_0.leased().await.unwrap().unwrap();
    while pass.phase == Phase::Walking {
        let Stepped::Moved(next) = mixed.of_0_23_0.step(&pass).await.unwrap() else {
            panic!("the pass did not go on");
        };
        pass = next;
    }
    assert_eq!(pass.phase, Phase::Comparing);
    mixed.of_0_23_0.release(&pass).await.unwrap();
    let before = mixed.place_and_list().await;
    assert_eq!(before["listed"], json!([listed]));
    assert_eq!(mixed.open_findings().await, 1);

    let taken = mixed.leased_by_0_22_0().await;
    assert_eq!(
        (
            taken.phase.as_str(),
            taken.walk_verified,
            &taken.compare_until
        ),
        ("COMPARING", false, &None)
    );
    let nothing_compared = MoveOf0_22_0 {
        phase: "LOOKING_AGAIN",
        walk_verified: taken.walk_verified,
        compare_after: None,
        bounds_the_comparison: false,
        top_ups_read: 0,
        matched: 0,
    };
    mixed.moved_by_0_22_0(&taken, &nothing_compared).await;
    let ended = mixed.ended_by_0_22_0(&taken).await;

    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(ended["top_ups_read"], 0);
    assert_eq!(mixed.open_findings().await, 1);
    assert_eq!(mixed.place_and_list().await, before);

    let next = mixed.ended_by_0_23_0().await;
    assert_eq!(next["result"], "MISMATCH");
    assert_eq!(
        (&next["top_ups_read"], &next["matched"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(mixed.place_and_list().await["listed"], json!([]));
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_0_22_0_moved_is_ended_incomplete_by_0_23_0_without_a_step() {
    let mixed = Mixed::start().await;
    mixed.ended_by_0_23_0().await;
    mixed.credited(OPEN).await;
    let before = mixed.place_and_list().await;
    let asked_before = mixed.asked();

    let pass = mixed.started_by_0_22_0().await;
    let past_the_comparison = MoveOf0_22_0 {
        phase: "LOOKING_AGAIN",
        walk_verified: true,
        compare_after: None,
        bounds_the_comparison: false,
        top_ups_read: 0,
        matched: 0,
    };
    mixed.moved_by_0_22_0(&pass, &past_the_comparison).await;
    mixed.released_by_0_22_0(&pass).await;
    let left = mixed.pass().await;
    for column in ["walk_after", "walk_until", "compare_after", "compare_until"] {
        assert_eq!(left[column], Value::Null, "{column}");
    }
    assert_eq!(left["walk_verified"], true);

    let ended = mixed.ended_by_0_23_0().await;

    assert_eq!(ended["pass_id"], json!(pass.pass_id));
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(ended["walk_verified"], false);
    assert_eq!(ended["top_ups_read"], 0);
    assert_eq!(mixed.asked(), asked_before);
    assert_eq!(mixed.place_and_list().await, before);

    let next = mixed.ended_by_0_23_0().await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(next["top_ups_read"], 1);
    assert_eq!(mixed.place_and_list().await["listed"], json!([]));
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_0_22_0_only_started_is_run_by_0_23_0_as_its_own() {
    let mixed = Mixed::start().await;
    mixed.ended_by_0_23_0().await;
    mixed.credited(OPEN).await;

    let pass = mixed.started_by_0_22_0().await;
    mixed.released_by_0_22_0(&pass).await;
    let ended = mixed.ended_by_0_23_0().await;

    assert_eq!(ended["pass_id"], json!(pass.pass_id));
    assert_eq!(ended["result"], "PASS");
    assert_eq!(ended["walk_verified"], true);
    assert_eq!(
        (&ended["top_ups_read"], &ended["matched"]),
        (&json!(1), &json!(1))
    );
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_entry_alone_is_accepted_as_0_22_0_shows_it_at_every_step_of_a_pass_of_0_23_0()
{
    let mixed = Mixed::start().await;
    mixed.ended_by_0_23_0().await;
    mixed.held_alone().await;
    let found = mixed.ended_by_0_23_0().await;
    assert_eq!(found["result"], "MISMATCH");
    assert_eq!(mixed.states_as_0_22_0_shows_them().await, ["OPEN"]);
    sqlx::query(
        "INSERT INTO top_up_ledger_finding_action \
             (finding_id, action, staff, reason_code, reason, reference, wallet_service, ledger) \
         SELECT finding_id, 'ACCEPT', 'operator-kim', 'OTHER', 'seen at the bank', 'ticket-1', wallet_service, ledger \
         FROM top_up_ledger_finding",
    )
    .execute(&mixed.pool)
    .await
    .unwrap();
    assert_eq!(mixed.states_as_0_22_0_shows_them().await, ["ACCEPTED"]);

    for _ in 0..2 {
        let mut pass = mixed.of_0_23_0.leased().await.unwrap().unwrap();
        let mut steps = 0;
        while let Stepped::Moved(next) = mixed.of_0_23_0.step(&pass).await.unwrap() {
            pass = next;
            steps += 1;
            assert_eq!(
                mixed.states_as_0_22_0_shows_them().await,
                ["ACCEPTED"],
                "{steps}"
            );
        }
        assert!(steps >= 3, "{steps}");
        let ended = mixed.pass().await;
        assert_eq!(
            (&ended["phase"], &ended["result"]),
            (&json!("ENDED"), &json!("MISMATCH"))
        );
        assert_eq!(mixed.states_as_0_22_0_shows_them().await, ["ACCEPTED"]);
    }
    mixed.postgres.container.stop().await.unwrap();
}

impl Mixed {
    async fn lap(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(lap) FROM top_up_ledger_lap lap ORDER BY lap_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn reads_a_lap_and_loses_the_lease(&self, reading: &Worker) {
        let mut pass = reading.leased().await.unwrap().unwrap();
        while self.pass().await["lap_id"].is_null() {
            pass = match reading.step(&pass).await.unwrap() {
                Stepped::Moved(pass) => pass,
                other => panic!("{other:?}"),
            };
        }
        sqlx::query("UPDATE top_up_ledger_pass SET leased_until = now() WHERE ended_at IS NULL")
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lap_stays_where_it_is_while_0_22_0_runs_the_pass_that_read_it() {
    let mixed = Mixed::start().await;
    let reading = Worker::new(
        mixed.pool.clone(),
        mixed.money.ledger.clone(),
        "reading".to_owned(),
        PassTiming {
            reads_again_for: Duration::from_secs(1200),
            ..AT_ONCE
        },
    );
    mixed.credited(OPEN).await;
    mixed.ended_by_0_23_0().await;
    let past_the_comparison = MoveOf0_22_0 {
        phase: "LOOKING_AGAIN",
        walk_verified: true,
        compare_after: None,
        bounds_the_comparison: false,
        top_ups_read: 0,
        matched: 0,
    };

    mixed.reads_a_lap_and_loses_the_lease(&reading).await;
    let begun = mixed.lap().await;
    assert_eq!(begun["ended_at"], Value::Null);
    let pass = mixed.leased_by_0_22_0().await;
    mixed.moved_by_0_22_0(&pass, &past_the_comparison).await;
    let ended = mixed.ended_by_0_22_0(&pass).await;
    assert_eq!(ended["lap_id"], begun["lap_id"]);
    assert_eq!(mixed.lap().await, begun);

    mixed.reads_a_lap_and_loses_the_lease(&reading).await;
    assert_eq!(mixed.lap().await, begun);
    let pass = mixed.leased_by_0_22_0().await;
    mixed.moved_by_0_22_0(&pass, &past_the_comparison).await;
    mixed.released_by_0_22_0(&pass).await;
    let asked_before = mixed.asked();
    let turned = reading.turn().await.unwrap();
    assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
    let ended = mixed.pass().await;
    assert_eq!(ended["pass_id"], json!(pass.pass_id));
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(mixed.asked(), asked_before);
    assert_eq!(mixed.lap().await, begun);

    let turned = reading.turn().await.unwrap();
    assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
    let read = mixed.lap().await;
    assert_eq!(read["lap_id"], begun["lap_id"]);
    assert!(read["ended_at"].is_string(), "{read}");
    assert_eq!(read["top_ups_read"], 1);
    mixed.postgres.container.stop().await.unwrap();
}

const HOUR_OF_0_22_0: f64 = 3600.0;
const WALKED_BY_0_22_0: MoveOf0_22_0<'static> = MoveOf0_22_0 {
    phase: "COMPARING",
    walk_verified: true,
    compare_after: None,
    bounds_the_comparison: true,
    top_ups_read: 0,
    matched: 0,
};
const COMPARED_BY_0_22_0: MoveOf0_22_0<'static> = MoveOf0_22_0 {
    phase: "LOOKING_AGAIN",
    walk_verified: true,
    compare_after: None,
    bounds_the_comparison: false,
    top_ups_read: 0,
    matched: 0,
};

impl Mixed {
    fn hourly(&self) -> Worker {
        Worker::new(
            self.pool.clone(),
            self.money.ledger.clone(),
            "hourly".to_owned(),
            PassTiming {
                start_every: Duration::from_secs(60 * 60),
                ..AT_ONCE
            },
        )
    }

    async fn paused(&self) -> Change {
        let until = sqlx::query_scalar("SELECT clock_timestamp() + interval '1 hour'")
            .fetch_one(&self.pool)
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
        jobs::pause(&self.pool, &*self.of_0_23_0, asked, until)
            .await
            .unwrap()
            .unwrap()
    }

    async fn looked(&self, worker: &Worker) -> Admitted {
        jobs::look(&self.pool, &**worker).await.unwrap()
    }

    async fn starts_by_0_22_0(&self) -> Option<PgRow> {
        sqlx::query(START_OF_0_22_0)
            .bind(Uuid::new_v4())
            .bind("old")
            .bind(300_f64)
            .bind(HOUR_OF_0_22_0)
            .fetch_optional(&self.pool)
            .await
            .unwrap()
    }

    async fn passes(&self) -> (i64, i64) {
        sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE ended_at IS NULL) FROM top_up_ledger_pass",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn the_lease_runs_out(&self) {
        let expired = sqlx::query(
            "UPDATE top_up_ledger_pass SET leased_until = now() - interval '1 second' WHERE lease_id IS NOT NULL",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(expired.rows_affected(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_0_22_0_began_and_ended_in_a_slot_is_the_pass_of_that_slot_for_0_23_0() {
    let mixed = Mixed::start().await;
    let hourly = mixed.hourly();

    let pass = mixed.started_by_0_22_0().await;
    mixed.moved_by_0_22_0(&pass, &WALKED_BY_0_22_0).await;
    mixed.moved_by_0_22_0(&pass, &COMPARED_BY_0_22_0).await;
    let ended = mixed.ended_by_0_22_0(&pass).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(ended["started_by"], "TIMER");
    assert_eq!(
        (&ended["asked_by_change"], &ended["stop_asked_by_change"]),
        (&Value::Null, &Value::Null)
    );

    assert_eq!(mixed.looked(&hourly).await, Admitted::Rests);
    assert_eq!(mixed.passes().await, (1, 0));
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_of_0_22_0_and_0_23_0_that_start_at_once_open_one_pass() {
    let mixed = Mixed::start().await;
    let hourly = mixed.hourly();

    for round in 1..=5 {
        let by_0_23_0: Vec<_> = (0..2)
            .map(|_| {
                let (pool, hourly) = (mixed.pool.clone(), hourly.clone());
                tokio::spawn(async move { jobs::admit(&pool, &*hourly).await })
            })
            .collect();
        let by_0_22_0 = mixed.starts_by_0_22_0().await;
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
            "UPDATE top_up_ledger_pass SET phase = 'ENDED', ended_at = now(), findings = 0, result = 'INCOMPLETE', \
                 lease_id = NULL, leased_by = NULL, leased_until = NULL WHERE ended_at IS NULL",
        )
        .execute(&mixed.pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE top_up_ledger_pass SET started_at = started_at - interval '61 minutes'",
        )
        .execute(&mixed.pool)
        .await
        .unwrap();
    }
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_0_22_0_starts_while_the_check_is_paused_is_asked_to_stop_and_ended_incomplete_once_its_lease_is_free()
 {
    let mixed = Mixed::start().await;
    mixed.credited(OPEN).await;
    let pause = mixed.paused().await;

    let old = mixed.started_by_0_22_0().await;
    let asked = mixed.asked();
    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::GoesOn);
    let held = mixed.pass().await;
    assert_eq!(held["ended_at"], Value::Null);
    assert_eq!(held["leased_by"], "old");
    assert_eq!(held["stop_asked_by_change"], json!(pause.change_id));

    mixed.released_by_0_22_0(&old).await;
    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::GoesOn);
    let ended = mixed.pass().await;
    assert_eq!(ended["pass_id"], json!(old.pass_id));
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(ended["walk_verified"], false);
    assert_eq!(mixed.asked(), asked);
    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::Paused);
    assert_eq!(mixed.passes().await, (1, 0));
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_ended_by_a_stop_is_not_moved_ended_taken_or_begun_again_by_0_22_0_that_held_it_before()
 {
    let mixed = Mixed::start().await;
    mixed.credited(OPEN).await;
    let old = mixed.started_by_0_22_0().await;
    mixed.moved_by_0_22_0(&old, &WALKED_BY_0_22_0).await;
    let pause = mixed.paused().await;
    mixed.the_lease_runs_out().await;

    assert_eq!(mixed.looked(&mixed.of_0_23_0).await, Admitted::GoesOn);
    let stopped = mixed.pass().await;
    assert_eq!(stopped["result"], "INCOMPLETE");
    assert_eq!(stopped["walk_verified"], false);
    assert_eq!(stopped["stop_asked_by_change"], json!(pause.change_id));

    assert!(
        mixed
            .moves_by_0_22_0(&old, &COMPARED_BY_0_22_0)
            .await
            .is_none()
    );
    let ended = sqlx::query(END_OF_0_22_0)
        .bind(old.pass_id)
        .bind(old.lease_id)
        .execute(&mixed.pool)
        .await
        .unwrap();
    assert_eq!(ended.rows_affected(), 0);
    let taken = sqlx::query(LEASE_OF_0_22_0)
        .bind(Uuid::new_v4())
        .bind("old")
        .bind(300_f64)
        .fetch_optional(&mixed.pool)
        .await
        .unwrap();
    assert!(taken.is_none());
    assert!(mixed.starts_by_0_22_0().await.is_none());
    assert_eq!(mixed.pass().await, stopped);
    assert_eq!(mixed.passes().await, (1, 0));
    mixed.postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_asked_to_stop_that_0_22_0_takes_first_ends_by_the_rules_of_0_22_0_and_keeps_the_request()
 {
    let mixed = Mixed::start().await;
    let hourly = mixed.hourly();
    assert_eq!(
        jobs::admit(&mixed.pool, &*hourly).await.unwrap(),
        Admitted::Began(StartedBy::Timer)
    );
    let pause = mixed.paused().await;

    let old = mixed.leased_by_0_22_0().await;
    mixed.moved_by_0_22_0(&old, &WALKED_BY_0_22_0).await;
    mixed.moved_by_0_22_0(&old, &COMPARED_BY_0_22_0).await;
    let ended = mixed.ended_by_0_22_0(&old).await;

    assert_eq!(ended["result"], "PASS");
    assert_eq!(ended["leased_by"], Value::Null);
    assert_eq!(ended["stop_asked_by_change"], json!(pause.change_id));
    assert_eq!(mixed.looked(&hourly).await, Admitted::Paused);
    assert_eq!(mixed.passes().await, (1, 0));
    mixed.postgres.container.stop().await.unwrap();
}
