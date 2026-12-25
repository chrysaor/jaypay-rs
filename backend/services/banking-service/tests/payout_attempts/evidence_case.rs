use super::support::{COMPANY_BANK_ACCOUNT_NUMBER as COMPANY, COMPANY_BANK_NAME};
use super::{Attempt, Banking, Outcome, new_request_id, observe, payment, record, registered};
use crate::support::bank_evidence::{MovementEvidence, inspect_movement, open_evidence_case};
use banking_service::{
    adapter::bank::PretendBank,
    application::{Bank, BankAnswer},
    domain::{BankLookup, BankTransfer},
};
use jaypay_common::database::Database;
use time::{Duration, OffsetDateTime};

pub(super) async fn landed(banking: &Banking, attempt: &Attempt<'_>) {
    let bank = PretendBank::new(banking.database.clone(), crate::support::business_zone());
    let transfer = BankTransfer {
        request_id: attempt.attempt_key.to_owned(),
        from_bank_name: Some(COMPANY_BANK_NAME.into()),
        from_bank_account_number: Some(COMPANY.into()),
        to_bank_name: Some("KB".into()),
        to_bank_account_number: Some("100-1".into()),
        amount: attempt.amount,
    };
    assert_eq!(bank.send(&transfer).await, BankAnswer::Accepted);
}

#[tokio::test]
async fn an_earlier_missing_reply_does_not_contradict_a_later_transfer() {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    assert!(
        observe(db, &attempt, Some(&BankLookup::NeverReceived))
            .await
            .unwrap()
    );
    landed(&banking, &attempt).await;
    assert!(matches!(
        inspect_movement(db, &attempt, COMPANY).await.unwrap(),
        MovementEvidence::Absent
    ));
    assert!(
        !open_evidence_case(db, &attempt, COMPANY, &new_request_id(), deadline())
            .await
            .unwrap()
    );
    let answer = PretendBank::new(db.clone(), crate::support::business_zone())
        .inquire(&key)
        .await
        .unwrap();
    assert!(observe(db, &attempt, Some(&answer)).await.unwrap());
    assert!(matches!(
        inspect_movement(db, &attempt, COMPANY).await.unwrap(),
        MovementEvidence::Proven(_)
    ));
}

#[tokio::test]
async fn a_wrong_company_argument_does_not_contradict_a_proven_transfer() {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    landed(&banking, &attempt).await;
    let answer = PretendBank::new(db.clone(), crate::support::business_zone())
        .inquire(&key)
        .await
        .unwrap();
    assert!(observe(db, &attempt, Some(&answer)).await.unwrap());
    assert!(matches!(
        inspect_movement(db, &attempt, COMPANY).await.unwrap(),
        MovementEvidence::Proven(_)
    ));
    assert!(matches!(
        inspect_movement(db, &attempt, &new_request_id())
            .await
            .unwrap(),
        MovementEvidence::Absent
    ));
    for company in [COMPANY, "wrong-company"] {
        assert!(
            !open_evidence_case(db, &attempt, company, &new_request_id(), deadline())
                .await
                .unwrap()
        );
    }
    assert!(cases(db).await.is_empty());
}

fn deadline() -> OffsetDateTime {
    OffsetDateTime::now_utc().replace_nanosecond(0).unwrap() + Duration::hours(1)
}

