mod support;

use payment_service::Policy;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres, business_number};

type Kept = (Option<String>, Option<String>, bool);

async fn designating() -> Payment {
    let mut policy = Policy::default();
    policy.payouts.designate_first_accounts = true;
    Payment::start_with(Postgres::start().await, policy).await
}

async fn refused_as(service: &Payment, merchant: &str, reason: &str) {
    let changed = sqlx::query(
        "UPDATE first_payout_account SET outcome = 'REFUSED', last_answer = $2, \
           concluded_at = clock_timestamp(), asked_at = clock_timestamp(), asked_times = 1 \
         WHERE merchant_id = $1 AND outcome IS NULL",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .bind(reason)
    .execute(service.database.pool())
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
}

async fn refused_merchant(service: &Payment) -> String {
    let merchant = service.merchant().await;
    refused_as(service, &merchant, "BANK_NAME_NOT_LISTED").await;
    merchant
}

fn naming(service: &Payment, merchant: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .put(format!(
            "{}/merchants/{merchant}/payout-account",
            service.service
        ))
        .header("x-jaypay-customer-site", "1")
        .header("x-jaypay-service-proof", "PROVEN")
}

fn account(number: &str) -> Value {
    json!({ "bankCode": "088", "bankAccountNumber": number })
}

async fn name(service: &Payment, merchant: &str, number: &str) -> (StatusCode, Value) {
    service
        .send_once(
            naming(service, merchant)
                .header("x-jaypay-member-id", merchant)
                .json(&account(number)),
        )
        .await
}

fn designated(merchant: &str, last_four: &str) -> Value {
    json!({
        "merchantId": merchant, "accountId": "5", "revision": 1,
        "bankCode": "088", "bankName": "Shinhan Bank",
        "bankAccountNumber": format!("****{last_four}"), "source": "MERCHANT",
        "designatedAt": "2027-01-04T01:00:00Z", "eligibleAt": "2027-01-06T00:00:00Z",
    })
}

fn banking_answers(service: &Payment, status: u16, answer: Value) {
    service
        .jaypay
        .with(|ledger| ledger.designation_answers.push_back((status, answer)));
}

fn asked(service: &Payment) -> Vec<(String, Value)> {
    service
        .jaypay
        .with(|ledger| ledger.designations_asked.clone())
}

async fn kept(service: &Payment, merchant: &str) -> Option<Kept> {
    sqlx::query_as(
        "SELECT outcome, last_answer, merchant_named_at IS NOT NULL FROM first_payout_account \
         WHERE merchant_id = $1",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .fetch_optional(service.database.pool())
    .await
    .unwrap()
}

async fn shown(service: &Payment, merchant: &str) -> Value {
    let (status, answer) = service
        .send_once(
            service
                .client()
                .get(format!("{}/merchants/{merchant}", service.service))
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", merchant),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_names_its_first_account_only_after_its_row_was_refused() {
    let service = designating().await;
    let waiting = service.merchant().await;
    let designated_by_the_run = service.merchant().await;
    sqlx::query(
        "UPDATE first_payout_account SET outcome = 'DESIGNATED', concluded_at = now() \
         WHERE merchant_id = $1",
    )
    .bind(designated_by_the_run.parse::<i64>().unwrap())
    .execute(service.database.pool())
    .await
    .unwrap();
    let refused = refused_merchant(&service).await;
    let without_a_row = service.merchant().await;
    sqlx::query("DELETE FROM first_payout_account WHERE merchant_id = $1")
        .bind(without_a_row.parse::<i64>().unwrap())
        .execute(service.database.pool())
        .await
        .unwrap();

    for (merchant, error) in [
        (&waiting, "PAYOUT_ACCOUNT_BEING_DESIGNATED"),
        (&without_a_row, "PAYOUT_ACCOUNT_BEING_DESIGNATED"),
        (&designated_by_the_run, "PAYOUT_ACCOUNT_ALREADY_DESIGNATED"),
    ] {
        let (status, answer) = name(&service, merchant, "110-222-333444").await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::CONFLICT, Some(error)),
            "{answer}"
        );
    }
    assert_eq!(asked(&service), []);

    banking_answers(&service, 200, designated(&refused, "3444"));
    let (status, answer) = name(&service, &refused, "110-222-333444").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, designated(&refused, "3444"));
    assert_eq!(
        asked(&service),
        [(
            refused.clone(),
            json!({
                "bankCode": "088",
                "bankAccountNumber": "110-222-333444",
                "holderBusinessNumber": business_number(refused.parse().unwrap()),
                "source": "MERCHANT",
            })
        )]
    );
    assert_eq!(
        kept(&service, &refused).await,
        Some((
            Some("DESIGNATED".to_owned()),
            Some("BANK_NAME_NOT_LISTED".to_owned()),
            true
        ))
    );
    assert_eq!(
        shown(&service, &refused).await["payoutAccount"],
        json!({ "state": "DESIGNATED" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn staff_a_service_a_missing_member_and_two_members_are_refused_before_banking_is_asked() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    let another = refused_merchant(&service).await;
    let put = || {
        reqwest::Client::new()
            .put(format!(
                "{}/merchants/{merchant}/payout-account",
                service.service
            ))
            .json(&account("110-222-333444"))
    };
    let only_its_merchant = "PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT";
    let refused = [
        (
            put()
                .header("x-jaypay-staff", "kim")
                .header("x-jaypay-staff-roles", "settlement-admin")
                .header("x-jaypay-service-proof", "PROVEN"),
            only_its_merchant,
        ),
        (
            put()
                .header("x-jaypay-service", "settlement-service")
                .header("x-jaypay-service-proof", "PROVEN"),
            only_its_merchant,
        ),
        (put(), only_its_merchant),
        (
            put()
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", &merchant),
            only_its_merchant,
        ),
        (
            put()
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", &merchant)
                .header("x-jaypay-staff", "kim")
                .header("x-jaypay-service-proof", "PROVEN"),
            only_its_merchant,
        ),
        (
            put()
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-service-proof", "PROVEN"),
            "NOT_YOUR_MEMBERSHIP",
        ),
        (
            put()
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", &another)
                .header("x-jaypay-service-proof", "PROVEN"),
            "NOT_YOUR_MEMBERSHIP",
        ),
        (
            put()
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", &merchant)
                .header("x-jaypay-member-id", &another)
                .header("x-jaypay-service-proof", "PROVEN"),
            "NOT_YOUR_MEMBERSHIP",
        ),
    ];

    for (request, error) in refused {
        let (status, answer) = service.send_once(request).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::FORBIDDEN, Some(error)),
            "{answer}"
        );
    }

    assert_eq!(asked(&service), []);
    assert_eq!(
        kept(&service, &merchant).await.unwrap().0.as_deref(),
        Some("REFUSED")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_was_never_admitted_names_no_first_account() {
    let service = designating().await;
    let member = service.jaypay.corporate_member();
    sqlx::query(
        "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
         VALUES ($1, 250, 'ACTIVE')",
    )
    .bind(member.parse::<i64>().unwrap())
    .execute(service.database.pool())
    .await
    .unwrap();
    let stranger = service.jaypay.corporate_member();

    for member in [&member, &stranger] {
        let (status, answer) = name(&service, member, "110-222-333444").await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::NOT_FOUND, Some("MERCHANT_NOT_FOUND")),
            "{answer}"
        );
    }
    assert_eq!(asked(&service), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_that_is_not_written_as_one_is_refused_before_banking_is_asked() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;

    for body in [
        json!({ "bankAccountNumber": "110-222-333444" }),
        json!({ "bankCode": "088" }),
        json!({ "bankCode": "88", "bankAccountNumber": "110-222-333444" }),
        json!({ "bankCode": "088", "bankAccountNumber": "no digit" }),
        json!({ "bankCode": "088", "bankAccountNumber": "1".repeat(65) }),
        json!({ "bankCode": 88, "bankAccountNumber": "110-222-333444" }),
    ] {
        let (status, answer) = service
            .send_once(
                naming(&service, &merchant)
                    .header("x-jaypay-member-id", &merchant)
                    .json(&body),
            )
            .await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some("INVALID_PAYOUT_ACCOUNT")),
            "{body}"
        );
    }
    assert_eq!(asked(&service), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merchant_reads_why_no_payout_account_was_designated() {
    let service = designating().await;
    let waiting = service.merchant().await;
    let refused = service.merchant().await;
    refused_as(&service, &refused, "BANK_ACCOUNT_HOLDER_MISMATCH").await;

    assert_eq!(
        shown(&service, &waiting).await["payoutAccount"],
        json!({ "state": "WAITING" })
    );
    assert_eq!(
        shown(&service, &refused).await["payoutAccount"],
        json!({ "state": "REFUSED", "reason": "BANK_ACCOUNT_HOLDER_MISMATCH" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_without_a_row_is_shown_as_before() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;

    let answer = shown(&service, &merchant).await;

    assert!(answer.get("payoutAccount").is_none(), "{answer}");
    assert_eq!(answer["merchantId"], merchant);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_lost_after_banking_kept_the_account_ends_the_same_when_sent_again() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    banking_answers(&service, 200, json!("the answer was cut"));

    let (lost, answer) = name(&service, &merchant, "110-222-333444").await;

    assert_eq!(
        (lost, answer["error"].as_str()),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Some("PAYOUT_ACCOUNT_NOT_ANSWERED")
        ),
        "{answer}"
    );
    assert_eq!(
        kept(&service, &merchant).await.unwrap().0.as_deref(),
        Some("REFUSED")
    );
    assert_eq!(
        shown(&service, &merchant).await["payoutAccount"]["state"],
        "REFUSED"
    );

    banking_answers(&service, 200, designated(&merchant, "3444"));
    let (first, kept_first) = name(&service, &merchant, "110-222-333444").await;
    banking_answers(&service, 200, designated(&merchant, "3444"));
    let (second, kept_again) = name(&service, &merchant, "110-222-333444").await;

    assert_eq!((first, second), (StatusCode::OK, StatusCode::OK));
    assert_eq!(kept_first, kept_again);
    assert_eq!(asked(&service).len(), 3);
    assert_eq!(
        kept(&service, &merchant).await,
        Some((
            Some("DESIGNATED".to_owned()),
            Some("BANK_NAME_NOT_LISTED".to_owned()),
            true
        ))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_that_already_has_another_account_is_told_so_and_is_shown_as_designated() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    banking_answers(
        &service,
        409,
        json!({
            "error": "PAYOUT_ACCOUNT_CHANGED",
            "message": "The payout account is not the one this request saw, so nothing changed. Read it again and send expectedRevision with its revision.",
            "payoutAccount": designated(&merchant, "3444"),
        }),
    );

    let (status, answer) = name(&service, &merchant, "110-999-000111").await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "PAYOUT_ACCOUNT_ALREADY_DESIGNATED");
    assert_eq!(answer["payoutAccount"], designated(&merchant, "3444"));
    assert!(
        !answer["message"]
            .as_str()
            .unwrap()
            .contains("expectedRevision")
    );
    assert_eq!(
        shown(&service, &merchant).await["payoutAccount"],
        json!({ "state": "DESIGNATED" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_first_accounts_named_at_once_end_as_one_kept_and_one_told_of_it() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    banking_answers(&service, 200, designated(&merchant, "3444"));
    banking_answers(
        &service,
        409,
        json!({ "error": "PAYOUT_ACCOUNT_CHANGED", "payoutAccount": designated(&merchant, "3444") }),
    );

    let (one, other) = tokio::join!(
        name(&service, &merchant, "110-222-333444"),
        name(&service, &merchant, "110-999-000111"),
    );

    let mut ended = [one.0, other.0];
    ended.sort();
    assert_eq!(ended, [StatusCode::OK, StatusCode::CONFLICT]);
    for (status, answer) in [one, other] {
        if status == StatusCode::CONFLICT {
            assert_eq!(answer["error"], "PAYOUT_ACCOUNT_ALREADY_DESIGNATED");
            assert_eq!(answer["payoutAccount"], designated(&merchant, "3444"));
        } else {
            assert_eq!(answer, designated(&merchant, "3444"));
        }
    }
    assert_eq!(
        kept(&service, &merchant).await,
        Some((
            Some("DESIGNATED".to_owned()),
            Some("BANK_NAME_NOT_LISTED".to_owned()),
            true
        ))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_banking_refuses_is_told_to_the_merchant_in_its_own_words_and_the_row_stays_refused() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    let told = [
        (
            409,
            json!({ "error": "OLD_PAYOUT_SENDER_NOT_CLOSED", "message": "The old sender of payouts is not closed." }),
            StatusCode::CONFLICT,
            "PAYOUT_ACCOUNTS_NOT_OPEN",
        ),
        (
            400,
            json!({ "error": "BANK_ACCOUNT_HOLDER_MISMATCH" }),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_HOLDER_MISMATCH",
        ),
        (
            400,
            json!({ "error": "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK" }),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK",
        ),
        (
            400,
            json!({ "error": "BANK_ACCOUNT_SUSPENDED" }),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_SUSPENDED",
        ),
        (
            400,
            json!({ "error": "INVALID_BANK_ACCOUNT" }),
            StatusCode::BAD_REQUEST,
            "INVALID_BANK_ACCOUNT",
        ),
        (
            400,
            json!({ "error": "INVALID_PAYOUT_ACCOUNT" }),
            StatusCode::BAD_REQUEST,
            "INVALID_PAYOUT_ACCOUNT",
        ),
        (
            503,
            json!({ "error": "BANK_ACCOUNT_NOT_CONFIRMED" }),
            StatusCode::SERVICE_UNAVAILABLE,
            "BANK_ACCOUNT_NOT_CONFIRMED",
        ),
        (
            503,
            json!({ "error": "BANK_HOLIDAYS_NOT_LISTED" }),
            StatusCode::SERVICE_UNAVAILABLE,
            "PAYOUT_ACCOUNT_NOT_ANSWERED",
        ),
        (
            403,
            json!({ "error": "PAYOUT_ACCOUNT_CALLER_NOT_ALLOWED" }),
            StatusCode::SERVICE_UNAVAILABLE,
            "PAYOUT_ACCOUNT_NOT_ANSWERED",
        ),
        (
            200,
            json!({ "merchantId": "1", "revision": 1 }),
            StatusCode::SERVICE_UNAVAILABLE,
            "PAYOUT_ACCOUNT_NOT_ANSWERED",
        ),
    ];

    for (status, body, answered, error) in told {
        banking_answers(&service, status, body);
        let (status, answer) = name(&service, &merchant, "110-222-333444").await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (answered, Some(error)),
            "{answer}"
        );
        let message = answer["message"].as_str().unwrap().to_lowercase();
        assert!(!message.contains("old sender"), "{message}");
        assert!(!message.contains("expectedrevision"), "{message}");
    }

    assert_eq!(
        kept(&service, &merchant).await,
        Some((
            Some("REFUSED".to_owned()),
            Some("BANK_NAME_NOT_LISTED".to_owned()),
            false
        ))
    );
}

async fn run(service: &Payment) {
    let job = service.first_payout_accounts("one");
    sqlx::query(
        "INSERT INTO scheduled_job_run (job_name, slot_start, started_by) \
         VALUES ('designate-first-payout-accounts', clock_timestamp(), 'TIMER')",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    assert!(job.turn().await.unwrap());
}

async fn asks_open(service: &Payment, merchant: &str) -> (i64, bool) {
    sqlx::query_as(
        "SELECT merchant_asks_open, merchant_asked_at IS NOT NULL FROM first_payout_account \
         WHERE merchant_id = $1",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

fn banking_reads(service: &Payment, merchant: &str, status: u16, answer: Value) {
    service.jaypay.with(|ledger| {
        ledger
            .payout_account_answers
            .insert(merchant.to_owned(), (status, answer))
    });
}

fn banking_has_none(service: &Payment, merchant: &str) {
    banking_reads(
        service,
        merchant,
        404,
        json!({ "error": "PAYOUT_ACCOUNT_NOT_DESIGNATED" }),
    );
}

fn read_at_banking(service: &Payment) -> Vec<String> {
    service
        .jaypay
        .with(|ledger| ledger.payout_accounts_read.clone())
}

async fn lost(service: &Payment, merchant: &str) {
    banking_answers(service, 200, json!("the answer was cut"));
    let (status, answer) = name(service, merchant, "110-222-333444").await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Some("PAYOUT_ACCOUNT_NOT_ANSWERED")
        ),
        "{answer}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_banking_kept_while_its_answer_was_lost_is_ended_by_the_next_run_that_only_reads()
 {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    let untouched = refused_merchant(&service).await;

    lost(&service, &merchant).await;

    assert_eq!(asks_open(&service, &merchant).await, (1, true));
    assert_eq!(asks_open(&service, &untouched).await, (0, false));
    assert_eq!(
        shown(&service, &merchant).await["payoutAccount"]["state"],
        "REFUSED"
    );

    banking_reads(&service, &merchant, 200, designated(&merchant, "3444"));
    run(&service).await;

    assert_eq!(
        kept(&service, &merchant).await,
        Some((
            Some("DESIGNATED".to_owned()),
            Some("BANK_NAME_NOT_LISTED".to_owned()),
            true
        ))
    );
    assert_eq!(asks_open(&service, &merchant).await.0, 0);
    assert_eq!(
        shown(&service, &merchant).await["payoutAccount"],
        json!({ "state": "DESIGNATED" })
    );
    assert_eq!(asked(&service).len(), 1);
    assert_eq!(read_at_banking(&service), std::slice::from_ref(&merchant));
    assert_eq!(
        kept(&service, &untouched).await.unwrap().0.as_deref(),
        Some("REFUSED")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_banking_commits_late_is_found_by_a_later_run_because_the_mark_stays() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    lost(&service, &merchant).await;
    banking_has_none(&service, &merchant);

    run(&service).await;
    run(&service).await;

    assert_eq!(
        kept(&service, &merchant).await.unwrap().0.as_deref(),
        Some("REFUSED")
    );
    assert_eq!(asks_open(&service, &merchant).await, (1, true));
    assert_eq!(read_at_banking(&service).len(), 2);

    banking_reads(&service, &merchant, 200, designated(&merchant, "3444"));
    run(&service).await;

    assert_eq!(
        kept(&service, &merchant).await.unwrap().0.as_deref(),
        Some("DESIGNATED")
    );
    assert_eq!(asked(&service).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_banking_does_not_answer_or_answers_for_another_merchant_ends_no_row() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    lost(&service, &merchant).await;

    for (status, answer) in [
        (503, json!({ "error": "INTERNAL_SERVER_ERROR" })),
        (404, json!({ "status": 404, "error": "Not Found" })),
        (200, json!({ "merchantId": "1", "revision": 1 })),
        (200, json!({ "merchantId": merchant, "revision": 0 })),
        (200, json!("cut")),
    ] {
        banking_reads(&service, &merchant, status, answer);
        run(&service).await;
        assert_eq!(
            kept(&service, &merchant).await.unwrap().0.as_deref(),
            Some("REFUSED")
        );
        assert_eq!(asks_open(&service, &merchant).await, (1, true));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_that_is_certain_takes_its_own_mark_away_and_no_run_reads_for_it() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;

    for (status, answer) in [
        (400, json!({ "error": "BANK_ACCOUNT_HOLDER_MISMATCH" })),
        (409, json!({ "error": "OLD_PAYOUT_SENDER_NOT_CLOSED" })),
        (503, json!({ "error": "BANK_ACCOUNT_NOT_CONFIRMED" })),
    ] {
        banking_answers(&service, status, answer);
        name(&service, &merchant, "110-222-333444").await;
        assert_eq!(asks_open(&service, &merchant).await, (0, true));
    }
    run(&service).await;

    assert_eq!(read_at_banking(&service), Vec::<String>::new());

    for (status, answer) in [
        (503, json!({ "error": "BANK_HOLIDAYS_NOT_LISTED" })),
        (500, json!({ "error": "INTERNAL_SERVER_ERROR" })),
    ] {
        banking_answers(&service, status, answer);
        name(&service, &merchant, "110-222-333444").await;
    }
    assert_eq!(asks_open(&service, &merchant).await, (2, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_refusal_of_one_request_leaves_the_mark_of_another_whose_answer_was_lost() {
    let service = designating().await;
    let lost_first = refused_merchant(&service).await;
    let refused_first = refused_merchant(&service).await;
    let at_once = refused_merchant(&service).await;

    lost(&service, &lost_first).await;
    banking_answers(&service, 400, json!({ "error": "BANK_ACCOUNT_SUSPENDED" }));
    name(&service, &lost_first, "110-999-000111").await;

    banking_answers(&service, 400, json!({ "error": "BANK_ACCOUNT_SUSPENDED" }));
    name(&service, &refused_first, "110-999-000111").await;
    lost(&service, &refused_first).await;

    banking_answers(&service, 200, json!("the answer was cut"));
    banking_answers(&service, 400, json!({ "error": "BANK_ACCOUNT_SUSPENDED" }));
    tokio::join!(
        name(&service, &at_once, "110-222-333444"),
        name(&service, &at_once, "110-999-000111"),
    );

    for merchant in [&lost_first, &refused_first, &at_once] {
        assert_eq!(asks_open(&service, merchant).await, (1, true));
        banking_reads(&service, merchant, 200, designated(merchant, "3444"));
    }
    run(&service).await;

    for merchant in [&lost_first, &refused_first, &at_once] {
        assert_eq!(
            kept(&service, merchant).await,
            Some((
                Some("DESIGNATED".to_owned()),
                Some("BANK_NAME_NOT_LISTED".to_owned()),
                true
            ))
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_ends_the_row_leaves_no_mark_and_one_sent_after_it_adds_none() {
    let service = designating().await;
    let merchant = refused_merchant(&service).await;
    lost(&service, &merchant).await;
    banking_answers(&service, 200, designated(&merchant, "3444"));

    let (status, _) = name(&service, &merchant, "110-222-333444").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(asks_open(&service, &merchant).await.0, 0);

    lost(&service, &merchant).await;

    assert_eq!(asks_open(&service, &merchant).await.0, 0);
    run(&service).await;
    assert_eq!(read_at_banking(&service), Vec::<String>::new());
}
