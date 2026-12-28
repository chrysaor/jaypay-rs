mod support;

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    http_client::{HttpClient, Url},
    metrics::Metrics,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Membership, STAFF, TEST_TIMEOUT, assert_refused, serve, url};
use tokio::{sync::Barrier, time::sleep};

const CHECKS: &str = "/memberships/members-of-before/bank-account-checks";
const NOTE: &str = "The owner approved the check of the members of before";
const REFERENCE: &str = "ISSUE-1095";

#[derive(Clone)]
enum Account {
    Missing,
    Registered(&'static str),
    NotValid(&'static str),
    Says(&'static str),
    Fails,
    NoSuchRoute,
    MissingAfter(Duration),
}

#[derive(Clone, Copy)]
enum Bank {
    Refuses(&'static str),
    Fails,
}

#[derive(Default)]
struct Script {
    accounts: HashMap<i64, VecDeque<Account>>,
    bank: HashMap<&'static str, Bank>,
    calls: Vec<String>,
    asked_together: Vec<Arc<Barrier>>,
    registers_while_asked: Option<(i64, String, &'static str)>,
}

#[derive(Clone, Default)]
struct Banking {
    script: Arc<Mutex<Script>>,
}

impl Banking {
    fn has(&self, member: i64, answers: &[Account]) -> &Self {
        self.script
            .lock()
            .unwrap()
            .accounts
            .insert(member, answers.iter().cloned().collect());
        self
    }

    fn bank(&self, number: &'static str, answer: Bank) -> &Self {
        self.script.lock().unwrap().bank.insert(number, answer);
        self
    }

    fn bank_confirms(&self, number: &'static str) -> &Self {
        self.script.lock().unwrap().bank.remove(number);
        self
    }

    fn calls(&self) -> Vec<String> {
        self.script.lock().unwrap().calls.clone()
    }

    async fn start(&self) -> Url {
        url(serve(
            Router::new()
                .route("/banking/account/{member}", get(account))
                .route("/banking/info", post(info))
                .with_state(self.clone()),
        )
        .await)
    }
}

async fn account(State(banking): State<Banking>, Path(member): Path<String>) -> Response {
    let id: i64 = member.parse().unwrap();
    let (answer, together, registers) = {
        let mut script = banking.script.lock().unwrap();
        script.calls.push(format!("GET account {member}"));
        let answers = script.accounts.entry(id).or_default();
        let answer = if answers.len() > 1 {
            answers.pop_front().unwrap()
        } else {
            answers.front().cloned().unwrap_or(Account::Missing)
        };
        let registers = script
            .registers_while_asked
            .take_if(|(registering, _, _)| *registering == id);
        (answer, script.asked_together.pop(), registers)
    };
    if let Some(together) = together {
        together.wait().await;
    }
    if let Some((_, membership, number)) = registers {
        banking.has(id, &[Account::Registered(number)]);
        let told = reqwest::Client::new()
            .put(format!(
                "{membership}/memberships/{member}/confirmed-bank-account"
            ))
            .header("x-jaypay-service", "banking-service")
            .send()
            .await
            .unwrap();
        assert_eq!(told.status(), StatusCode::OK);
    }
    let registered = |number: &str, valid: bool| {
        Json(json!({
            "registeredBankAccountId": "1",
            "membershipId": member,
            "bankName": "Jay Bank",
            "bankAccountNumber": number,
            "linkedStatusIsValid": valid,
            "aggregateIdentifier": null,
        }))
        .into_response()
    };
    let missing = || {
        (
            Status::NOT_FOUND,
            Json(json!({
                "error": "BANK_ACCOUNT_NOT_FOUND",
                "message": format!("No bank account is registered for the member {member}."),
            })),
        )
            .into_response()
    };
    match answer {
        Account::Missing => missing(),
        Account::Registered(number) => registered(number, true),
        Account::NotValid(number) => registered(number, false),
        Account::Says(answered) => {
            (Status::OK, [("content-type", "application/json")], answered).into_response()
        }
        Account::Fails => Status::SERVICE_UNAVAILABLE.into_response(),
        Account::NoSuchRoute => Status::NOT_FOUND.into_response(),
        Account::MissingAfter(delay) => {
            sleep(delay).await;
            missing()
        }
    }
}

async fn info(State(banking): State<Banking>, Json(asked): Json<Value>) -> Response {
    let number = asked["bankAccountNumber"].as_str().unwrap().to_owned();
    let answer = {
        let mut script = banking.script.lock().unwrap();
        script.calls.push(format!("POST info {number}"));
        script.bank.get(number.as_str()).copied()
    };
    let answered = |valid: bool, code: Option<&str>| {
        Json(json!({
            "bankName": asked["bankName"],
            "bankAccountNumber": number,
            "valid": valid,
            "refusalCode": code,
        }))
        .into_response()
    };
    match answer {
        None => answered(true, None),
        Some(Bank::Refuses(code)) => answered(false, Some(code)),
        Some(Bank::Fails) => Status::SERVICE_UNAVAILABLE.into_response(),
    }
}

struct Check {
    service: Membership,
    banking: Banking,
    checks: String,
}

async fn checks_of(service: &Membership, banking: &Url) -> String {
    let client =
        HttpClient::new(membership_service::NAME, Metrics::default(), TEST_TIMEOUT).unwrap();
    let router = membership_service::members_of_before(
        service.postgres.database().await,
        client,
        banking.clone(),
    );
    format!("http://{}", serve(router).await)
}

impl Check {
    async fn start() -> (Self, Url) {
        let service = Membership::start().await;
        let banking = Banking::default();
        let at = banking.start().await;
        let checks = checks_of(&service, &at).await;
        (
            Self {
                service,
                banking,
                checks,
            },
            at,
        )
    }

    async fn member(&self, id: i64, valid: bool) {
        self.service
            .insert(id, Some("Kim"), "Seoul", valid, false)
            .await;
    }

    async fn count(&self, query: &str) -> (StatusCode, Value) {
        self.service
            .send(
                self.service
                    .client()
                    .get(format!("{}{CHECKS}{query}", self.checks))
                    .header("x-jaypay-staff", STAFF),
            )
            .await
    }

    async fn turn_off(&self, query: &str) -> (StatusCode, Value) {
        turn_off_at(&self.service, &self.checks, query).await
    }

    async fn valid(&self, id: i64) -> bool {
        self.service.stored(id).await.unwrap().is_valid
    }

    async fn changes_of_valid(&self, id: i64) -> Vec<Change> {
        sqlx::query_as(
            "SELECT value_before, value_after, changed_by, staff, reason_code, reason, reference \
             FROM membership_change WHERE membership_id = $1 AND field = 'VALID' ORDER BY change_id",
        )
        .bind(id)
        .fetch_all(self.service.database.pool())
        .await
        .unwrap()
    }

    async fn changes(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM membership_change")
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }
}

async fn turn_off_at(service: &Membership, checks: &str, query: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{checks}{CHECKS}{query}"))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", STAFF)
                .body(asked()),
        )
        .await
}

fn asked() -> String {
    json!({ "reasonCode": "OTHER", "reason": NOTE, "reference": REFERENCE }).to_string()
}

type Change = (
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn turned(valid: bool, finding: &str) -> Change {
    (
        Some((!valid).to_string()),
        Some(valid.to_string()),
        "STAFF".to_owned(),
        Some(STAFF.to_owned()),
        Some("OTHER".to_owned()),
        Some(format!("{finding}: {NOTE}")),
        Some(REFERENCE.to_owned()),
    )
}

fn found(member: i64, finding: &str, valid: bool) -> Value {
    json!({ "membershipId": member.to_string(), "finding": finding, "valid": valid })
}

async fn every_kind_of_member(check: &Check) {
    for member in 1..=9 {
        check.member(member, true).await;
    }
    check.member(10, false).await;
    check
        .banking
        .has(1, &[Account::Registered("1001")])
        .has(2, &[Account::Missing])
        .has(3, &[Account::Registered("1003")])
        .has(4, &[Account::Registered("1004")])
        .has(5, &[Account::Registered("1005")])
        .has(6, &[Account::NotValid("1006")])
        .has(7, &[Account::Fails])
        .has(8, &[Account::Registered("1008")])
        .has(9, &[Account::Registered("1009")])
        .bank("1003", Bank::Refuses("NO_SUCH_ACCOUNT"))
        .bank("1004", Bank::Refuses("ACCOUNT_SUSPENDED"))
        .bank("1005", Bank::Refuses("HOLDER_MISMATCH"))
        .bank("1008", Bank::Refuses("A_CODE_OF_A_LATER_RELEASE"))
        .bank("1009", Bank::Fails);
}

fn every_finding(valid_after: bool) -> Value {
    json!([
        found(2, "NO_BANK_ACCOUNT", valid_after),
        found(3, "NO_SUCH_ACCOUNT", valid_after),
        found(4, "ACCOUNT_SUSPENDED", valid_after),
        found(5, "HOLDER_MISMATCH", valid_after),
        found(6, "NO_BANK_ACCOUNT", valid_after),
        found(7, "NOT_ANSWERED", true),
        found(8, "NOT_ANSWERED", true),
        found(9, "NOT_ANSWERED", true),
    ])
}

#[tokio::test]
async fn the_count_names_every_valid_member_the_check_would_turn_off_and_changes_nothing() {
    let (check, _) = Check::start().await;
    every_kind_of_member(&check).await;
    let changes_before = check.changes().await;

    let (status, counted) = check.count("").await;

    assert_eq!(status, StatusCode::OK, "{counted}");
    assert_eq!(
        counted,
        json!({
            "checked": 9,
            "confirmed": 1,
            "withoutABankAccount": 2,
            "refusedByTheBank": 3,
            "notAnswered": 3,
            "turnedOff": 0,
            "validAgain": 0,
            "members": every_finding(true),
            "nextAfter": null,
        })
    );
    for member in 1..=9 {
        assert!(check.valid(member).await, "member {member}");
    }
    assert!(!check.valid(10).await);
    assert_eq!(check.changes().await, changes_before);
    assert!(
        check
            .banking
            .calls()
            .iter()
            .all(|call| call.starts_with("GET account ") || call.starts_with("POST info ")),
        "{:?}",
        check.banking.calls()
    );
    assert!(!check.banking.calls().contains(&"GET account 10".to_owned()));
}

#[tokio::test]
async fn an_answer_of_banking_that_does_not_say_whether_the_account_is_valid_turns_nobody_off() {
    let (check, _) = Check::start().await;
    let unread = [
        "{}",
        r#"{"bankName":"Jay Bank","bankAccountNumber":"2002"}"#,
        r#"{"bankName":"Jay Bank","linkedStatusIsValid":true}"#,
        r#"{"bankName":"Jay Bank","bankAccountNumber":" ","linkedStatusIsValid":true}"#,
        r#"{"bankName":"Jay Bank","bankAccountNumber":"2005","linkedStatusIsValid":null}"#,
        "[]",
    ];
    for (member, answered) in (1..).zip(unread) {
        check.member(member, true).await;
        check.banking.has(member, &[Account::Says(answered)]);
    }
    check.member(7, true).await;
    check
        .banking
        .has(7, &[Account::Says(r#"{"linkedStatusIsValid":false}"#)]);

    let (status, checked) = check.turn_off("").await;

    assert_eq!(status, StatusCode::OK, "{checked}");
    assert_eq!(checked["notAnswered"], 6, "{checked}");
    assert_eq!(checked["withoutABankAccount"], 1, "{checked}");
    assert_eq!(checked["turnedOff"], 1, "{checked}");
    for member in 1..=6 {
        assert!(check.valid(member).await, "member {member}");
    }
    assert!(!check.valid(7).await);
    assert_eq!(
        checked["members"],
        json!([
            found(1, "NOT_ANSWERED", true),
            found(2, "NOT_ANSWERED", true),
            found(3, "NOT_ANSWERED", true),
            found(4, "NOT_ANSWERED", true),
            found(5, "NOT_ANSWERED", true),
            found(6, "NOT_ANSWERED", true),
            found(7, "NO_BANK_ACCOUNT", false),
        ])
    );
}

#[tokio::test]
async fn the_check_turns_off_a_member_without_a_confirmed_account_and_a_second_run_records_nothing_more()
 {
    let (check, _) = Check::start().await;
    every_kind_of_member(&check).await;

    let (status, first) = check.turn_off("").await;
    let (again, second) = check.turn_off("").await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        first,
        json!({
            "checked": 9,
            "confirmed": 1,
            "withoutABankAccount": 2,
            "refusedByTheBank": 3,
            "notAnswered": 3,
            "turnedOff": 5,
            "validAgain": 0,
            "members": every_finding(false),
            "nextAfter": null,
        })
    );
    assert_eq!(again, StatusCode::OK, "{second}");
    assert_eq!(
        second,
        json!({
            "checked": 4,
            "confirmed": 1,
            "withoutABankAccount": 0,
            "refusedByTheBank": 0,
            "notAnswered": 3,
            "turnedOff": 0,
            "validAgain": 0,
            "members": [
                found(7, "NOT_ANSWERED", true),
                found(8, "NOT_ANSWERED", true),
                found(9, "NOT_ANSWERED", true),
            ],
            "nextAfter": null,
        })
    );
    for (member, finding) in [
        (2, "NO_BANK_ACCOUNT"),
        (3, "NO_SUCH_ACCOUNT"),
        (4, "ACCOUNT_SUSPENDED"),
        (5, "HOLDER_MISMATCH"),
        (6, "NO_BANK_ACCOUNT"),
    ] {
        assert!(!check.valid(member).await, "member {member}");
        assert_eq!(
            check.changes_of_valid(member).await,
            [turned(false, finding)],
            "member {member}"
        );
    }
    for member in [1, 7, 8, 9] {
        assert!(check.valid(member).await, "member {member}");
        assert_eq!(check.changes_of_valid(member).await, [], "member {member}");
    }
    let stored = check.service.stored(2).await.unwrap();
    assert_eq!(stored.name.as_deref(), Some("Kim"));
    assert_eq!(stored.address.as_deref(), Some("Seoul"));
    assert!(!stored.is_corp);
}

#[tokio::test]
async fn a_member_banking_did_not_answer_about_stays_valid_and_is_turned_off_by_the_run_after_the_answer()
 {
    let (check, _) = Check::start().await;
    for member in [7, 8, 9] {
        check.member(member, true).await;
    }
    check
        .banking
        .has(7, &[Account::Fails, Account::Missing])
        .has(8, &[Account::NoSuchRoute, Account::Registered("1008")])
        .has(9, &[Account::Registered("1009")])
        .bank("1009", Bank::Fails);

    let (_, first) = check.turn_off("").await;
    let valid_after_the_first = [
        check.valid(7).await,
        check.valid(8).await,
        check.valid(9).await,
    ];
    check
        .banking
        .bank("1009", Bank::Refuses("ACCOUNT_SUSPENDED"));
    let (_, second) = check.turn_off("").await;

    assert_eq!(first["notAnswered"], 3, "{first}");
    assert_eq!(first["turnedOff"], 0, "{first}");
    assert_eq!(valid_after_the_first, [true, true, true]);
    assert_eq!(second["turnedOff"], 2, "{second}");
    assert_eq!(second["confirmed"], 1, "{second}");
    assert!(!check.valid(7).await);
    assert!(check.valid(8).await);
    assert!(!check.valid(9).await);
    assert_eq!(
        check.changes_of_valid(9).await,
        [turned(false, "ACCOUNT_SUSPENDED")]
    );
}

#[tokio::test]
async fn the_check_goes_page_by_page_and_a_run_cut_off_in_the_middle_ends_the_same_when_it_is_asked_again()
 {
    let (check, _) = Check::start().await;
    for member in 1..=5 {
        check.member(member, true).await;
    }
    check.banking.has(
        3,
        &[
            Account::MissingAfter(Duration::from_millis(700)),
            Account::Missing,
        ],
    );

    let (_, first_page) = check.turn_off("?size=2").await;
    let cut_off = check
        .service
        .client()
        .post(format!("{}{CHECKS}?after=2&size=3", check.checks))
        .header("content-type", "application/json")
        .header("x-jaypay-staff", STAFF)
        .timeout(Duration::from_millis(200))
        .body(asked())
        .send()
        .await;
    sleep(Duration::from_millis(900)).await;
    let valid_after_the_cut = [
        check.valid(3).await,
        check.valid(4).await,
        check.valid(5).await,
    ];
    let (_, from_the_start) = check.turn_off("?size=2").await;
    let (_, rest) = check.turn_off("?size=200").await;

    assert_eq!(first_page["turnedOff"], 2, "{first_page}");
    assert_eq!(first_page["nextAfter"], "2", "{first_page}");
    assert!(cut_off.is_err(), "{cut_off:?}");
    assert_eq!(valid_after_the_cut, [true, true, true]);
    assert_eq!(from_the_start["checked"], 2, "{from_the_start}");
    assert_eq!(from_the_start["turnedOff"], 2, "{from_the_start}");
    assert_eq!(from_the_start["nextAfter"], "4", "{from_the_start}");
    assert_eq!(rest["checked"], 1, "{rest}");
    assert_eq!(rest["nextAfter"], Value::Null, "{rest}");
    for member in 1..=5 {
        assert!(!check.valid(member).await, "member {member}");
        assert_eq!(
            check.changes_of_valid(member).await,
            [turned(false, "NO_BANK_ACCOUNT")],
            "member {member}"
        );
    }
}

#[tokio::test]
async fn two_instances_that_check_the_same_member_at_once_record_one_change() {
    let (check, banking) = Check::start().await;
    let other_instance = checks_of(&check.service, &banking).await;
    check.member(1, true).await;
    let together = Arc::new(Barrier::new(2));
    check.banking.script.lock().unwrap().asked_together = vec![together.clone(), together];

    let (one, other) = tokio::join!(
        check.turn_off(""),
        turn_off_at(&check.service, &other_instance, "")
    );

    assert_eq!(one.0, StatusCode::OK, "{}", one.1);
    assert_eq!(other.0, StatusCode::OK, "{}", other.1);
    assert_eq!(
        one.1["turnedOff"].as_i64().unwrap() + other.1["turnedOff"].as_i64().unwrap(),
        1,
        "{} {}",
        one.1,
        other.1
    );
    assert!(!check.valid(1).await);
    assert_eq!(
        check.changes_of_valid(1).await,
        [turned(false, "NO_BANK_ACCOUNT")]
    );
}

#[tokio::test]
async fn a_member_who_registers_an_account_while_the_check_asks_is_valid_when_the_check_ends() {
    let (check, _) = Check::start().await;
    check.member(1, true).await;
    check.banking.script.lock().unwrap().registers_while_asked =
        Some((1, check.service.service.clone(), "1001"));

    let (status, answer) = check.turn_off("").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["turnedOff"], 1, "{answer}");
    assert_eq!(answer["validAgain"], 1, "{answer}");
    assert_eq!(
        answer["members"],
        json!([found(1, "NO_BANK_ACCOUNT", true)])
    );
    assert!(check.valid(1).await);
    assert_eq!(
        check.changes_of_valid(1).await,
        [
            turned(false, "NO_BANK_ACCOUNT"),
            turned(true, "BANK_ACCOUNT_CONFIRMED_ON_THE_SECOND_CHECK"),
        ]
    );
}

#[tokio::test]
async fn a_member_who_registers_while_the_check_asks_and_whose_second_check_is_not_answered_is_valid_after_the_next_notice()
 {
    let (check, _) = Check::start().await;
    check.member(1, true).await;
    check.banking.script.lock().unwrap().registers_while_asked =
        Some((1, check.service.service.clone(), "1001"));
    check.banking.bank("1001", Bank::Fails);

    let (_, answer) = check.turn_off("").await;
    let valid_after_the_check = check.valid(1).await;
    let (told, _) = check
        .service
        .send(
            check
                .service
                .client()
                .put(format!(
                    "{}/memberships/1/confirmed-bank-account",
                    check.service.service
                ))
                .header("x-jaypay-service", "banking-service"),
        )
        .await;
    check.banking.bank_confirms("1001");
    let (_, after) = check.turn_off("").await;

    assert_eq!(answer["turnedOff"], 1, "{answer}");
    assert_eq!(answer["validAgain"], 0, "{answer}");
    assert!(!valid_after_the_check);
    assert_eq!(told, StatusCode::OK);
    assert!(check.valid(1).await);
    assert_eq!(after["confirmed"], 1, "{after}");
    assert_eq!(after["turnedOff"], 0, "{after}");
    assert_eq!(check.changes_of_valid(1).await.len(), 2);
}

#[tokio::test]
async fn only_a_named_staff_member_with_a_reason_starts_the_check_and_a_refused_request_asks_nothing()
 {
    let (check, _) = Check::start().await;
    check.member(1, true).await;
    let path = format!("{}{CHECKS}", check.checks);
    let client = check.service.client();

    let (count_by_a_service, _) = check.service.send(client.get(&path)).await;
    let (by_a_service, refused) = check
        .service
        .send(
            client
                .post(&path)
                .header("content-type", "application/json")
                .body(asked()),
        )
        .await;
    let (from_the_site, _) = check
        .service
        .send(
            client
                .post(&path)
                .header("content-type", "application/json")
                .header("x-jaypay-customer-site", "true")
                .header("x-jaypay-member-id", "1")
                .header("x-jaypay-staff", STAFF)
                .body(asked()),
        )
        .await;
    let (without_a_reason, no_reason) = check
        .service
        .send(
            client
                .post(&path)
                .header("content-type", "application/json")
                .header("x-jaypay-staff", STAFF)
                .body("{}"),
        )
        .await;
    let (bad_page, page_refused) = check.turn_off("?size=0").await;
    let (bad_count, _) = check.count("?after=kim").await;

    assert_eq!(count_by_a_service, StatusCode::FORBIDDEN);
    assert_eq!(by_a_service, StatusCode::FORBIDDEN);
    assert_eq!(refused["error"], "STAFF_NOT_NAMED", "{refused}");
    assert_eq!(from_the_site, StatusCode::FORBIDDEN);
    assert_eq!(without_a_reason, StatusCode::BAD_REQUEST);
    assert_eq!(no_reason["error"], "REVIEW_REASON_REQUIRED", "{no_reason}");
    assert_eq!(bad_page, StatusCode::BAD_REQUEST);
    assert_refused(
        &page_refused,
        "INVALID_QUEUE_PAGE",
        "Send size as a whole number from 1 to 200 and after as the nextAfter of the page before.",
    );
    assert_eq!(bad_count, StatusCode::BAD_REQUEST);
    assert!(check.valid(1).await);
    assert_eq!(check.banking.calls(), Vec::<String>::new());
}
