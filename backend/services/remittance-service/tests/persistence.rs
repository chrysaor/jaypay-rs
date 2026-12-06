mod support;

use std::time::Duration;

use jaypay_common::database::Database;
use remittance_service::{
    adapter::persistence::{PgRemittances, migrations},
    application::{Remittances, SweepPolicy},
    domain::{MembershipId, NewRemittance, Receiver, RequestId, Status},
};
use sqlx::Error;
use support::Postgres;
use uuid::Uuid;

const RETRY_AFTER: Duration = Duration::from_secs(60);

async fn store(postgres: &Postgres) -> (Database, PgRemittances) {
    let database = postgres.database().await;
    database.migrate(migrations()).await.unwrap();
    (database.clone(), PgRemittances::new(database))
}

fn to_member(request_id: &str) -> NewRemittance {
    NewRemittance {
        request_id: RequestId::parse(request_id).unwrap(),
        from: MembershipId::parse("1").unwrap(),
        receiver: Receiver::Member(MembershipId::parse("2").unwrap()),
        amount: 1000,
    }
}

async fn insert(
    database: &Database,
    request_id: &str,
    kind: &str,
    to_member: Option<i64>,
    bank: Option<(&str, &str)>,
    amount: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO remittance (remittance_id, request_id, from_membership_id, remittance_type, to_membership_id, \
         to_bank_name, to_bank_account_number, amount, remittance_status, requested_at, updated_at) \
         VALUES ($1, $2, 1, $3, $4, $5, $6, $7, 'REQUESTED', now(), now())",
    )
    .bind(Uuid::new_v4())
    .bind(request_id)
    .bind(kind)
    .bind(to_member)
    .bind(bank.map(|(name, _)| name))
    .bind(bank.map(|(_, number)| number))
    .bind(amount)
    .execute(database.pool())
    .await
    .map(|_| ())
}

fn violates(result: Result<(), Error>, constraint: &str) {
    match result {
        Err(Error::Database(failure)) => {
            assert_eq!(failure.constraint(), Some(constraint), "{failure}")
        }
        other => panic!("expected the check {constraint} to refuse the row, got {other:?}"),
    }
}

async fn requested_seconds_ago(database: &Database, remittance_id: Uuid, seconds: f64) {
    sqlx::query("UPDATE remittance SET requested_at = now() - make_interval(secs => $1) WHERE remittance_id = $2")
        .bind(seconds)
        .bind(remittance_id)
        .execute(database.pool())
        .await
        .unwrap();
}

async fn swept(remittances: &PgRemittances) -> Vec<String> {
    let mut ids = Vec::new();
    let mut request_ids = Vec::new();
    let sweep = SweepPolicy {
        retry_after: RETRY_AFTER,
        attempts: 2,
        bank_processing_review_after: RETRY_AFTER,
    };
    while let Some(swept) = remittances.sweep_next(sweep, &ids).await.unwrap() {
        ids.push(swept.remittance.id);
        request_ids.push(swept.remittance.request.request_id.as_str().to_owned());
    }
    request_ids
}

#[tokio::test]
async fn claims_a_request_id_once() {
    let postgres = Postgres::start().await;
    let (_, remittances) = store(&postgres).await;

    let first = remittances.claim(&to_member("once")).await.unwrap();
    let mut other = to_member("once");
    other.amount = 2000;
    let second = remittances.claim(&other).await.unwrap();

    assert!(first.stored_by_this_claim);
    assert!(!second.stored_by_this_claim);
    assert_eq!(second.remittance, first.remittance);
    assert_eq!(first.remittance.status, Status::Requested);
    assert_eq!(first.remittance.request, to_member("once"));
}

#[tokio::test]
async fn refuses_rows_the_schema_does_not_allow() {
    let postgres = Postgres::start().await;
    let (database, _) = store(&postgres).await;

    violates(
        insert(&database, "zero", "MEMBER", Some(2), None, 0).await,
        "remittance_amount_positive",
    );
    violates(
        insert(&database, "self", "MEMBER", Some(1), None, 1000).await,
        "remittance_receiver_matches_type",
    );
    violates(
        insert(
            &database,
            "bank-member",
            "BANK_ACCOUNT",
            Some(2),
            None,
            1000,
        )
        .await,
        "remittance_receiver_matches_type",
    );
    violates(
        insert(
            &database,
            "member-bank",
            "MEMBER",
            None,
            Some(("Jay Bank", "1002")),
            1000,
        )
        .await,
        "remittance_receiver_matches_type",
    );
}

