mod support;

use std::sync::Arc;

use banking_service::{
    adapter::bank::{
        PAYS_LATE_ACCOUNT_SUFFIX, PretendBank, REFUSAL_MESSAGE, REFUSED_BUT_MOVED_ACCOUNT_SUFFIX,
        refused_as_account_suffix,
    },
    application::{Bank, BankAnswer},
    domain::{BankDecision, BankLookup, BankTransfer, Refusal, RefusalCode},
};
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, Postgres, TEST_TIMEOUT, named_client,
    new_request_id, serve, transfer_body,
};

const STAFF: &str = "operator-kim";

fn to(request_id: &str, account: &str) -> BankTransfer {
    BankTransfer {
        request_id: request_id.to_owned(),
        from_bank_name: Some(COMPANY_BANK_NAME.to_owned()),
        from_bank_account_number: Some(COMPANY_BANK_ACCOUNT_NUMBER.to_owned()),
        to_bank_name: Some("KB".to_owned()),
        to_bank_account_number: Some(account.to_owned()),
        amount: 1000,
    }
}

async fn migrated(postgres: &Postgres) -> Database {
    let database = postgres.database().await;
    database.migrate(postgres.migrations()).await.unwrap();
    database
}

struct Stack {
    service: String,
    client: reqwest::Client,
}

impl Stack {
    async fn start(postgres: &Postgres) -> Self {
        let database = migrated(postgres).await;
        let banking = banking_service::banking(
            database.clone(),
            Url::parse("http://127.0.0.1:9").unwrap(),
            PretendBank::new(database, crate::support::business_zone()),
            Metrics::default(),
            TEST_TIMEOUT,
        )
        .unwrap();
        let address = serve(banking_service::router(Arc::new(banking))).await;
        Self {
            service: format!("http://{address}"),
            client: named_client(),
        }
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .client
            .post(format!("{}{path}", self.service))
            .header("x-jaypay-staff", STAFF)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn transfer(&self, request_id: &str, account: &str) -> (StatusCode, Value) {
        let body: Value = serde_json::from_str(&transfer_body(request_id, account, "700")).unwrap();
        self.post("/banking/firmbanking/request", body).await
    }

    async fn inquired(&self, request_id: &str) -> Value {
        let (status, body) = self
            .post(
                "/banking/firmbanking/inquire",
                json!({ "requestId": request_id }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn by_a_person(&self, path: &str, request_id: &str) -> Value {
        let (status, body) = self
            .post(
                path,
                json!({
                    "requestId": request_id,
                    "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
                    "reason": "The traffic closes a transfer the bank keeps processing",
                    "reference": "TRAFFIC-1",
                    "staff": "operator-kim",
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[tokio::test]
async fn an_account_named_for_a_refusal_code_is_refused_with_that_code() {
    let postgres = Postgres::start().await;
    let bank = PretendBank::new(migrated(&postgres).await, crate::support::business_zone());

    for code in RefusalCode::ALL {
        let request_id = new_request_id();
        let refusal = Refusal {
            code,
            message: REFUSAL_MESSAGE.to_owned(),
        };

        let answer = bank
            .send(&to(
                &request_id,
                &format!("9{}", refused_as_account_suffix(code)),
            ))
            .await;

        assert_eq!(answer, BankAnswer::Refused(refusal.clone()), "{code:?}");
        assert_eq!(
            bank.inquire(&request_id).await,
            Some(BankLookup::Received {
                decision: BankDecision::Refused(refusal),
                money_moved: false,
            }),
            "{code:?}"
        );
    }
}

#[tokio::test]
async fn an_account_that_is_refused_but_moved_stays_unanswered_until_the_inquiry_says_refused_but_moved()
 {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;
    let request_id = new_request_id();
    let account = format!("7{REFUSED_BUT_MOVED_ACCOUNT_SUFFIX}");

    let (_, sent) = stack.transfer(&request_id, &account).await;
    let inquired = stack.inquired(&request_id).await;
    let (_, repeated) = stack.transfer(&request_id, &account).await;

    assert_ne!(sent["transferStatus"], "FAILED", "{sent}");
    assert_ne!(sent["transferStatus"], "SUCCEEDED", "{sent}");
    assert_eq!(inquired["outcome"], "REFUSED_BUT_MOVED", "{inquired}");
    assert_eq!(inquired["bankDecision"], "REFUSED");
    assert_eq!(inquired["moneyMoved"], true);
    assert_eq!(repeated["moneyMoved"], true, "{repeated}");
}

#[tokio::test]
async fn a_charge_the_bank_refused_although_the_money_moved_says_so_in_its_answer_once_the_bank_was_asked()
 {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;
    let recharge = new_request_id();
    let charge = json!({
        "rechargeRequestId": recharge,
        "fromBankName": "pretend",
        "fromBankAccountNumber": format!("7{REFUSED_BUT_MOVED_ACCOUNT_SUFFIX}"),
        "moneyAmount": 700,
    });

    let (_, sent) = stack
        .post("/banking/firmbanking/recharge", charge.clone())
        .await;
    let inquired = stack.inquired(&format!("recharge-{recharge}")).await;
    let (_, repeated) = stack.post("/banking/firmbanking/recharge", charge).await;

    assert_eq!(sent["status"], 2, "{sent}");
    assert_eq!(sent["moneyMoved"], Value::Null, "{sent}");
    assert_eq!(inquired["outcome"], "REFUSED_BUT_MOVED", "{inquired}");
    assert_eq!(repeated["status"], 0, "{repeated}");
    assert_eq!(repeated["bankDecision"], "REFUSED", "{repeated}");
    assert_eq!(repeated["moneyMoved"], true, "{repeated}");
}

#[tokio::test]
async fn an_account_that_pays_late_ignores_the_cancel_and_lands_after_a_person_closed_it() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;
    let request_id = new_request_id();
    let account = format!("8{PAYS_LATE_ACCOUNT_SUFFIX}");

    stack.transfer(&request_id, &account).await;
    let before = stack.inquired(&request_id).await;
    let voided = stack
        .by_a_person("/banking/firmbanking/void", &request_id)
        .await;
    let closed = stack
        .by_a_person("/banking/firmbanking/close-as-not-paid", &request_id)
        .await;
    let after = stack.inquired(&request_id).await;

    assert_eq!(before["outcome"], "STILL_PROCESSING", "{before}");
    assert_eq!(voided["outcome"], "BANK_ANSWER_UNKNOWN", "{voided}");
    assert!(closed.is_object(), "{closed}");
    assert_eq!(after["outcome"], "APPLIED", "{after}");
    assert_eq!(after["moneyMoved"], true);
}

#[tokio::test]
async fn the_accounts_that_existed_keep_their_answers() {
    let postgres = Postgres::start().await;
    let bank = PretendBank::new(migrated(&postgres).await, crate::support::business_zone());
    let refused = new_request_id();
    let uncancellable = new_request_id();

    bank.send(&to(&refused, "5-refused")).await;
    bank.send(&to(&uncancellable, "6-uncancellable")).await;

    assert_eq!(
        bank.inquire(&refused).await.map(|lookup| lookup.name()),
        Some("REFUSED")
    );
    assert_eq!(bank.cancel(&uncancellable).await, None);
    assert_eq!(
        bank.inquire(&uncancellable)
            .await
            .map(|lookup| lookup.name()),
        Some("STILL_PROCESSING")
    );
}
