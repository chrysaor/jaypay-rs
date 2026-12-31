mod support;

use payment_service::{Policy, adapter::first_payout_accounts::FirstPayoutAccounts};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres, admission_of, business_number};

type Kept = (String, Option<String>, Option<String>, i64);

async fn designating() -> Payment {
    let mut policy = Policy::default();
    policy.payouts.designate_first_accounts = true;
    Payment::start_with(Postgres::start().await, policy).await
}

async fn run(service: &Payment, job: &FirstPayoutAccounts) -> bool {
    sqlx::query(
        "INSERT INTO scheduled_job_run (job_name, slot_start, started_by) \
         VALUES ('designate-first-payout-accounts', clock_timestamp(), 'TIMER')",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    job.turn().await.unwrap()
}

async fn kept(service: &Payment) -> Vec<Kept> {
    sqlx::query_as(
        "SELECT source, outcome, last_answer, asked_times FROM first_payout_account \
         ORDER BY merchant_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

fn asked(service: &Payment) -> Vec<(String, Value)> {
    service
        .jaypay
        .with(|ledger| ledger.designations_asked.clone())
}

fn answers(service: &Payment, status: u16, answer: Value) {
    service
        .jaypay
        .with(|ledger| ledger.designation_answers.push_back((status, answer)));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admission_notes_the_account_it_checked_and_a_run_hands_it_over_once() {
    let service = designating().await;
    let job = service.first_payout_accounts("one");
    let merchant = service.merchant().await;
    let (again, _) = service.admit(&merchant, admission_of(&merchant)).await;
    assert_eq!(again, StatusCode::OK);
    assert_eq!(
        kept(&service).await,
        [("ADMISSION".to_owned(), None, None, 0)]
    );

    assert!(run(&service, &job).await);
    assert!(run(&service, &job).await);

    assert_eq!(
        asked(&service),
        [(
            merchant.clone(),
            json!({
                "accountRegistration": "1",
                "holderBusinessNumber": business_number(merchant.parse().unwrap()),
                "source": "ADMISSION",
            })
        )]
    );
    assert_eq!(
        kept(&service).await,
        [(
            "ADMISSION".to_owned(),
            Some("DESIGNATED".to_owned()),
            None,
            1
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn while_it_is_switched_off_an_admission_notes_nothing() {
    let service = Payment::start().await;

    service.merchant().await;

    assert_eq!(kept(&service).await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_settles_nothing_is_asked_again_and_holds_no_other_merchant_up() {
    let service = designating().await;
    let job = service.first_payout_accounts("one");
    let first = service.merchant().await;
    let second = service.merchant().await;
    let unsure = [
        (
            503,
            json!({ "error": "BANK_ACCOUNT_NOT_CONFIRMED" }),
            "HTTP_503",
        ),
        (
            404,
            json!({ "status": 404, "error": "Not Found" }),
            "HTTP_404",
        ),
        (
            403,
            json!({ "error": "PAYOUT_ACCOUNT_CALLER_NOT_ALLOWED" }),
            "HTTP_403",
        ),
        (
            200,
            json!({ "merchantId": second, "revision": 1 }),
            "UNREADABLE_ANSWER",
        ),
    ];
    for (turn, (status, answer, said)) in (1..).zip(unsure) {
        answers(&service, status, answer);
        run(&service, &job).await;
        let kept = kept(&service).await;
        assert_eq!(
            kept[0],
            ("ADMISSION".to_owned(), None, Some(said.to_owned()), turn)
        );
        assert_eq!(kept[1].1.as_deref(), Some("DESIGNATED"));
    }

    run(&service, &job).await;

    assert_eq!(kept(&service).await[0].1.as_deref(), Some("DESIGNATED"));
    let of_the_second = asked(&service)
        .into_iter()
        .filter(|(merchant, _)| merchant == &second)
        .count();
    assert_eq!(of_the_second, 1);
    assert_ne!(first, second);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_account_asked_before_the_old_sender_is_closed_waits_and_is_designated_after() {
    let service = designating().await;
    let job = service.first_payout_accounts("one");
    service.merchant().await;
    for turn in 1..=2 {
        answers(
            &service,
            409,
            json!({ "error": "OLD_PAYOUT_SENDER_NOT_CLOSED" }),
        );
        run(&service, &job).await;
        assert_eq!(
            kept(&service).await,
            [(
                "ADMISSION".to_owned(),
                None,
                Some("HTTP_409".to_owned()),
                turn
            )]
        );
    }

    run(&service, &job).await;

    assert_eq!(
        kept(&service).await,
        [(
            "ADMISSION".to_owned(),
            Some("DESIGNATED".to_owned()),
            None,
            3
        )]
    );
    assert_eq!(asked(&service).len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_account_stays_refused_when_the_funding_account_changes() {
    let service = designating().await;
    let job = service.first_payout_accounts("one");
    let merchant = service.merchant().await;
    answers(&service, 409, json!({ "error": "BANK_NAME_NOT_LISTED" }));
    run(&service, &job).await;

    service
        .jaypay
        .registers_account(&merchant, "KB bank", "999-1");
    run(&service, &job).await;

    assert_eq!(asked(&service).len(), 1);
    assert_eq!(
        kept(&service).await,
        [(
            "ADMISSION".to_owned(),
            Some("REFUSED".to_owned()),
            Some("BANK_NAME_NOT_LISTED".to_owned()),
            1
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_share_one_run_and_ask_once() {
    let service = designating().await;
    let (one, other) = (
        service.first_payout_accounts("one"),
        service.first_payout_accounts("other"),
    );
    for _ in 0..3 {
        service.merchant().await;
    }

    let (first, second) = tokio::join!(run(&service, &one), async { other.turn().await.unwrap() });

    assert!(first || second);
    while other.turn().await.unwrap() {}
    assert_eq!(asked(&service).len(), 3);
}
