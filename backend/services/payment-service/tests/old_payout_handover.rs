mod support;

use jaypay_business_zone::BusinessZone;
use jaypay_common::metrics::Gauge;
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::{PayoutBatches, Payouts},
    domain::{BankAccount, MembershipId, PayoutAttempt, Reason, ReasonCode},
};
use support::Payment;
use time::{Date, Month};

const SENT: i64 = 970;

fn store(service: &Payment) -> PgStore {
    PgStore::new(
        service.database.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
    )
}

async fn execute(service: &Payment, sql: &'static str, payment: i64) {
    sqlx::query(sql)
        .bind(payment)
        .execute(service.database.pool())
        .await
        .unwrap();
}

async fn refused_once_by_the_old_sender(service: &Payment, merchant: &str) -> i64 {
    let payment = service.paid(merchant, SENT).await;
    execute(
        service,
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
           payout_fee = fee, payout_quote = 1, payout_posted_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    execute(
        service,
        "WITH sent AS (INSERT INTO payout (amount, merchant_id, requested_at, request_id, \
             bank_account_number, bank_name, payout_status) \
           SELECT payout_owed, franchise_id, now(), 'settlement-' || payment_id, '100-1', 'jaybank', 'REFUSED' \
           FROM payment WHERE payment_id = $1 RETURNING payout_id) \
         INSERT INTO payout_payment (payout_id, payment_id, attempt) SELECT payout_id, $1, 1 FROM sent",
        payment,
    )
    .await;
    payment
}

const ASKED: &str = "INSERT INTO old_payout_handover \
       (payment_id, run_id, sent, attempts, staff, reason_code, reason) \
     SELECT payment_id, gen_random_uuid(), payout_owed, ARRAY['settlement-' || payment_id], \
            'operator-kim', 'CUTOVER', 'Every attempt was proved not sent' \
     FROM payment WHERE payment_id = $1";

async fn started_amount_due(service: &Payment, merchant: &str) -> Option<i64> {
    let day = Date::from_calendar_date(2027, Month::January, 18).unwrap();
    let zone = BusinessZone::named("Asia/Tokyo").unwrap();
    store(service)
        .merchants_due(day, &zone)
        .await
        .unwrap()
        .into_iter()
        .find(|due| due.merchant.as_str() == merchant)
        .map(|due| due.started_amount)
}

#[tokio::test]
async fn a_payout_with_attempts_goes_into_a_batch_only_once_the_ledger_took_its_handover() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(
        &service,
        "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
        payment,
    )
    .await;
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    execute(&service, ASKED, payment).await;
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    execute(
        &service,
        "UPDATE old_payout_handover SET handed_over_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    assert_eq!(started_amount_due(&service, &merchant).await, Some(SENT));
}

#[tokio::test]
async fn the_old_sender_makes_no_new_attempt_for_a_payout_whose_handover_was_asked() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let free = refused_once_by_the_old_sender(&service, &merchant).await;
    let asked = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(&service, ASKED, asked).await;
    let store = store(&service);
    let second = |payment_id| PayoutAttempt {
        payment_id,
        attempt: 2,
        account: BankAccount {
            bank_name: "jaybank".to_owned(),
            account_number: "100-2".to_owned(),
        },
    };
    let merchant = MembershipId::parse(&merchant).unwrap();

    let (_, _, claimed) = store.attempt(&second(free), &merchant, SENT).await.unwrap();
    assert!(claimed);
    let (last, _, claimed) = store
        .attempt(&second(asked), &merchant, SENT)
        .await
        .unwrap();
    assert!(!claimed);
    assert_eq!(last.attempt, 1);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_payment WHERE attempt = 2")
            .await,
        1
    );
}

#[tokio::test]
async fn the_staff_start_no_new_attempt_for_a_payout_whose_handover_was_asked() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let free = refused_once_by_the_old_sender(&service, &merchant).await;
    let asked = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(&service, ASKED, asked).await;
    let store = store(&service);
    let reason = Reason {
        code: ReasonCode::Other,
        note: "The account was corrected".to_owned(),
        reference: None,
        staff: "operator-kim".to_owned(),
    };
    let refused = |payment: i64| {
        let pool = service.database.pool().clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT payout_id FROM payout_payment WHERE payment_id = $1 AND attempt = 1",
            )
            .bind(payment)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let started = store
        .note_new_attempt(refused(free).await, &reason)
        .await
        .unwrap();
    assert!(started.is_some());
    let started = store
        .note_new_attempt(refused(asked).await, &reason)
        .await
        .unwrap();
    assert!(started.is_none());
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_payment WHERE attempt = 2")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_attempt_of_the_staff_that_waited_for_the_handover_to_be_asked_is_not_started() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    let payout: i64 =
        sqlx::query_scalar("SELECT payout_id FROM payout_payment WHERE payment_id = $1")
            .bind(payment)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    let mut asking = service.database.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
        .bind(payment)
        .execute(&mut *asking)
        .await
        .unwrap();
    let store = store(&service);
    let started = tokio::spawn(async move {
        let reason = Reason {
            code: ReasonCode::Other,
            note: "The account was corrected".to_owned(),
            reference: None,
            staff: "operator-kim".to_owned(),
        };
        store.note_new_attempt(payout, &reason).await.unwrap()
    });
    while service
        .count(
            "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
             AND query LIKE '%FROM payment WHERE payment_id = $1 FOR UPDATE%' \
             AND pid <> pg_backend_pid()",
        )
        .await
        == 0
    {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    sqlx::query(ASKED)
        .bind(payment)
        .execute(&mut *asking)
        .await
        .unwrap();
    asking.commit().await.unwrap();

    assert!(started.await.unwrap().is_none());
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_payment WHERE attempt = 2")
            .await,
        0
    );
}
