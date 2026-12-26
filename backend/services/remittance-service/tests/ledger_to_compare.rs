mod support;

use std::{collections::BTreeSet, sync::Arc};

use jaypay_common::database::Database;
use remittance_service::{
    adapter::persistence::{PgRemittances, migrations},
    application::Remittances,
    domain::{
        MembershipId, NewRemittance, Receiver, RequestId,
        ledger_check::{Look, Progress, Row},
    },
};
use sqlx::Row as _;
use support::Postgres;
use time::OffsetDateTime;
use tokio::task::JoinSet;
use uuid::Uuid;

const LIST_AND_FIRST_FILL: i64 = 10;
const STATUSES: [&str; 9] = [
    "REQUESTED",
    "DEBITED",
    "TRANSFERRING",
    "COMPLETED",
    "FAILED",
    "REFUNDING",
    "REFUNDED",
    "REFUND_CLOSED",
    "PAUSED",
];

fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    for kind in ["MEMBER", "BANK_ACCOUNT"] {
        for status in STATUSES {
            for bits in 0..32 {
                let flag = |bit: i32| bits & (1 << bit) != 0;
                rows.push(Row {
                    id: Uuid::now_v7(),
                    kind: kind.to_owned(),
                    status: status.to_owned(),
                    from: 1,
                    to: (kind == "MEMBER").then_some(2),
                    amount: 1000,
                    closed_without_the_bank: flag(0),
                    acknowledged_as_paid_after_the_refund: flag(1),
                    refund_refusal: None,
                    refunded_by: flag(2).then(|| "refund-by-hand".to_owned()),
                    paid_after_refund: flag(3),
                    bank_claim_answered_at: flag(4).then_some(OffsetDateTime::UNIX_EPOCH),
                    updated_at: OffsetDateTime::UNIX_EPOCH,
                });
            }
        }
    }
    rows
}

async fn store(database: &Database, row: &Row) {
    sqlx::query(
        "INSERT INTO remittance (remittance_id, request_id, from_membership_id, remittance_type, to_membership_id, \
         to_bank_name, to_bank_account_number, amount, remittance_status, requested_at, updated_at, \
         refunded_by_request_id, paid_after_refund, bank_claim_answered_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now(), $10, $11, $12, $13)",
    )
    .bind(row.id)
    .bind(row.id.to_string())
    .bind(row.from)
    .bind(&row.kind)
    .bind(row.to)
    .bind(row.to.is_none().then_some("bank"))
    .bind(row.to.is_none().then_some("100-200"))
    .bind(row.amount)
    .bind(&row.status)
    .bind(row.updated_at)
    .bind(&row.refunded_by)
    .bind(row.paid_after_refund)
    .bind(row.bank_claim_answered_at)
    .execute(database.pool())
    .await
    .unwrap();
    let actions = [
        (true, "CLOSE_AS_PAID", Some("COMPLETED")),
        (true, "CLOSE_AS_NOT_PAID", Some("REFUNDED")),
        (
            row.closed_without_the_bank,
            "CLOSE_AS_NOT_PAID",
            Some("CLOSED_WITHOUT_THE_BANK"),
        ),
        (
            row.acknowledged_as_paid_after_the_refund,
            "ACKNOWLEDGE_REFUNDED_BUT_PAID",
            None,
        ),
    ];
    for (_, action, outcome) in actions.into_iter().filter(|(acted, ..)| *acted) {
        sqlx::query(
            "INSERT INTO review_action (remittance_id, action, outcome, status_before, reason_code, reason, staff) \
             VALUES ($1, $2, $3, 'TRANSFERRING', 'OTHER', 'a reason', 'staff')",
        )
        .bind(row.id)
        .bind(action)
        .bind(outcome)
        .execute(database.pool())
        .await
        .unwrap();
    }
}

async fn listed(database: &Database) -> BTreeSet<Uuid> {
    sqlx::query("SELECT remittance_id FROM remittance_ledger_to_compare")
        .fetch_all(database.pool())
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get("remittance_id"))
        .collect()
}

#[tokio::test]
async fn the_migration_lists_exactly_the_remittances_the_rules_say_still_move() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let mut before = migrations();
    before.migrations = before
        .migrations
        .iter()
        .filter(|migration| migration.version < LIST_AND_FIRST_FILL)
        .cloned()
        .collect();
    database.migrate(before).await.unwrap();
    let rows = rows();
    for row in &rows {
        store(&database, row).await;
    }

    database.migrate(migrations()).await.unwrap();

    let listed = listed(&database).await;
    let mut settled = 0;
    for row in rows {
        let still_moves = match row.clone().look() {
            Look::Read(seen) => seen.progress() == Progress::Open,
            Look::Unreadable(_) => true,
        };
        settled += usize::from(!still_moves);
        assert_eq!(listed.contains(&row.id), still_moves, "{row:?}");
    }
    assert!(settled > 0 && settled < listed.len());
}

fn to_member(request_id: &str) -> NewRemittance {
    NewRemittance {
        request_id: RequestId::parse(request_id).unwrap(),
        from: MembershipId::parse("1").unwrap(),
        receiver: Receiver::Member(MembershipId::parse("2").unwrap()),
        amount: 1000,
    }
}

async fn remittances(database: &Database) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM remittance")
        .fetch_one(database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_claim_lists_the_remittance_it_stores_and_a_repeat_lists_nothing_more() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    database.migrate(migrations()).await.unwrap();
    let store = PgRemittances::new(database.clone());

    let first = store.claim(&to_member("once")).await.unwrap();

    assert!(first.stored_by_this_claim);
    assert_eq!(
        listed(&database).await,
        BTreeSet::from([first.remittance.id])
    );

    let again = store.claim(&to_member("once")).await.unwrap();

    assert!(!again.stored_by_this_claim);
    assert_eq!(again.remittance, first.remittance);
    assert_eq!(remittances(&database).await, 1);
    assert_eq!(
        listed(&database).await,
        BTreeSet::from([first.remittance.id])
    );
}

#[tokio::test]
async fn a_repeat_does_not_list_again_a_remittance_that_was_taken_off_the_list() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    database.migrate(migrations()).await.unwrap();
    let store = PgRemittances::new(database.clone());
    store.claim(&to_member("once")).await.unwrap();
    sqlx::query("DELETE FROM remittance_ledger_to_compare")
        .execute(database.pool())
        .await
        .unwrap();

    let again = store.claim(&to_member("once")).await.unwrap();

    assert!(!again.stored_by_this_claim);
    assert!(listed(&database).await.is_empty());
}

#[tokio::test]
async fn claims_of_one_request_id_at_once_store_and_list_one_remittance() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    database.migrate(migrations()).await.unwrap();
    let store = Arc::new(PgRemittances::new(database.clone()));
    let mut at_once = JoinSet::new();

    for _ in 0..8 {
        let store = store.clone();
        at_once.spawn(async move { store.claim(&to_member("at-once")).await });
    }

    let claims = at_once.join_all().await;
    let claims: Vec<_> = claims.into_iter().map(Result::unwrap).collect();
    assert_eq!(
        claims
            .iter()
            .filter(|claim| claim.stored_by_this_claim)
            .count(),
        1
    );
    assert!(
        claims
            .iter()
            .all(|claim| claim.remittance == claims[0].remittance)
    );
    assert_eq!(remittances(&database).await, 1);
    assert_eq!(
        listed(&database).await,
        BTreeSet::from([claims[0].remittance.id])
    );
}
