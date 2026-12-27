use super::super::wait_for_claims;
use super::{Ledger, PREPARE, Simulator, register, registered, support};
use banking_service::COMPANY_BANK_ACCOUNT_NUMBER;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;

fn asked(id: i64) -> Value {
    json!({
        "paymentId":id.to_string(), "merchantId":"1",
        "amount":5000, "currency":"KRW", "attemptKey":format!("settlement-{id}"),
        "controlIncarnation":uuid::Uuid::new_v4().to_string(), "controlRevision":4, "obligationRevision":3
    })
}

async fn attempts(banking: &support::Banking) -> Vec<(i64, i64)> {
    sqlx::query_as("SELECT payment_id, account_id FROM payout_attempt ORDER BY payment_id")
        .fetch_all(banking.database.pool())
        .await
        .unwrap()
}

async fn paid_to(banking: &support::Banking) -> Vec<(String, String, i64)> {
    sqlx::query_as(
        "SELECT request_id, to_account, amount FROM pretend_bank_received_transfer ORDER BY request_id",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

async fn registered_elsewhere(db: &mut sqlx::PgConnection, id: i64, number: &str, valid: bool) {
    sqlx::query(
        "INSERT INTO registered_bank_account \
         (registered_bank_account_id, membership_id, bank_name, bank_account_number, linked_status_is_valid) \
         VALUES ($1, '1', 'KB bank', $2, $3)",
    )
    .bind(id)
    .bind(number)
    .bind(valid)
    .execute(&mut *db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bank_account_change (membership_id, account_before, account_after, changed_by) \
         VALUES ('1', NULL, $1, 'MEMBER')",
    )
    .bind(id)
    .execute(db)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_preparation_names_no_account_and_banking_binds_the_current_one() {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    let mut named = asked(10);
    named["accountId"] = "1".into();

    assert_eq!(
        simulator.request(PREPARE, &named).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(attempts(&banking).await, []);
    assert_eq!(simulator.asked(), 0);

    assert_eq!(
        simulator.request(PREPARE, &asked(10)).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(attempts(&banking).await, [(10, 1)]);
    assert_eq!(
        paid_to(&banking).await,
        [("settlement-10".to_owned(), "100-1".to_owned(), 5000)]
    );
}

#[tokio::test]
async fn a_payout_goes_to_the_account_registered_last_when_the_ids_of_two_instances_cross() {
    let banking = registered().await;
    registered_elsewhere(
        &mut banking.database.acquire().await.unwrap(),
        60,
        "100-abandoned",
        true,
    )
    .await;
    let chosen = register(&banking, "100-chosen").await;
    assert!(chosen < 60);
    let simulator = Simulator::start(&banking, None).await;

    assert_eq!(
        simulator.request(PREPARE, &asked(10)).await,
        StatusCode::ACCEPTED
    );

    assert_eq!(attempts(&banking).await, [(10, chosen)]);
    assert_eq!(
        paid_to(&banking).await,
        [("settlement-10".to_owned(), "100-chosen".to_owned(), 5000)]
    );
}

#[tokio::test]
async fn no_payout_starts_for_a_current_account_that_is_not_valid_or_is_the_company_account() {
    for (number, valid) in [("100-2", false), (COMPANY_BANK_ACCOUNT_NUMBER, true)] {
        let banking = registered().await;
        registered_elsewhere(
            &mut banking.database.acquire().await.unwrap(),
            60,
            number,
            valid,
        )
        .await;
        let simulator = Simulator::start(&banking, None).await;

        assert_eq!(
            simulator.request(PREPARE, &asked(10)).await,
            StatusCode::CONFLICT
        );

        assert_eq!(attempts(&banking).await, []);
        assert_eq!(paid_to(&banking).await, []);
        assert_eq!(simulator.asked(), 0);
    }
}

#[tokio::test]
async fn a_change_of_account_that_overlaps_two_preparations_leaves_one_attempt_for_one_account() {
    for (committed, account, number) in [(true, 60, "100-2"), (false, 1, "100-1")] {
        let banking = registered().await;
        let simulator = Simulator::start(&banking, None).await;
        let mut change = banking.database.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
            .bind("1")
            .execute(&mut *change)
            .await
            .unwrap();
        registered_elsewhere(&mut change, 60, "100-2", true).await;
        let body = asked(10);
        let prepared = async {
            tokio::join!(
                simulator.request(PREPARE, &body),
                simulator.request(PREPARE, &body)
            )
        };
        tokio::pin!(prepared);
        tokio::select! {
            answers = &mut prepared => panic!("a preparation did not wait for the change {answers:?}"),
            seen = timeout(Duration::from_secs(10), wait_for_claims(&mut change, 2)) => seen.unwrap(),
        }
        assert_eq!(attempts(&banking).await, []);
        if committed {
            change.commit().await.unwrap();
        } else {
            change.rollback().await.unwrap();
        }

        let (first, second) = timeout(Duration::from_secs(10), prepared).await.unwrap();

        assert_eq!(
            (first, second),
            (StatusCode::ACCEPTED, StatusCode::ACCEPTED)
        );
        assert_eq!(attempts(&banking).await, [(10, account)]);
        assert_eq!(
            paid_to(&banking).await,
            [("settlement-10".to_owned(), number.to_owned(), 5000)]
        );
    }
}

#[tokio::test]
async fn a_preparation_that_is_repeated_after_the_account_changed_keeps_its_attempt_and_its_account()
 {
    let banking = registered().await;
    let refusing = Simulator::beside(&banking, None, Ledger::Refuses).await;
    let mut body = asked(10);
    assert_eq!(refusing.request(PREPARE, &body).await, StatusCode::CONFLICT);
    assert_eq!(attempts(&banking).await, [(10, 1)]);
    let next = register(&banking, "100-2").await;
    assert_ne!(next, 1);
    let simulator = Simulator::start(&banking, None).await;

    for revision in [5, 6] {
        body["controlRevision"] = revision.into();
        assert_eq!(
            simulator.request(PREPARE, &body).await,
            StatusCode::ACCEPTED
        );
    }

    assert_eq!(simulator.asked(), 1);
    assert_eq!(attempts(&banking).await, [(10, 1)]);
    assert_eq!(
        paid_to(&banking).await,
        [("settlement-10".to_owned(), "100-1".to_owned(), 5000)]
    );
    assert_eq!(
        simulator.request(PREPARE, &asked(11)).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(attempts(&banking).await, [(10, 1), (11, next)]);
}
