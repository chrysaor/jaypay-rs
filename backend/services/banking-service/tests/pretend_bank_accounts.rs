mod support;

use std::sync::Arc;

use banking_service::{
    adapter::bank::{
        HELD_BY, PAYS_LATE_ACCOUNT_SUFFIX, PretendBank, REFUSAL_MESSAGE,
        REFUSED_BUT_MOVED_ACCOUNT_SUFFIX, SUSPENDED_LATER_ACCOUNT_SUFFIX,
        UNANSWERED_CHECK_ACCOUNT_SUFFIX, refused_as_account_suffix,
    },
    application::{Bank, BankAnswer},
    domain::{BankDecision, BankLookup, BankTransfer, Refusal, RefusalCode},
};
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, Postgres, Remittance, TEST_TIMEOUT, TRANSFER,
    admit, named_client, new_request_id, new_transfer_id, serve, transfer_body,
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
        let remittance = Remittance::start().await;
        let banking = banking_service::banking(
            database.clone(),
            Url::parse("http://127.0.0.1:9").unwrap(),
            PretendBank::new(database.clone(), crate::support::business_zone()),
            Metrics::default(),
            TEST_TIMEOUT,
            remittance.proofs.clone(),
        )
        .unwrap();
        let address =
            serve(support::behind_remittance(&remittance, Arc::new(banking), &database).await)
                .await;
        Self {
            service: format!("http://{address}"),
            client: named_client(),
        }
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let asked = self.client.post(format!("{}{path}", self.service));
        Self::answered(asked.header("x-jaypay-staff", STAFF).json(&body)).await
    }

    async fn answered(asked: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = asked.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn sends(&self, transfer: Value) -> (StatusCode, Value) {
        let asked = self.client.post(format!("{}{TRANSFER}", self.service));
        Self::answered(asked.json(&transfer)).await
    }

    async fn transfer(&self, request_id: &str, account: &str) -> (StatusCode, Value) {
        self.sends(serde_json::from_str(&transfer_body(request_id, account, "700")).unwrap())
            .await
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
        let request_id = new_transfer_id();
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
    let request_id = new_transfer_id();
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
    let request_id = new_transfer_id();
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
    let refused = new_transfer_id();
    let uncancellable = new_transfer_id();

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

async fn count(postgres: &Postgres, rows: &'static str) -> i64 {
    sqlx::query_scalar(rows)
        .fetch_one(postgres.database().await.pool())
        .await
        .unwrap()
}

async fn checked(stack: &Stack, account: &str) -> (StatusCode, Value) {
    stack
        .post(
            "/banking/info",
            json!({ "bankName": "KB", "bankAccountNumber": account }),
        )
        .await
}

#[tokio::test]
async fn the_check_of_an_account_refuses_what_a_transfer_to_it_is_refused_for() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;

    for (code, refused_by_the_check) in [
        (RefusalCode::NoSuchAccount, true),
        (RefusalCode::AccountSuspended, true),
        (RefusalCode::HolderMismatch, true),
        (RefusalCode::LimitExceeded, false),
        (RefusalCode::BankError, false),
        (RefusalCode::Other, false),
    ] {
        let account = format!("9{}", refused_as_account_suffix(code));

        let (status, check) = checked(&stack, &account).await;
        let (_, sent) = stack.transfer(&new_transfer_id(), &account).await;

        assert_eq!(status, StatusCode::OK, "{code:?} {check}");
        assert_eq!(check["valid"], !refused_by_the_check, "{code:?}");
        assert_eq!(
            check["refusalCode"],
            if refused_by_the_check {
                json!(code.name())
            } else {
                Value::Null
            },
            "{code:?}"
        );
        assert_eq!(sent["transferStatus"], "FAILED", "{code:?} {sent}");
        assert_eq!(sent["refusalCode"], code.name(), "{code:?}");
    }
}

#[tokio::test]
async fn an_account_suspended_after_the_check_passes_the_check_and_refuses_the_transfer() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;
    let account = format!("9{SUSPENDED_LATER_ACCOUNT_SUFFIX}");
    let request_id = new_transfer_id();

    let (status, check) = checked(&stack, &account).await;
    let (_, sent) = stack.transfer(&request_id, &account).await;

    assert_eq!(status, StatusCode::OK, "{check}");
    assert_eq!(check["valid"], true, "{check}");
    assert_eq!(sent["transferStatus"], "FAILED", "{sent}");
    assert_eq!(sent["refusalCode"], "ACCOUNT_SUSPENDED", "{sent}");
    assert_eq!(sent["moneyMoved"], false, "{sent}");
    assert_eq!(stack.inquired(&request_id).await["outcome"], "REFUSED");
}

#[tokio::test]
async fn a_check_the_bank_leaves_unanswered_confirms_nothing_about_the_account() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;

    let (status, check) = checked(&stack, &format!("9{UNANSWERED_CHECK_ACCOUNT_SUFFIX}")).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{check}");
    assert_eq!(check["error"], "BANK_ACCOUNT_NOT_CONFIRMED", "{check}");
    assert_eq!(check.get("valid"), None, "{check}");
}

