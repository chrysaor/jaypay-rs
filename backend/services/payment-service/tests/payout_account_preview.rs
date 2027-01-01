mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, business_number};

const PREVIEW: &str = "/payment/payout-accounts/preview";

async fn read(service: &Payment, query: &str) -> (StatusCode, Value) {
    service
        .send(
            service.by_staff(
                service
                    .client()
                    .get(format!("{}{PREVIEW}{query}", service.service)),
            ),
        )
        .await
}

fn says(service: &Payment, merchant: &str, outcome: &str) {
    service.jaypay.with(|ledger| {
        ledger
            .previews
            .insert(merchant.to_owned(), outcome.to_owned())
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_counts_every_admitted_merchant_by_what_banking_says_page_by_page() {
    let service = Payment::start().await;
    let one = service.merchant_left_by_a_candidate().await;
    let two = service.merchant_left_by_a_candidate().await;
    let three = service.merchant_left_by_a_candidate().await;
    let not_admitted = service.jaypay.corporate_member();
    says(&service, &two, "BANK_NAME_NOT_LISTED");

    let (status, first) = read(&service, "?size=2").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        first["counts"],
        json!({ "READY": 1, "BANK_NAME_NOT_LISTED": 1 })
    );
    assert_eq!(
        first["merchants"],
        json!([
            { "merchantId": one, "outcome": "READY", "accountRegistration": "1" },
            { "merchantId": two, "outcome": "BANK_NAME_NOT_LISTED", "accountRegistration": null },
        ])
    );
    let next = first["nextAfter"].as_str().unwrap();
    let (_, rest) = read(&service, &format!("?size=2&after={next}")).await;

    assert_eq!(rest["counts"], json!({ "READY": 1 }));
    assert_eq!(rest["merchants"][0]["merchantId"], three);
    assert_eq!(rest["nextAfter"], Value::Null);
    let asked = service.jaypay.with(|ledger| ledger.previews_asked.clone());
    assert!(asked.contains(&(
        one.clone(),
        json!({ "holderBusinessNumber": business_number(one.parse().unwrap()) })
    )));
    assert!(asked.iter().all(|(merchant, _)| merchant != &not_admitted));
    assert_eq!(
        service
            .count("SELECT count(*) FROM first_payout_account")
            .await,
        0
    );
    let designated = service
        .jaypay
        .with(|ledger| ledger.designations_asked.len());
    assert_eq!(designated, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_banking_did_not_answer_for_counts_nobody() {
    let service = Payment::start().await;
    service.merchant_left_by_a_candidate().await;
    let second = service.merchant_left_by_a_candidate().await;
    service
        .jaypay
        .with(|ledger| ledger.previews_unanswered.insert(second));

    let (status, answer) = read(&service, "").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["error"], "PAYOUT_ACCOUNT_PREVIEW_INCOMPLETE");
    assert_eq!(answer["counts"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_of_the_next_page_is_not_asked_about_and_holds_no_page_up() {
    let service = Payment::start().await;
    let first = service.merchant_left_by_a_candidate().await;
    let next = service.merchant_left_by_a_candidate().await;
    service
        .jaypay
        .with(|ledger| ledger.previews_unanswered.insert(next.clone()));

    let (status, answer) = read(&service, "?size=1").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["counts"], json!({ "READY": 1 }));
    let after = answer["nextAfter"].as_str().unwrap();
    let asked = service.jaypay.with(|ledger| ledger.previews_asked.clone());
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, first);
    let (status, _) = read(&service, &format!("?size=1&after={after}")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_staff_read_the_preview() {
    let service = Payment::start().await;
    let merchant = service.merchant_left_by_a_candidate().await;
    let url = format!("{}{PREVIEW}", service.service);
    let plain = reqwest::Client::new();

    for request in [
        plain.get(&url),
        plain
            .get(&url)
            .header("x-jaypay-customer-site", "1")
            .header("x-jaypay-member-id", &merchant),
    ] {
        let (status, refused) = service.send_once(request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    }
    let (status, refused) = read(&service, "?size=0").await;
    assert_eq!(
        (status, &refused["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_QUEUE_PAGE"))
    );
}
