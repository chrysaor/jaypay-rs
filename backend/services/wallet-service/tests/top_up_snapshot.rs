mod support;

use std::collections::{BTreeMap, HashMap};

use jaypay_common::metrics::Metrics;
use jaypay_top_up_review::Resolution;
use serde_json::json;
use sqlx::PgPool;
use support::Postgres;
use wallet_service::{
    adapter::{
        ledger::LedgerStep,
        top_up::{Failure, Review, Stage, TopUpOrder, TopUpState},
        top_up_snapshot::{TopUpExport, TopUpSnapshot},
    },
    domain::top_up_check::{Asked, Hold, Standing},
};

const AMOUNT: i64 = 7_000;

async fn migrated(postgres: &Postgres) -> PgPool {
    let database = postgres.database(&Metrics::default()).await;
    database
        .migrate(wallet_service::migrations())
        .await
        .unwrap();
    database.pool().clone()
}

fn state(id: &str, stage: Stage) -> serde_json::Value {
    json!(TopUpState {
        order: TopUpOrder {
            request_id: id.to_owned(),
            member: "7".to_owned(),
            amount: AMOUNT,
            bank_name: "bank".to_owned(),
            bank_account: "110".to_owned(),
            trace: HashMap::new(),
        },
        stage,
    })
}

async fn history(pool: &PgPool, id: &str, copied: Option<&str>) {
    sqlx::query(
        "INSERT INTO top_up (request_id, membership_id, amount, copied_status) VALUES ($1, '7', $2, $3)",
    )
    .bind(id)
    .bind(AMOUNT)
    .bind(copied)
    .execute(pool)
    .await
    .unwrap();
}

async fn saga(pool: &PgPool, id: &str, stage: Stage) {
    sqlx::query(
        "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('top-up', $1, $2, 1) \
         ON CONFLICT (kind, id) DO UPDATE SET state = EXCLUDED.state",
    )
    .bind(id)
    .bind(state(id, stage))
    .execute(pool)
    .await
    .unwrap();
}

async fn top_up(pool: &PgPool, id: &str, stage: Stage) {
    history(pool, id, None).await;
    saga(pool, id, stage).await;
}

async fn pending(pool: &PgPool, id: &str, action: &str) {
    sqlx::query(
        "INSERT INTO top_up_review_pending (request_id, action, lease_id, leased_until, staff) \
         VALUES ($1, $2, gen_random_uuid(), now(), 'kim')",
    )
    .bind(id)
    .bind(action)
    .execute(pool)
    .await
    .unwrap();
}

async fn acted(pool: &PgPool, id: &str, action: &str, outcome: &str, observed: Option<&str>) {
    sqlx::query(
        "INSERT INTO top_up_review_action (request_id, action, outcome, observed, staff, reason_code, reason) \
         VALUES ($1, $2, $3, $4, 'kim', 'OTHER', 'seen at the bank')",
    )
    .bind(id)
    .bind(action)
    .bind(outcome)
    .bind(observed)
    .execute(pool)
    .await
    .unwrap();
}

async fn asked(pool: &PgPool, id: &str, observed: &str) {
    acted(pool, id, "ASK_AGAIN", observed, Some(observed)).await;
}

async fn settled(pool: &PgPool, id: &str, action: &str, outcome: &str) {
    acted(pool, id, action, outcome, None).await;
}

fn in_review() -> Stage {
    Stage::ReviewNeeded {
        attempts: 1,
        reason: Review::RefundRefused,
    }
}

async fn taken(pool: &PgPool, page_size: u32) -> TopUpExport {
    TopUpSnapshot::begin(pool, 1, 100, page_size)
        .await
        .unwrap()
        .finish()
        .await
        .unwrap()
}

async fn refused(pool: &PgPool) -> String {
    match TopUpSnapshot::begin(pool, 1, 100, 10).await {
        Ok(_) => panic!("the snapshot was taken"),
        Err(refusal) => refusal.to_string(),
    }
}

fn standings(export: &TopUpExport) -> BTreeMap<&str, Standing> {
    export
        .top_ups
        .iter()
        .map(|top_up| (top_up.request_id.as_str(), top_up.standing))
        .collect()
}

#[tokio::test]
async fn the_snapshot_keeps_the_top_ups_as_they_stood_when_it_began() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    top_up(pool, "r-1", Stage::Crediting).await;
    top_up(pool, "r-2", in_review()).await;

    let snapshot = TopUpSnapshot::begin(pool, 1, 2, 1).await.unwrap();
    saga(pool, "r-1", Stage::Recharged).await;
    saga(pool, "r-2", Stage::Recharged).await;
    settled(pool, "r-2", "RESOLVE", "CHARGED").await;
    top_up(pool, "r-3", Stage::Crediting).await;
    let before = snapshot.finish().await.unwrap();
    assert_eq!(
        standings(&before),
        BTreeMap::from([
            ("r-1", Standing::Crediting),
            ("r-2", Standing::InReview(Hold::RefundUnconfirmed))
        ])
    );
    assert_eq!((before.controls.credited, before.controls.held), (0, 7_000));

    assert!(
        TopUpSnapshot::begin(pool, 2, 2, 1).await.is_err(),
        "a third top-up is over the limit"
    );
    let after = taken(pool, 2).await;
    assert_eq!(
        standings(&after),
        BTreeMap::from([
            ("r-1", Standing::Credited),
            ("r-2", Standing::CreditedAfterReview),
            ("r-3", Standing::Crediting),
        ])
    );
    assert_eq!(after.controls.credited, 14_000);
    assert!(after.controls.boundary.cutoff > before.controls.boundary.cutoff);
}