async fn cases(db: &Database) -> Vec<(String, String, String, OffsetDateTime, OffsetDateTime)> {
    sqlx::query_as(
        "SELECT attempt_key,initial_reason,assignee,review_at,opened_at FROM payout_evidence_case",
    )
    .fetch_all(db.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn only_the_first_assignment_and_deadline_survive_a_retry() {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    let first = new_request_id();
    let second = new_request_id();
    let due = deadline();
    let later = due + Duration::hours(1);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    assert!(
        !open_evidence_case(db, &attempt, COMPANY, &first, due)
            .await
            .unwrap()
    );
    landed(&banking, &attempt).await;
    assert!(
        observe(db, &attempt, Some(&BankLookup::Cancelled))
            .await
            .unwrap()
    );
    let changed = Attempt {
        amount: attempt.amount + 1,
        ..payment(&key)
    };
    assert!(
        !open_evidence_case(db, &changed, COMPANY, &first, due)
            .await
            .unwrap()
    );
    assert!(
        !open_evidence_case(db, &attempt, COMPANY, "   ", due)
            .await
            .unwrap()
    );
    assert!(
        !open_evidence_case(db, &attempt, COMPANY, &first, OffsetDateTime::UNIX_EPOCH)
            .await
            .unwrap()
    );
    assert!(cases(db).await.is_empty());
    sqlx::raw_sql(
        "CREATE FUNCTION fail_case() RETURNS trigger LANGUAGE plpgsql AS $body$
         BEGIN RAISE EXCEPTION 'case commit failed'; END; $body$;
         CREATE CONSTRAINT TRIGGER fail_case AFTER INSERT ON payout_evidence_case
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_case()",
    )
    .execute(db.pool())
    .await
    .unwrap();
    let error = open_evidence_case(db, &attempt, COMPANY, &first, due)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().message(),
        "case commit failed"
    );
    sqlx::query("DROP TRIGGER fail_case ON payout_evidence_case")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(cases(db).await.is_empty());
    let peer = banking.postgres.database().await;
    let (a, b) = tokio::join!(
        open_evidence_case(db, &attempt, COMPANY, &first, due),
        open_evidence_case(&peer, &attempt, COMPANY, &second, later)
    );
    let won = a.unwrap();
    assert_ne!(won, b.unwrap());
    let restarted = banking.postgres.database().await;
    let before = cases(&restarted).await;
    assert_eq!(before.len(), 1);
    let (stored, reason, owner, review, opened) = &before[0];
    assert_eq!(stored, &key);
    assert_eq!(reason, "CONTRADICTORY");
    assert_eq!(
        (owner, *review),
        if won { (&first, due) } else { (&second, later) }
    );
    assert!(opened < review);
    assert!(
        !open_evidence_case(
            &restarted,
            &attempt,
            COMPANY,
            &new_request_id(),
            later + Duration::hours(1)
        )
        .await
        .unwrap()
    );
    assert_eq!(cases(db).await, before);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::InquireOnly);
    assert!(
        banking_service::adapter::payout_attempt::recover_with(&restarted, &attempt, async |_| Ok(
            ()
        ),)
        .await
        .unwrap()
        .is_none()
    );
    assert!(observe(&restarted, &attempt, None).await.unwrap());
    assert_eq!(cases(&restarted).await, before);
    assert!(banking.transfer_row(&key).await.is_none());
}

#[tokio::test]
async fn two_statement_movements_open_one_multiple_case() {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    landed(&banking, &attempt).await;
    sqlx::query(
        "INSERT INTO bank_statement(day,revision,account,opening_balance,closing_balance,line_count)
         VALUES (CURRENT_DATE,1,$1,$2,0,2)"
    ).bind(COMPANY).bind(2*attempt.amount).execute(db.pool()).await.unwrap();
    sqlx::query(
        "INSERT INTO bank_statement_line(day,revision,transaction_number,request_id,amount,booked_at)
         SELECT CURRENT_DATE,1,transaction_number+i,request_id,-amount,received_at
         FROM pretend_bank_received_transfer CROSS JOIN generate_series(0,1) AS i WHERE request_id=$1"
    ).bind(&key).execute(db.pool()).await.unwrap();
    assert!(
        open_evidence_case(db, &attempt, COMPANY, &new_request_id(), deadline())
            .await
            .unwrap()
    );
    let stored = cases(db).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].1, "MULTIPLE");
}

#[tokio::test]
async fn a_corrected_statement_does_not_silently_close_the_case() {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    landed(&banking, &attempt).await;
    let answer = PretendBank::new(db.clone(), crate::support::business_zone())
        .inquire(&key)
        .await
        .unwrap();
    assert!(observe(db, &attempt, Some(&answer)).await.unwrap());
    sqlx::query(
        "INSERT INTO bank_statement(day,revision,account,opening_balance,closing_balance,line_count)
         SELECT (received_at AT TIME ZONE $2)::date,1,from_account,amount,amount,0
         FROM pretend_bank_received_transfer WHERE request_id=$1"
    ).bind(&key).bind(crate::support::business_zone().name().to_owned()).execute(db.pool()).await.unwrap();
    assert!(
        open_evidence_case(db, &attempt, COMPANY, &new_request_id(), deadline())
            .await
            .unwrap()
    );
    let before = cases(db).await;
    sqlx::query(
        "INSERT INTO bank_statement(day,revision,account,opening_balance,closing_balance,line_count)
         SELECT day,2,account,opening_balance,0,1 FROM bank_statement WHERE revision=1"
    ).execute(db.pool()).await.unwrap();
    sqlx::query(
        "INSERT INTO bank_statement_line(day,revision,transaction_number,request_id,amount,booked_at)
         SELECT (received_at AT TIME ZONE $2)::date,2,transaction_number,request_id,-amount,received_at
         FROM pretend_bank_received_transfer WHERE request_id=$1"
    ).bind(&key).bind(crate::support::business_zone().name().to_owned()).execute(db.pool()).await.unwrap();
    assert!(matches!(
        inspect_movement(db, &attempt, COMPANY).await.unwrap(),
        MovementEvidence::Held(_)
    ));
    assert_eq!(cases(db).await, before);
}
