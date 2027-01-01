mod support;

use std::sync::Arc;

use payment_service::{
    application::PaymentUseCases,
    domain::{Reason, ReasonCode},
    upgrade,
};
use sqlx::{Connection, PgConnection};
use time::OffsetDateTime;

use support::{
    Payment, Postgres,
    money::{BALANCED, Money},
    old_payouts as old,
};

const LAST_MIGRATION_OF_0_23_0: i64 = 84;
const LAST_MIGRATION_BEFORE_THE_FILL: i64 = 88;
const MERCHANT: i64 = 7;
const WAITS_FOR_A_LOCK: &str = "\
SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database() \
  AND wait_event_type = 'Lock')";

#[derive(Clone, Copy, Debug)]
enum Acted {
    Closed(&'static str),
    Retried,
    SettledAgain,
}

async fn acted(connection: &mut PgConnection, payment: i64, acted: Acted) -> OffsetDateTime {
    let (action, outcome, before) = match acted {
        Acted::Closed(outcome) => ("CLOSE", Some(outcome), "REQUESTED"),
        Acted::Retried => ("RETRY", None, "REQUESTED"),
        Acted::SettledAgain => ("SETTLE_AGAIN", None, "ENTRY_NOT_POSTABLE"),
    };
    sqlx::query_scalar(
        "INSERT INTO review_action \
         (payment_id, action, status_before, reason_code, reason, staff, outcome, acted_at) \
         VALUES ($1, $2, $3, 'OTHER', 'Looked at it', 'operator-1', $4, clock_timestamp()) \
         RETURNING acted_at",
    )
    .bind(payment)
    .bind(action)
    .bind(before)
    .bind(outcome)
    .fetch_one(connection)
    .await
    .unwrap()
}

async fn of_0_23_0(postgres: &Postgres) -> PgConnection {
    old::migrated_to(postgres, LAST_MIGRATION_OF_0_23_0).await
}

async fn waiting(connection: &mut PgConnection, status: &str, actions: &[Acted]) -> Waiting {
    let id = old::payment(connection, MERCHANT, status, old::Payout::NotStarted).await;
    let mut acted_at = Vec::new();
    for action in actions {
        acted_at.push(acted(connection, id, *action).await);
    }
    Waiting { id, acted_at }
}

struct Waiting {
    id: i64,
    acted_at: Vec<OffsetDateTime>,
}

async fn close_requested_at(connection: &mut PgConnection, payment: i64) -> Option<OffsetDateTime> {
    sqlx::query_scalar("SELECT close_requested_at FROM payment WHERE payment_id = $1")
        .bind(payment)
        .fetch_one(connection)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_upgrade_gives_a_close_that_waits_without_its_time_the_time_it_was_first_asked() {
    use Acted::{Closed, Retried, SettledAgain};
    let postgres = Postgres::start().await;
    let mut connection = of_0_23_0(&postgres).await;
    let mut expected = Vec::new();
    for (status, actions, first) in [
        ("REQUESTED", vec![Closed("STARTED")], Some(0)),
        (
            "REQUESTED",
            vec![
                Closed("STARTED"),
                Closed("VOID_NOT_CONFIRMED"),
                Closed("STARTED"),
            ],
            Some(0),
        ),
        (
            "REQUESTED",
            vec![Closed("STARTED"), Retried, Closed("STARTED")],
            Some(2),
        ),
        ("REQUESTED", vec![Closed("STARTED"), Retried], None),
        (
            "REQUESTED",
            vec![Closed("STARTED"), Retried, Closed("VOID_NOT_CONFIRMED")],
            None,
        ),
        ("REQUESTED", vec![Retried], None),
        ("REQUESTED", vec![], None),
        ("PAID", vec![SettledAgain], None),
        (
            "FAILED",
            vec![Closed("STARTED"), Closed("DEBIT_VOIDED")],
            None,
        ),
    ] {
        let payment = waiting(&mut connection, status, &actions).await;
        let asked = first.map(|first: usize| payment.acted_at[first]);
        expected.push((payment.id, format!("{status} {actions:?}"), asked));
    }
    let kept = waiting(&mut connection, "REQUESTED", &[Closed("STARTED")]).await;
    let asked_before: OffsetDateTime = sqlx::query_scalar(
        "UPDATE payment SET close_requested_at = now() - interval '1 hour' \
         WHERE payment_id = $1 RETURNING close_requested_at",
    )
    .bind(kept.id)
    .fetch_one(&mut connection)
    .await
    .unwrap();
    expected.push((kept.id, "kept".to_owned(), Some(asked_before)));

    upgrade(&postgres.database().await).await.unwrap();

    for (payment, what, asked) in expected {
        assert_eq!(
            close_requested_at(&mut connection, payment).await,
            asked,
            "{what}"
        );
    }
}

#[tokio::test]
async fn a_retry_0_23_0_commits_while_the_upgrade_waits_for_it_is_not_overwritten() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_BEFORE_THE_FILL).await;
    let payment = waiting(&mut connection, "REQUESTED", &[Acted::Closed("STARTED")]).await;
    let mut instance_of_0_23_0 = PgConnection::connect(&postgres.url).await.unwrap();
    let mut retry = instance_of_0_23_0.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
        .bind(payment.id)
        .execute(&mut *retry)
        .await
        .unwrap();
    acted(&mut retry, payment.id, Acted::Retried).await;
    let database = postgres.database().await;

