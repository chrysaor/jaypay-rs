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
    let one = service.merchant().await;
    let two = service.merchant().await;
    let three = service.merchant().await;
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
    service.merchant().await;
    let second = service.merchant().await;
    service
        .jaypay
        .with(|ledger| ledger.previews_unanswered.insert(second));

    let (status, answer) = read(&service, "").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["error"], "PAYOUT_ACCOUNT_PREVIEW_INCOMPLETE");
    assert_eq!(answer["counts"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_staff_read_the_preview() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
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