#[tokio::test]
async fn moves_only_from_the_status_it_expects() {
    let postgres = Postgres::start().await;
    let (_, remittances) = store(&postgres).await;
    let id = remittances
        .claim(&to_member("advance"))
        .await
        .unwrap()
        .remittance
        .id;

    assert!(
        !remittances
            .advance(id, Status::Debited, Status::Completed)
            .await
            .unwrap()
    );
    assert!(
        remittances
            .advance(id, Status::Requested, Status::Debited)
            .await
            .unwrap()
    );
    assert!(
        !remittances
            .advance(id, Status::Requested, Status::Failed)
            .await
            .unwrap()
    );
    assert!(
        remittances
            .advance(id, Status::Debited, Status::Completed)
            .await
            .unwrap()
    );
    assert!(
        !remittances
            .advance(id, Status::Debited, Status::Completed)
            .await
            .unwrap()
    );
    assert_eq!(
        remittances.find(id).await.unwrap().status,
        Status::Completed
    );
}

#[tokio::test]
async fn sweeps_an_unfinished_remittance_once_for_each_retry_after_it_waited_up_to_its_attempts() {
    let postgres = Postgres::start().await;
    let (database, remittances) = store(&postgres).await;
    remittances.claim(&to_member("sweep-fresh")).await.unwrap();
    let due = remittances
        .claim(&to_member("sweep-due"))
        .await
        .unwrap()
        .remittance
        .id;
    for finished in [Status::Completed, Status::Failed, Status::Refunded] {
        let id = remittances
            .claim(&to_member(&format!("sweep-{}", finished.as_str())))
            .await
            .unwrap()
            .remittance
            .id;
        remittances
            .advance(id, Status::Requested, finished)
            .await
            .unwrap();
        requested_seconds_ago(&database, id, 1000.0).await;
    }
    requested_seconds_ago(&database, due, 90.0).await;

    assert_eq!(swept(&remittances).await, ["sweep-due"]);
    assert!(swept(&remittances).await.is_empty());
    remittances
        .advance(due, Status::Requested, Status::Refunding)
        .await
        .unwrap();
    requested_seconds_ago(&database, due, 150.0).await;
    assert_eq!(swept(&remittances).await, ["sweep-due"]);
    requested_seconds_ago(&database, due, 1000.0).await;
    assert!(swept(&remittances).await.is_empty());

    let attempts: i32 =
        sqlx::query_scalar("SELECT sweep_attempts FROM remittance WHERE remittance_id = $1")
            .bind(due)
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(attempts, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn sweeps_at_once_pick_each_remittance_once_in_one_wait() {
    let postgres = Postgres::start().await;
    let (database, remittances) = store(&postgres).await;
    let mut due = Vec::new();
    for number in 0..8 {
        let request_id = format!("sweep-at-once-{number}");
        let id = remittances
            .claim(&to_member(&request_id))
            .await
            .unwrap()
            .remittance
            .id;
        requested_seconds_ago(&database, id, 90.0).await;
        due.push(request_id);
    }

    let (first, second, third, fourth) = tokio::join!(
        swept(&remittances),
        swept(&remittances),
        swept(&remittances),
        swept(&remittances)
    );
    let mut picked = [first, second, third, fourth].concat();
    picked.sort();

    assert_eq!(picked, due);
    let counted: Vec<i32> =
        sqlx::query_scalar("SELECT sweep_attempts FROM remittance ORDER BY request_id")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(counted, [1; 8]);
}

#[tokio::test]
async fn migrating_again_or_from_several_instances_at_once_changes_nothing() {
    let postgres = Postgres::start().await;
    let first = postgres.database().await;
    let second = postgres.database().await;

    let (one, other) = tokio::join!(first.migrate(migrations()), second.migrate(migrations()));
    one.unwrap();
    other.unwrap();
    first.migrate(migrations()).await.unwrap();

    let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
        .fetch_one(first.pool())
        .await
        .unwrap();
    assert_eq!(applied, i64::try_from(migrations().iter().count()).unwrap());
}