    let (upgraded, ()) = tokio::join!(upgrade(&database), async {
        while !sqlx::query_scalar::<_, bool>(WAITS_FOR_A_LOCK)
            .fetch_one(&mut connection)
            .await
            .unwrap()
        {
            tokio::task::yield_now().await;
        }
        sqlx::query("UPDATE payment SET close_requested_at = NULL WHERE payment_id = $1")
            .bind(payment.id)
            .execute(&mut *retry)
            .await
            .unwrap();
        retry.commit().await.unwrap();
    });
    upgraded.unwrap();

    assert_eq!(close_requested_at(&mut connection, payment.id).await, None);
}

#[tokio::test]
async fn the_upgrade_holds_back_no_payment_but_the_one_it_fills() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_BEFORE_THE_FILL).await;
    let asked = waiting(&mut connection, "REQUESTED", &[Acted::Closed("STARTED")]).await;
    let other = waiting(&mut connection, "REQUESTED", &[]).await;
    let mut instance_of_0_23_0 = PgConnection::connect(&postgres.url).await.unwrap();
    let mut held = instance_of_0_23_0.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
        .bind(asked.id)
        .execute(&mut *held)
        .await
        .unwrap();
    let database = postgres.database().await;

    let (upgraded, written) = tokio::join!(upgrade(&database), async {
        while !sqlx::query_scalar::<_, bool>(WAITS_FOR_A_LOCK)
            .fetch_one(&mut connection)
            .await
            .unwrap()
        {
            tokio::task::yield_now().await;
        }
        sqlx::query("SET lock_timeout = '500ms'")
            .execute(&mut connection)
            .await
            .unwrap();
        let changed =
            sqlx::query("UPDATE payment SET request_price = request_price WHERE payment_id = $1")
                .bind(other.id)
                .execute(&mut connection)
                .await;
        held.commit().await.unwrap();
        changed
    });

    upgraded.unwrap();
    assert_eq!(written.unwrap().rows_affected(), 1);
    assert_eq!(
        close_requested_at(&mut connection, asked.id).await,
        Some(asked.acted_at[0])
    );
}

const PAID_BY_0_23_0: &str = "\
UPDATE payment SET payment_status = 'PAID', close_requested_at = NULL, approved_at = now(), \
  public_id = NULL \
WHERE payment_id = $1 AND payment_status = 'REQUESTED'";

#[tokio::test]
async fn the_upgrade_lists_what_was_paid_while_a_close_was_pending_and_nobody_looked_at() {
    use Acted::{Closed, Retried, SettledAgain};
    let postgres = Postgres::start().await;
    let mut connection = of_0_23_0(&postgres).await;
    let mut expected = Vec::new();
    for (status, actions, listed) in [
        (
            "PAID",
            vec![Closed("STARTED"), Closed("DEBIT_APPLIED")],
            true,
        ),
        ("SETTLED", vec![Closed("STARTED"), SettledAgain], true),
        ("PAID", vec![Closed("STARTED"), Retried], false),
        (
            "PAID",
            vec![Closed("STARTED"), Retried, Closed("DEBIT_APPLIED")],
            false,
        ),
        ("PAID", vec![], false),
    ] {
        let payment = waiting(&mut connection, status, &actions).await;
        let asked = listed.then(|| payment.acted_at[0]);
        expected.push((payment.id, format!("{status} {actions:?}"), asked));
    }

    upgrade(&postgres.database().await).await.unwrap();

    for (payment, what, asked) in &expected {
        assert_eq!(
            close_requested_at(&mut connection, *payment).await,
            *asked,
            "{what}"
        );
    }
    let money = Arc::new(Money::beside(&postgres, BALANCED).await);
    let service = Payment::as_its_database_is_beside(postgres, money, true).await;
    assert_eq!(service.payments.paid_despite_close().await, Ok(2));
}

#[tokio::test]
async fn a_payment_0_23_0_pays_beside_this_release_while_a_close_is_pending_is_found_once() {
    let service = Payment::start().await;
    let mut connection = PgConnection::connect(&service.postgres.url).await.unwrap();
    let payment = waiting(&mut connection, "REQUESTED", &[Acted::Closed("STARTED")]).await;
    let paid = sqlx::query(PAID_BY_0_23_0)
        .bind(payment.id)
        .execute(&mut connection)
        .await
        .unwrap();
    assert_eq!(paid.rows_affected(), 1);

    let found = service.payments.paid_despite_close().await;
    let acknowledged = service
        .payments
        .acknowledge_paid_despite_close(
            payment.id,
            Reason {
                code: ReasonCode::Other,
                note: "Looked at it".to_owned(),
                reference: Some("CASE-1".to_owned()),
                staff: "operator-1".to_owned(),
            },
        )
        .await;
    let after = service.payments.paid_despite_close().await;

    assert_eq!(found, Ok(1));
    assert!(acknowledged.is_ok(), "{acknowledged:?}");
    assert_eq!(after, Ok(0));
}