#[tokio::test]
async fn a_review_is_read_from_the_action_in_progress_and_the_one_that_settled_it() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    for (id, action) in [
        ("charging", "CHARGED"),
        ("refunding", "REFUNDED"),
        ("asking", "ASK_AGAIN"),
    ] {
        top_up(pool, id, in_review()).await;
        asked(pool, id, "UNCONFIRMED").await;
        pending(pool, id, action).await;
    }
    top_up(pool, "asked", in_review()).await;
    asked(pool, "asked", "REFUSED").await;
    top_up(pool, "refunded", Stage::RolledBack).await;
    asked(pool, "refunded", "FINISHED").await;
    settled(pool, "refunded", "ASK_AGAIN", "REFUNDED").await;
    top_up(pool, "rolled-back", Stage::RolledBack).await;
    top_up(pool, "failed", Stage::Failed(Failure::ChargeRefused)).await;
    top_up(
        pool,
        "stuck",
        Stage::LedgerRefused {
            step: LedgerStep::Credit,
            error: "TOP_UP_STEP_REFUSED".to_owned(),
        },
    )
    .await;
    history(pool, "old", Some("SUCCEEDED")).await;

    let export = taken(pool, 3).await;

    assert_eq!(
        standings(&export),
        BTreeMap::from([
            ("asked", Standing::InReview(Hold::RefundUnconfirmed)),
            (
                "asking",
                Standing::Settling(Hold::RefundUnconfirmed, Resolution::Refunded)
            ),
            (
                "charging",
                Standing::Settling(Hold::RefundUnconfirmed, Resolution::Charged)
            ),
            ("failed", Standing::Failed),
            ("refunded", Standing::RefundedAfterReview),
            (
                "refunding",
                Standing::Settling(Hold::RefundUnconfirmed, Resolution::Refunded)
            ),
            ("rolled-back", Standing::RolledBack),
            ("stuck", Standing::Refused(Asked::Credit)),
        ])
    );
    assert_eq!(export.copied, 1);
}

#[tokio::test]
async fn an_empty_history_is_a_snapshot_and_bounds_of_zero_are_not() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    for (generation, limit, page_size) in [(0, 1, 1), (1, 0, 1), (1, 1, 0)] {
        assert!(
            TopUpSnapshot::begin(pool, generation, limit, page_size)
                .await
                .is_err()
        );
    }
    let empty = taken(pool, 1).await;
    assert!(empty.top_ups.is_empty() && empty.controls.digests.is_empty());
    assert_eq!(empty.copied, 0);
}

#[tokio::test]
async fn records_that_disagree_refuse_the_snapshot_and_name_the_top_up() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    let clear = || async {
        sqlx::query("TRUNCATE top_up, outlast_saga, top_up_review_action, top_up_review_pending")
            .execute(pool)
            .await
            .unwrap();
    };

    history(pool, "r-1", None).await;
    assert!(refused(pool).await.contains("r-1 has neither a saga"));
    clear().await;

    saga(pool, "r-2", Stage::Recharged).await;
    assert!(refused(pool).await.contains("r-2 has no history row"));
    clear().await;

    history(pool, "r-3", Some("SUCCEEDED")).await;
    saga(pool, "r-3", Stage::Recharged).await;
    assert!(refused(pool).await.contains("r-3 has no history row"));
    clear().await;

    for change in [
        "UPDATE top_up SET amount = amount + 1",
        "UPDATE top_up SET membership_id = '8'",
    ] {
        top_up(pool, "r-4", Stage::Recharged).await;
        sqlx::query(change).execute(pool).await.unwrap();
        assert!(refused(pool).await.contains("r-4 differs"), "{change}");
        clear().await;
    }

    top_up(pool, "r-5", Stage::Recharged).await;
    settled(pool, "r-5", "RESOLVE", "REFUNDED").await;
    assert!(refused(pool).await.contains("r-5 contradicts"));
    settled(pool, "r-5", "RESOLVE", "CHARGED").await;
    assert!(refused(pool).await.contains("r-5 was settled twice"));
    clear().await;

    for action in ["RESOLVE", "ASK_AGAIN"] {
        top_up(pool, "r-7", Stage::RolledBack).await;
        settled(pool, "r-7", action, "GIVEN_BACK").await;
        assert!(
            refused(pool).await.contains("r-7 names GIVEN_BACK"),
            "{action}"
        );
        clear().await;
    }

    top_up(pool, "r-6", Stage::Recharged).await;
    sqlx::query("UPDATE top_up SET requested_at = now() + interval '1 hour'")
        .execute(pool)
        .await
        .unwrap();
    assert!(refused(pool).await.contains("not before the cutoff"));
}