#[tokio::test]
async fn no_transfer_is_made_between_the_company_account_and_itself() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;

    let (charged, charge) = stack
        .post(
            "/banking/firmbanking/recharge",
            json!({
                "rechargeRequestId": new_request_id(),
                "fromBankName": COMPANY_BANK_NAME,
                "fromBankAccountNumber": COMPANY_BANK_ACCOUNT_NUMBER,
                "moneyAmount": 700,
            }),
        )
        .await;
    let (sent, transfer) = stack
        .transfer(&new_transfer_id(), COMPANY_BANK_ACCOUNT_NUMBER)
        .await;

    assert_eq!(charged, StatusCode::BAD_REQUEST, "{charge}");
    assert_eq!(
        charge,
        json!({
            "error": "INVALID_BANK_ACCOUNT",
            "message": "The sending account cannot be the company account of JayPay.",
        })
    );
    assert_eq!(sent, StatusCode::BAD_REQUEST, "{transfer}");
    assert_eq!(
        transfer,
        json!({
            "error": "INVALID_BANK_ACCOUNT",
            "message": "The receiving account cannot be the company account of JayPay.",
        })
    );
    assert_eq!(
        count(&postgres, "SELECT count(*) FROM bank_transfer").await,
        0
    );
    assert_eq!(
        count(
            &postgres,
            "SELECT count(*) FROM pretend_bank_received_transfer"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn a_transfer_between_the_company_account_and_itself_from_before_keeps_its_answer() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;
    let recharge = new_request_id();
    let sent = new_transfer_id();
    for (request_id, status) in [
        (format!("recharge-{recharge}"), "SUCCEEDED"),
        (sent.clone(), "FAILED"),
    ] {
        sqlx::query(
            "INSERT INTO bank_transfer (request_id, from_bank_name, from_bank_account_number, to_bank_name, \
             to_bank_account_number, amount, status, requested_at) \
             VALUES ($1, $2, $3, $2, $3, 700, $4, now())",
        )
        .bind(request_id)
        .bind(COMPANY_BANK_NAME)
        .bind(COMPANY_BANK_ACCOUNT_NUMBER)
        .bind(status)
        .execute(postgres.database().await.pool())
        .await
        .unwrap();
    }

    admit(
        &postgres.database().await,
        &sent,
        COMPANY_BANK_NAME,
        COMPANY_BANK_ACCOUNT_NUMBER,
        "700",
    )
    .await;
    let (charged, charge) = stack
        .post(
            "/banking/firmbanking/recharge",
            json!({
                "rechargeRequestId": recharge,
                "fromBankName": COMPANY_BANK_NAME,
                "fromBankAccountNumber": COMPANY_BANK_ACCOUNT_NUMBER,
                "moneyAmount": 700,
            }),
        )
        .await;
    let (repeated, transfer) = stack
        .sends(json!({
                "requestId": sent,
                "toBankName": COMPANY_BANK_NAME,
                "toBankAccountNumber": COMPANY_BANK_ACCOUNT_NUMBER,
                "moneyAmount": 700,
        }))
        .await;

    assert_eq!(charged, StatusCode::OK, "{charge}");
    assert_eq!(charge["status"], 0, "{charge}");
    assert_eq!(repeated, StatusCode::OK, "{transfer}");
    assert_eq!(transfer["transferStatus"], "FAILED", "{transfer}");
    assert_eq!(
        count(
            &postgres,
            "SELECT count(*) FROM pretend_bank_received_transfer"
        )
        .await,
        0
    );
}

async fn checked_for(stack: &Stack, account: &str, holder: Value) -> (StatusCode, Value) {
    stack
        .post(
            "/banking/info",
            json!({ "bankName": "KB", "bankAccountNumber": account, "holderBusinessNumber": holder }),
        )
        .await
}

#[tokio::test]
async fn the_bank_says_whether_a_business_holds_an_account_and_a_transfer_to_it_goes_on() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;
    let holder = "0000000017";
    let other = "0000000024";

    for (account, asked, valid, confirmed) in [
        (format!("9{HELD_BY}{holder}"), json!(holder), true, true),
        (format!("9{HELD_BY}{holder}"), json!(other), false, false),
        (format!("9{HELD_BY}a-person"), json!(holder), false, false),
        (format!("9{HELD_BY}{holder}"), Value::Null, true, false),
        ("9".to_owned(), json!(holder), true, true),
        ("9".to_owned(), Value::Null, true, false),
    ] {
        let (status, check) = checked_for(&stack, &account, asked.clone()).await;

        assert_eq!(status, StatusCode::OK, "{account} {asked} {check}");
        assert_eq!(check["valid"], valid, "{account} {asked}");
        assert_eq!(check["holderConfirmed"], confirmed, "{account} {asked}");
        assert_eq!(
            check["refusalCode"],
            if valid {
                Value::Null
            } else {
                json!("HOLDER_MISMATCH")
            },
            "{account} {asked}"
        );
    }

    let suspended = format!(
        "9{}",
        refused_as_account_suffix(RefusalCode::AccountSuspended)
    );
    let (_, check) = checked_for(&stack, &suspended, json!(holder)).await;
    assert_eq!(check["refusalCode"], "ACCOUNT_SUSPENDED");
    assert_eq!(check["holderConfirmed"], false);

    let (_, sent) = stack
        .transfer(&new_transfer_id(), &format!("9{HELD_BY}{holder}"))
        .await;
    assert_eq!(sent["transferStatus"], "SUCCEEDED", "{sent}");
}

#[tokio::test]
async fn a_holder_that_is_not_ten_digits_is_refused_before_the_bank_is_asked() {
    let postgres = Postgres::start().await;
    let stack = Stack::start(&postgres).await;

    for holder in ["", "000000001", "00000000170", "000-00-00017", "00000000a7"] {
        let (status, refused) = checked_for(&stack, "9", json!(holder)).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{holder} {refused}");
        assert_eq!(refused["error"], "INVALID_BUSINESS_NUMBER", "{holder}");
    }
}
