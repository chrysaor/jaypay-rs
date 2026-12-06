mod support;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    http_client::{HttpClient, Url},
    metrics::Metrics,
};
use payment_service::{
    adapter::{banking::BankingService, membership::MembershipService},
    application::{Bank, Members},
    domain::{AccountOnFile, BankAccount, Membership, MembershipId, PayoutStatus},
};
use support::{serve, url};

type Requests = Arc<Mutex<Vec<String>>>;

fn json(status: u16, body: impl Into<String>) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", "application/json")],
        body.into(),
    )
        .into_response()
}

async fn account(Path(member): Path<String>) -> Response {
    match member.as_str() {
        "9" => json(
            200,
            r#"{"registeredBankAccountId":"3","membershipId":"9","bankName":"jaybank","bankAccountNumber":"123-456-789","linkedStatusIsValid":true,"aggregateIdentifier":"agg-1"}"#,
        ),
        "11" => json(
            200,
            r#"{"membershipId":"11","bankName":"jaybank","bankAccountNumber":" "}"#,
        ),
        "12" => json(
            200,
            r#"{"membershipId":"12","bankAccountNumber":"777","linkedStatusIsValid":true}"#,
        ),
        "14" => json(
            200,
            r#"{"membershipId":"14","bankName":"jaybank","bankAccountNumber":"555","linkedStatusIsValid":false}"#,
        ),
        "15" => json(
            200,
            r#"{"membershipId":"15","bankName":"jaybank","bankAccountNumber":"556"}"#,
        ),
        "13" => json(200, "not json"),
        _ => json(404, r#"{"status":404}"#),
    }
}

async fn firmbanking(State(requests): State<Requests>, body: Bytes) -> Response {
    let request = String::from_utf8(body.to_vec()).unwrap();
    requests.lock().unwrap().push(request.clone());
    let sent: serde_json::Value = serde_json::from_str(&request).unwrap();
    let request_id = sent["requestId"].as_str().unwrap();
    if request.contains("503-503") {
        return json(
            503,
            r#"{"error":"TRANSFER_NOT_CONFIRMED","message":"no answer"}"#,
        );
    }
    if request.contains("409-409") {
        return json(409, r#"{"error":"REQUEST_ID_REUSED","message":"reused"}"#);
    }
    if request.contains("400-400") {
        return json(400, r#"{"error":"INVALID_ACCOUNT","message":"invalid"}"#);
    }
    if request.contains("other-id") {
        return json(
            200,
            r#"{"requestId":"another","transferStatus":"SUCCEEDED"}"#,
        );
    }
    let status = if request.contains("404-404") {
        "FAILED"
    } else {
        "SUCCEEDED"
    };
    json(
        200,
        format!(r#"{{"requestId":"{request_id}","transferStatus":"{status}"}}"#),
    )
}

async fn banking() -> (BankingService, Requests) {
    let requests = Requests::default();
    let router = Router::new()
        .route("/banking/account/{member}", get(account))
        .route("/banking/firmbanking/request", post(firmbanking))
        .with_state(requests.clone());
    (
        BankingService::new(client(), url(serve(router).await)),
        requests,
    )
}

fn client() -> HttpClient {
    HttpClient::new("test-caller", Metrics::default(), Duration::from_secs(2)).unwrap()
}

fn member(id: &str) -> MembershipId {
    MembershipId::parse(id).unwrap()
}

fn account_at(bank: &str, number: &str) -> BankAccount {
    BankAccount {
        bank_name: bank.to_owned(),
        account_number: number.to_owned(),
    }
}

#[tokio::test]
async fn reads_the_registered_account_from_the_banking_service() {
    let (banking, _) = banking().await;

    assert_eq!(
        banking.registered_account(&member("9")).await.unwrap(),
        AccountOnFile::Valid(account_at("jaybank", "123-456-789"))
    );
    assert_eq!(
        banking.registered_account(&member("12")).await.unwrap(),
        AccountOnFile::Valid(account_at("", "777"))
    );
}

#[tokio::test]
async fn an_account_that_banking_service_does_not_call_valid_is_not_valid() {
    let (banking, _) = banking().await;

    assert_eq!(
        banking.registered_account(&member("14")).await.unwrap(),
        AccountOnFile::NotValid(account_at("jaybank", "555"))
    );
    assert_eq!(
        banking.registered_account(&member("15")).await.unwrap(),
        AccountOnFile::NotValid(account_at("jaybank", "556"))
    );
}

#[tokio::test]
async fn finds_no_account_for_a_member_without_one() {
    let (banking, _) = banking().await;

    assert_eq!(
        banking.registered_account(&member("10")).await.unwrap(),
        AccountOnFile::Missing
    );
    assert_eq!(
        banking.registered_account(&member("11")).await.unwrap(),
        AccountOnFile::Missing
    );
}

#[tokio::test]
async fn an_account_answer_it_cannot_read_or_a_banking_service_that_does_not_answer_is_no_answer() {
    let (banking, _) = banking().await;
    let silent = BankingService::new(client(), Url::parse("http://127.0.0.1:1").unwrap());

    assert!(banking.registered_account(&member("13")).await.is_err());
    assert!(silent.registered_account(&member("9")).await.is_err());
    assert_eq!(
        silent
            .pay("settlement-1", &account_at("jaybank", "1"), 9000)
            .await,
        PayoutStatus::Unconfirmed
    );
}

#[tokio::test]
async fn sends_the_payout_to_the_merchant_under_its_request_id_and_leaves_the_source_account_to_the_banking_service()
 {
    let (banking, requests) = banking().await;

    assert_eq!(
        banking
            .pay("settlement-7", &account_at("jaybank", "123-456-789"), 9000)
            .await,
        PayoutStatus::Paid
    );

    assert_eq!(
        *requests.lock().unwrap(),
        [
            r#"{"requestId":"settlement-7","toBankName":"jaybank","toBankAccountNumber":"123-456-789","moneyAmount":9000}"#
        ]
    );
}

#[tokio::test]
async fn reports_a_payout_the_bank_refused() {
    let (banking, _) = banking().await;

    assert_eq!(
        banking
            .pay("settlement-8", &account_at("jaybank", "404-404"), 9000)
            .await,
        PayoutStatus::Refused
    );
    assert_eq!(
        banking
            .pay("settlement-11", &account_at("jaybank", "400-400"), 9000)
            .await,
        PayoutStatus::Refused
    );
}

#[tokio::test]
async fn reports_a_payout_without_a_confirmation_as_unconfirmed() {
    let (banking, _) = banking().await;

    for (request_id, account) in [
        ("settlement-9", "503-503"),
        ("settlement-10", "409-409"),
        ("settlement-12", "other-id"),
    ] {
        assert_eq!(
            banking
                .pay(request_id, &account_at("jaybank", account), 9000)
                .await,
            PayoutStatus::Unconfirmed,
            "{account}"
        );
    }
}

async fn membership_answer(Path(member): Path<String>) -> Response {
    match member.as_str() {
        "7" => json(
            200,
            r#"{"membershipId":"7","name":"Payer","email":"payer@example.com","address":"Seocho","valid":true,"corp":false}"#,
        ),
        "5" => json(503, ""),
        _ => json(404, r#"{"status":404}"#),
    }
}

async fn membership() -> MembershipService {
    let router = Router::new().route("/memberships/{member}", get(membership_answer));
    MembershipService::new(client(), url(serve(router).await))
}

#[tokio::test]
async fn reads_the_member_from_the_membership_service() {
    let membership = membership().await;

    assert_eq!(
        membership.membership(&member("7")).await.unwrap(),
        Membership {
            valid: true,
            corp: false
        }
    );
}

#[tokio::test]
async fn treats_an_unknown_member_as_neither_valid_nor_corporate() {
    let membership = membership().await;

    assert_eq!(
        membership.membership(&member("8")).await.unwrap(),
        Membership {
            valid: false,
            corp: false
        }
    );
}

#[tokio::test]
async fn a_membership_service_that_fails_or_does_not_answer_confirms_nobody() {
    let membership = membership().await;
    let silent = MembershipService::new(client(), Url::parse("http://127.0.0.1:1").unwrap());

    assert!(membership.membership(&member("5")).await.is_err());
    assert!(silent.membership(&member("7")).await.is_err());
}
