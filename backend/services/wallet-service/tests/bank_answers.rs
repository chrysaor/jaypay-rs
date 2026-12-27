use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{StatusCode, header::CONTENT_TYPE},
    response::Response,
    routing::post,
};
use jaypay_common::{
    http_client::{HttpClient, Url},
    metrics::Metrics,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use wallet_service::adapter::banking::{
    AccountAnswer, BankRefusal, BankingService, ChargeAnswer, ChargeInquiry, RefundAnswer,
};

const TOP_UP: &str = "top-up-1";
const AMOUNT: i64 = 5_000;
const CHARGE: &str = "/banking/firmbanking/recharge";
const INQUIRE: &str = "/banking/firmbanking/inquire";
const ROLLBACK: &str = "/banking/firmbanking/recharge/rollback";

async fn bank_that_answers(route: &'static str, status: u16, body: String) -> BankingService {
    let router = Router::new().route(
        route,
        post(move || {
            let body = body.clone();
            async move {
                Response::builder()
                    .status(StatusCode::from_u16(status).unwrap())
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap()
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    BankingService::new(
        HttpClient::new("wallet-service", Metrics::default(), Duration::from_secs(5)).unwrap(),
        Url::parse(&format!("http://{address}")).unwrap(),
    )
}

async fn rolled_back(status: u16, body: impl ToString) -> Option<RefundAnswer> {
    bank_that_answers(ROLLBACK, status, body.to_string())
        .await
        .roll_back(TOP_UP)
        .await
        .ok()
}

async fn charged(status: u16, body: impl ToString) -> Option<ChargeAnswer> {
    bank_that_answers(CHARGE, status, body.to_string())
        .await
        .charge(TOP_UP, "bank", "1234", AMOUNT)
        .await
        .ok()
}

fn rollback(outcome: &str) -> Value {
    json!({"rechargeRequestId": TOP_UP, "outcome": outcome})
}

fn charge(status: u8) -> Value {
    json!({"rechargeRequestId": TOP_UP, "moneyAmount": AMOUNT, "status": status})
}

fn rejection(error: &str) -> Value {
    json!({"error": error, "message": "Send it again."})
}

#[tokio::test]
async fn a_rollback_is_what_the_bank_said_about_this_top_up() {
    assert_eq!(
        rolled_back(200, rollback("FINISHED")).await,
        Some(RefundAnswer::Finished)
    );
    assert_eq!(
        rolled_back(200, rollback("UNCONFIRMED")).await,
        Some(RefundAnswer::Unconfirmed)
    );
    assert_eq!(
        rolled_back(200, rollback("REFUSED")).await,
        Some(RefundAnswer::Refused)
    );
}

#[tokio::test]
async fn a_rollback_that_the_route_refused_is_not_a_refund_that_the_bank_refused() {
    for status in [400, 401, 403, 404, 409, 415, 422, 429] {
        for body in [
            String::new(),
            rejection("INVALID_REQUEST_ID").to_string(),
            rollback("REFUSED").to_string(),
            json!({"status": status, "error": "Forbidden", "path": ROLLBACK}).to_string(),
        ] {
            assert_eq!(rolled_back(status, &body).await, None, "{status} {body}");
        }
    }
}

#[tokio::test]
async fn a_rollback_answered_with_a_body_nobody_can_read_is_not_answered() {
    for body in [
        String::new(),
        "{".to_owned(),
        "<html>busy</html>".to_owned(),
        json!({}).to_string(),
        json!({"outcome": "REFUSED"}).to_string(),
        json!({"rechargeRequestId": TOP_UP}).to_string(),
        json!({"rechargeRequestId": TOP_UP, "outcome": null}).to_string(),
        json!({"rechargeRequestId": TOP_UP, "outcome": 3}).to_string(),
        rollback("DECLINED").to_string(),
        rollback("refused").to_string(),
        rollback("").to_string(),
    ] {
        assert_eq!(rolled_back(200, &body).await, None, "{body}");
    }
}

#[tokio::test]
async fn a_rollback_answered_about_another_top_up_is_not_answered() {
    for outcome in ["FINISHED", "UNCONFIRMED", "REFUSED"] {
        let body = json!({"rechargeRequestId": "top-up-2", "outcome": outcome});
        assert_eq!(rolled_back(200, body).await, None, "{outcome}");
    }
}

#[tokio::test]
async fn a_charge_is_what_the_bank_said_about_this_top_up() {
    assert_eq!(charged(200, charge(0)).await, Some(ChargeAnswer::Succeeded));
    assert_eq!(
        charged(200, charge(1)).await,
        Some(ChargeAnswer::Refused(None))
    );
    assert_eq!(
        charged(200, charge(2)).await,
        Some(ChargeAnswer::Unconfirmed)
    );
    let mut moved = charge(0);
    moved["bankDecision"] = json!("REFUSED");
    moved["moneyMoved"] = json!(true);
    assert_eq!(
        charged(200, moved).await,
        Some(ChargeAnswer::RefusedButMoved(None))
    );
}

async fn inquired(body: Value) -> Option<ChargeInquiry> {
    bank_that_answers(INQUIRE, 200, body.to_string())
        .await
        .inquire_charge(TOP_UP)
        .await
        .ok()
}

#[tokio::test]
async fn every_code_the_bank_refuses_a_charge_with_is_read_from_the_charge_and_the_inquiry() {
    for refusal in BankRefusal::ALL {
        let mut refused = charge(1);
        refused["refusalCode"] = json!(refusal.name());
        assert_eq!(
            charged(200, refused).await,
            Some(ChargeAnswer::Refused(Some(refusal)))
        );
        let mut moved = charge(0);
        moved["bankDecision"] = json!("REFUSED");
        moved["moneyMoved"] = json!(true);
        moved["refusalCode"] = json!(refusal.name());
        assert_eq!(
            charged(200, moved).await,
            Some(ChargeAnswer::RefusedButMoved(Some(refusal)))
        );
        for (outcome, answer) in [
            ("REFUSED", ChargeInquiry::Refused(Some(refusal))),
            (
                "REFUSED_BUT_MOVED",
                ChargeInquiry::RefusedButMoved(Some(refusal)),
            ),
            ("STILL_PROCESSING", ChargeInquiry::NotSettled),
        ] {
            let answered = json!({
                "requestId": format!("recharge-{TOP_UP}"),
                "outcome": outcome,
                "refusalCode": refusal.name(),
            });
            assert_eq!(inquired(answered).await, Some(answer), "{outcome}");
        }
    }
}

#[tokio::test]
async fn a_charge_that_banking_service_never_took_is_refused() {
    for error in [
        "INVALID_REQUEST_ID",
        "INVALID_BANK_ACCOUNT",
        "INVALID_AMOUNT",
    ] {
        assert_eq!(
            charged(400, rejection(error)).await,
            Some(ChargeAnswer::Refused(None)),
            "{error}"
        );
    }
    assert_eq!(
        charged(409, rejection("REQUEST_ID_REUSED")).await,
        Some(ChargeAnswer::Refused(None))
    );
}

#[tokio::test]
async fn a_charge_that_the_route_refused_is_not_a_charge_that_the_bank_refused() {
    for status in [400, 401, 403, 404, 409, 415, 422, 429] {
        for body in [
            String::new(),
            "{".to_owned(),
            charge(1).to_string(),
            rejection("TOKEN_REFUSED").to_string(),
            json!({"status": status, "error": "Too Many Requests", "path": CHARGE}).to_string(),
        ] {
            assert_eq!(charged(status, &body).await, None, "{status} {body}");
        }
    }
    for (status, error) in [
        (401, "INVALID_AMOUNT"),
        (403, "INVALID_BANK_ACCOUNT"),
        (429, "REQUEST_ID_REUSED"),
        (400, "REQUEST_ID_REUSED"),
        (409, "INVALID_AMOUNT"),
    ] {
        assert_eq!(
            charged(status, rejection(error)).await,
            None,
            "{status} {error}"
        );
    }
}

#[tokio::test]
async fn a_charge_answered_about_another_top_up_or_another_amount_is_not_answered() {
    for status in [0, 1, 2] {
        let mut other = charge(status);
        other["rechargeRequestId"] = json!("top-up-2");
        assert_eq!(charged(200, other).await, None, "{status}");
        let mut missing = charge(status);
        missing.as_object_mut().unwrap().remove("rechargeRequestId");
        assert_eq!(charged(200, missing).await, None, "{status}");
    }
    let mut more = charge(0);
    more["moneyAmount"] = json!(AMOUNT + 1);
    assert_eq!(charged(200, more).await, None);
}

const INFO: &str = "/banking/info";

async fn checked(status: u16, body: impl ToString) -> Option<AccountAnswer> {
    bank_that_answers(INFO, status, body.to_string())
        .await
        .check_account("bank", "1234")
        .await
        .ok()
}

#[tokio::test]
async fn an_account_is_what_the_bank_said_about_it() {
    assert_eq!(
        checked(200, json!({"valid": true})).await,
        Some(AccountAnswer::Confirmed)
    );
    assert_eq!(
        checked(200, json!({"valid": false})).await,
        Some(AccountAnswer::Refused(None))
    );
    assert_eq!(
        checked(400, rejection("INVALID_BANK_ACCOUNT")).await,
        Some(AccountAnswer::Refused(None))
    );
}

#[tokio::test]
async fn an_account_the_bank_refused_with_a_reason_is_not_valid_and_a_check_it_left_unanswered_says_nothing()
 {
    for (reason, refusal) in [
        ("NO_SUCH_ACCOUNT", BankRefusal::NoSuchAccount),
        ("ACCOUNT_SUSPENDED", BankRefusal::AccountSuspended),
        ("HOLDER_MISMATCH", BankRefusal::HolderMismatch),
        ("COMPANY_ACCOUNT", BankRefusal::CompanyAccount),
        ("A_CODE_OF_A_LATER_RELEASE", BankRefusal::Other),
    ] {
        let refused = json!({
            "bankName": "bank",
            "bankAccountNumber": "1234",
            "valid": false,
            "refusalCode": reason,
        });
        assert_eq!(
            checked(200, refused).await,
            Some(AccountAnswer::Refused(Some(refusal))),
            "{reason}"
        );
    }
    let confirmed = json!({
        "bankName": "bank",
        "bankAccountNumber": "1234",
        "valid": true,
        "refusalCode": null,
    });
    assert_eq!(
        checked(200, confirmed).await,
        Some(AccountAnswer::Confirmed)
    );
    assert_eq!(
        checked(503, rejection("BANK_ACCOUNT_NOT_CONFIRMED")).await,
        None
    );
}

#[tokio::test]
async fn an_account_check_that_the_route_refused_is_not_an_account_that_is_not_valid() {
    for status in [400, 401, 403, 404, 409, 415, 422, 429] {
        for body in [
            String::new(),
            "{".to_owned(),
            json!({"valid": false}).to_string(),
            rejection("TOKEN_REFUSED").to_string(),
            json!({"status": status, "error": "Too Many Requests", "path": INFO}).to_string(),
        ] {
            assert_eq!(checked(status, &body).await, None, "{status} {body}");
        }
    }
    for (status, error) in [
        (401, "INVALID_BANK_ACCOUNT"),
        (403, "INVALID_BANK_ACCOUNT"),
        (429, "INVALID_BANK_ACCOUNT"),
        (400, "INVALID_REQUEST"),
    ] {
        assert_eq!(
            checked(status, rejection(error)).await,
            None,
            "{status} {error}"
        );
    }
    assert_eq!(checked(200, json!({})).await, None);
}
