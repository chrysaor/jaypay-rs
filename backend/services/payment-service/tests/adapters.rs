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
    domain::{
        AccountOnFile, BankAccount, BankAnswer, BankRefusal, Membership, MembershipId,
        PayoutAccount,
    },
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
        "16" => json(503, r#"{"error":"DATABASE_UNAVAILABLE"}"#),
        "17" => json(500, r#"{"status":500}"#),
        "18" => json(200, ""),
        "19" => json(204, ""),
        _ => json(404, r#"{"status":404}"#),
    }
}

async fn payout_account(Path(merchant): Path<String>) -> Response {
    let named = |merchant: &str, account: &str, since: &str| {
        json(
            200,
            format!(
                r#"{{"merchantId":"{merchant}","accountId":"{account}","revision":2,"designatedAt":"{since}"}}"#
            ),
        )
    };
    match merchant.as_str() {
        "9" => named("9", "51", "2027-01-14T01:00:00Z"),
        "10" => json(404, r#"{"error":"PAYOUT_ACCOUNT_NOT_DESIGNATED"}"#),
        "11" => named("9", "51", "2027-01-14T01:00:00Z"),
        "12" => named("12", "051", "2027-01-14T01:00:00Z"),
        "13" => named("13", "51", "soon"),
        "14" => json(200, "not json"),
        "15" => json(503, r#"{"error":"PAYOUT_ACCOUNT_NOT_DESIGNATED"}"#),
        "16" => json(403, r#"{"error":"PAYOUT_ACCOUNT_CALLER_NOT_ALLOWED"}"#),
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
    let answer = if request.contains("404-404") {
        r#""transferStatus":"FAILED","bankDecision":"REFUSED","moneyMoved":false,"refusalCode":"NO_SUCH_ACCOUNT","refusalMessage":"No such account""#
    } else if request.contains("555-555") {
        r#""transferStatus":"SUCCEEDED","bankDecision":"REFUSED","moneyMoved":true,"refusalCode":"HOLDER_MISMATCH","refusalMessage":"The holder differs""#
    } else if request.contains("777-777") {
        r#""transferStatus":"FAILED""#
    } else {
        r#""transferStatus":"SUCCEEDED","bankDecision":"ACCEPTED","moneyMoved":true"#
    };
    json(200, format!(r#"{{"requestId":"{request_id}",{answer}}}"#))
}

async fn inquire(State(requests): State<Requests>, body: Bytes) -> Response {
    let request = String::from_utf8(body.to_vec()).unwrap();
    requests.lock().unwrap().push(request.clone());
    let sent: serde_json::Value = serde_json::from_str(&request).unwrap();
    let request_id = sent["requestId"].as_str().unwrap();
    match request_id.strip_prefix("settlement-") {
        Some("silent") => json(503, r#"{"error":"UNAVAILABLE"}"#),
        Some("another") => json(200, r#"{"requestId":"settlement-9","outcome":"APPLIED"}"#),
        Some(outcome) => json(
            200,
            format!(
                r#"{{"requestId":"{request_id}","outcome":"{outcome}","refusalCode":"LIMIT_EXCEEDED","refusalMessage":"Over the limit"}}"#
            ),
        ),
        None => json(404, ""),
    }
}

async fn banking() -> (BankingService, Requests) {
    let requests = Requests::default();
    let router = Router::new()
        .route("/banking/account/{member}", get(account))
        .route("/banking/payout-accounts/{merchant}", get(payout_account))
        .route("/banking/firmbanking/request", post(firmbanking))
        .route("/banking/firmbanking/inquire", post(inquire))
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
        AccountOnFile::Valid(account_at("jaybank", "123-456-789"), Some(3))
    );
    assert_eq!(
        banking.registered_account(&member("12")).await.unwrap(),
        AccountOnFile::Valid(account_at("", "777"), None)
    );
}

#[tokio::test]
async fn a_merchant_has_no_payout_account_only_when_banking_service_says_so() {
    let (banking, _) = banking().await;
    let silent = BankingService::new(client(), Url::parse("http://127.0.0.1:1").unwrap());

    assert_eq!(
        banking.payout_account(&member("9")).await.unwrap(),
        Some(PayoutAccount {
            account_id: 51,
            designated_at: jaypay_common::instant::parse("2027-01-14T01:00:00Z").unwrap(),
        })
    );
    assert_eq!(banking.payout_account(&member("10")).await.unwrap(), None);
    for unread in ["11", "12", "13", "14", "15", "16", "17"] {
        assert!(
            banking.payout_account(&member(unread)).await.is_err(),
            "{unread}"
        );
    }
    assert!(silent.payout_account(&member("9")).await.is_err());
}

#[tokio::test]
async fn an_account_that_banking_service_does_not_call_valid_is_no_account() {
    let (banking, _) = banking().await;

    for unusable in ["14", "15"] {
        assert_eq!(
            banking.registered_account(&member(unusable)).await.unwrap(),
            AccountOnFile::Missing,
            "{unusable}"
        );
    }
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
    assert!(banking.registered_account(&member("16")).await.is_err());
    assert!(banking.registered_account(&member("17")).await.is_err());
    assert!(banking.registered_account(&member("18")).await.is_err());
    assert!(banking.registered_account(&member("19")).await.is_err());
    assert!(silent.registered_account(&member("9")).await.is_err());
    assert_eq!(
        silent
            .pay("settlement-1", &account_at("jaybank", "1"), 9000)
            .await,
        BankAnswer::NotAnswered
    );
    assert_eq!(
        silent.inquire("settlement-1").await,
        BankAnswer::NotAnswered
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
        BankAnswer::Landed
    );

    assert_eq!(
        *requests.lock().unwrap(),
        [
            r#"{"requestId":"settlement-7","toBankName":"jaybank","toBankAccountNumber":"123-456-789","moneyAmount":9000}"#
        ]
    );
}

fn refusal(code: &str, message: &str) -> BankRefusal {
    BankRefusal {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

#[tokio::test]
async fn reports_a_payout_the_bank_refused_with_its_reason_and_one_whose_money_moved_despite_it() {
    let (banking, _) = banking().await;

    assert_eq!(
        banking
            .pay("settlement-8", &account_at("jaybank", "404-404"), 9000)
            .await,
        BankAnswer::Refused(refusal("NO_SUCH_ACCOUNT", "No such account"))
    );
    assert_eq!(
        banking
            .pay("settlement-11", &account_at("jaybank", "400-400"), 9000)
            .await,
        BankAnswer::Refused(refusal(
            "INVALID_REQUEST",
            "banking-service refused the payout as invalid"
        ))
    );
    assert_eq!(
        banking
            .pay("settlement-13", &account_at("jaybank", "555-555"), 9000)
            .await,
        BankAnswer::LandedDespiteRefusal(refusal("HOLDER_MISMATCH", "The holder differs"))
    );
}

#[tokio::test]
async fn reads_each_outcome_of_an_inquiry_and_asks_without_sending() {
    let (banking, requests) = banking().await;
    let limit = refusal("LIMIT_EXCEEDED", "Over the limit");

    for (outcome, answer) in [
        ("APPLIED", BankAnswer::Landed),
        ("REFUSED", BankAnswer::Refused(limit.clone())),
        (
            "REFUSED_BUT_MOVED",
            BankAnswer::LandedDespiteRefusal(limit.clone()),
        ),
        ("NEVER_RECEIVED", BankAnswer::NeverReceived),
        ("VOIDED", BankAnswer::NeverReceived),
        ("STILL_PROCESSING", BankAnswer::StillProcessing),
        ("NO_TRANSFER", BankAnswer::NoTransfer),
        ("BEING_SENT", BankAnswer::NotAnswered),
        ("BANK_DID_NOT_ANSWER", BankAnswer::NotAnswered),
        ("silent", BankAnswer::NotAnswered),
        ("another", BankAnswer::NotAnswered),
    ] {
        assert_eq!(
            banking.inquire(&format!("settlement-{outcome}")).await,
            answer,
            "{outcome}"
        );
    }
    assert_eq!(
        requests.lock().unwrap()[0],
        r#"{"requestId":"settlement-APPLIED"}"#
    );
}

#[tokio::test]
async fn reports_a_payout_without_a_confirmation_as_unconfirmed() {
    let (banking, _) = banking().await;

    for (request_id, account) in [
        ("settlement-9", "503-503"),
        ("settlement-10", "409-409"),
        ("settlement-12", "other-id"),
        ("settlement-14", "777-777"),
    ] {
        assert_eq!(
            banking
                .pay(request_id, &account_at("jaybank", account), 9000)
                .await,
            BankAnswer::NotAnswered,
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
