use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::http_client::Url;
use serde_json::{Value, json};

use super::{serve, url};

#[derive(Default)]
pub struct Ledger {
    pub next_member: i64,
    pub invalid: HashSet<String>,
    pub unknown: HashSet<String>,
    pub membership_failing: HashSet<String>,
    pub credit_refused: HashSet<String>,
    pub money_silent: HashSet<String>,
    pub not_postable: HashSet<String>,
    pub applied_then_not_postable: HashSet<String>,
    pub refunds_not_postable: bool,
    pub refund_unknown: HashSet<String>,
    pub refund_refused: Option<Value>,
    pub refund_silent: bool,
    pub balances: HashMap<String, i64>,
    pub money_results: HashMap<String, String>,
    pub succeeded_decreases: HashMap<String, (String, i64)>,
    pub unanswered: HashMap<String, i32>,
    pub failing: HashMap<String, i32>,
    pub money_calls: Vec<String>,
    pub membership_calls: Vec<String>,
    pub invalid_accounts: HashSet<String>,
    pub unchecked_accounts: HashSet<String>,
    pub refused_accounts: HashSet<String>,
    pub silent_accounts: HashSet<String>,
    pub failing_accounts: HashSet<String>,
    pub redirect_next_transfer: bool,
    pub transfer_results: HashMap<String, String>,
    pub asked: Vec<Value>,
    pub landed: HashMap<String, Value>,
    pub bank_transfer_debits: HashSet<String>,
    pub ledger_silent: HashSet<String>,
    pub debited_members: HashMap<String, String>,
    pub confirmed_transfers: Vec<String>,
    pub voids_silent: bool,
    pub void_calls: Vec<String>,
    pub cancels_unanswered: bool,
    pub close_calls: Vec<String>,
    pub closings: Vec<String>,
    pub closed_by_hand: HashSet<String>,
    pub accounts_the_bank_is_silent_about: HashSet<String>,
    pub asked_without_an_answer: HashSet<String>,
    pub refused_but_moved_accounts: HashSet<String>,
    pub inquiry_answers: HashMap<String, String>,
    pub inquiries_silent: bool,
    pub inquired: Vec<String>,
    pub never_received: HashSet<String>,
    pub alone_actions: Vec<(String, String, i64)>,
    pub alone_book_down: bool,
    pub refunds_ahead_of_bank: Vec<String>,
    pub bank_claim_answers: Vec<(String, bool)>,
    pub bank_claims_down: bool,
    pub bank_claim_recoveries: Vec<Value>,
    pub bank_claim_recoveries_lost: usize,
}

#[derive(Clone, Default)]
pub struct JayPay(Arc<Mutex<Ledger>>);

impl JayPay {
    pub fn with<R>(&self, change: impl FnOnce(&mut Ledger) -> R) -> R {
        change(&mut self.0.lock().unwrap())
    }

    pub fn member_with_balance(&self, balance: i64) -> String {
        self.with(|ledger| {
            ledger.next_member += 1;
            let member = (9000 + ledger.next_member).to_string();
            ledger.balances.insert(member.clone(), balance);
            member
        })
    }

    pub fn new_member_id(&self) -> String {
        self.with(|ledger| {
            ledger.next_member += 1;
            (9000 + ledger.next_member).to_string()
        })
    }

    pub fn balance(&self, member: &str) -> i64 {
        self.with(|ledger| ledger.balances[member])
    }

    pub fn unanswered(&self, suffix: &str, times: i32) {
        self.with(|ledger| ledger.unanswered.insert(suffix.to_owned(), times));
    }

    pub fn failing(&self, suffix: &str, times: i32) {
        self.with(|ledger| ledger.failing.insert(suffix.to_owned(), times));
    }

    pub fn money_calls(&self) -> Vec<String> {
        self.with(|ledger| ledger.money_calls.clone())
    }

    pub fn membership_calls(&self) -> Vec<String> {
        self.with(|ledger| ledger.membership_calls.clone())
    }

    pub fn confirmed_transfers(&self) -> Vec<String> {
        self.with(|ledger| ledger.confirmed_transfers.clone())
    }

    pub fn transfers_to(&self, account: &str) -> Vec<Value> {
        self.with(|ledger| {
            ledger
                .landed
                .values()
                .filter(|transfer| transfer["toBankAccountNumber"] == account)
                .cloned()
                .collect()
        })
    }

    pub fn asked_ids(&self, account: &str) -> Vec<String> {
        self.with(|ledger| {
            ledger
                .asked
                .iter()
                .filter(|transfer| transfer["toBankAccountNumber"] == account)
                .map(|transfer| transfer["requestId"].as_str().unwrap().to_owned())
                .collect()
        })
    }

    pub fn inquired(&self, request_id: &str) -> usize {
        self.with(|ledger| {
            ledger
                .inquired
                .iter()
                .filter(|inquired| *inquired == request_id)
                .count()
        })
    }

    pub fn answers_inquiries_about(&self, account: &str, outcome: &str) {
        self.with(|ledger| {
            ledger
                .inquiry_answers
                .insert(account.to_owned(), outcome.to_owned())
        });
    }

    pub async fn start(&self) -> Url {
        let router = Router::new()
            .route("/memberships/{member}", get(membership))
            .route("/money/decrease", post(decrease))
            .route("/money/increase", post(increase))
            .route("/money/increase/void", post(void_increase))
            .route("/money/decrease/void", post(void_decrease))
            .route("/money/refund", post(refund))
            .route("/ledger/transfers/confirm", post(confirm))
            .route("/ledger/staff-alone-actions", post(alone_action))
            .route("/ledger/bank-claims/answer", post(answer_bank_claim))
            .route("/ledger/bank-claims/recover", post(recover_bank_claim))
            .route("/banking/info", post(banking_info))
            .route("/banking/firmbanking/request", post(firmbanking))
            .route("/banking/firmbanking/void", post(void_transfer))
            .route(
                "/banking/firmbanking/close-as-not-paid",
                post(close_transfer_as_not_paid),
            )
            .route("/banking/firmbanking/inquire", post(inquire))
            .with_state(self.clone());
        url(serve(router).await)
    }
}

fn respond(status: u16, body: impl Into<String>) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", "application/json")],
        body.into(),
    )
        .into_response()
}

fn read(body: &Bytes) -> Value {
    serde_json::from_slice(body).unwrap()
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

async fn membership(State(jaypay): State<JayPay>, Path(member): Path<String>) -> Response {
    jaypay.with(|ledger| {
        ledger.membership_calls.push(member.clone());
        if ledger.unknown.contains(&member) {
            return respond(404, "");
        }
        if ledger.membership_failing.contains(&member) {
            return respond(503, "");
        }
        respond(
            200,
            json!({"membershipId": member, "name": "Member", "email": "member@example.com", "address": "Seocho", "valid": !ledger.invalid.contains(&member), "corp": false}).to_string(),
        )
    })
}

async fn decrease(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    change_money(&jaypay, &read(&body), -1)
}

async fn increase(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    change_money(&jaypay, &read(&body), 1)
}

fn change_money(jaypay: &JayPay, change: &Value, sign: i64) -> Response {
    jaypay.with(|ledger| {
        let request_id = text(&change["requestId"]);
        let member = text(&change["targetMembershipId"]);
        let amount = change["amount"].as_i64().unwrap();
        ledger
            .debited_members
            .insert(request_id.clone(), member.clone());
        if change["bankTransfer"].as_bool().unwrap_or(false) {
            ledger.bank_transfer_debits.insert(request_id.clone());
        }
        if ledger.money_silent.contains(&member) {
            ledger.money_calls.push(request_id);
            return respond(500, r#"{"status":500}"#);
        }
        if ledger.not_postable.contains(&member) && !ledger.money_results.contains_key(&request_id)
        {
            ledger.money_calls.push(request_id.clone());
            return not_postable(&request_id);
        }
        let answered = answer(ledger, &request_id, |ledger, id| {
            apply(ledger, id, &member, sign, amount)
        });
        if ledger.applied_then_not_postable.remove(&member) {
            return not_postable(&request_id);
        }
        answered
    })
}

fn voiding(id: &str, outcome: &str) -> Response {
    respond(
        200,
        json!({"requestId": id, "outcome": outcome}).to_string(),
    )
}

fn not_postable(entry_key: &str) -> Response {
    respond(
        500,
        json!({"error": "ENTRY_NOT_POSTABLE", "message": "The entry cannot be posted.", "entryKey": entry_key, "reason": "NOT_BALANCED"}).to_string(),
    )
}

async fn void_decrease(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    void_change(&jaypay, &read(&body), 2)
}

async fn void_increase(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    void_change(&jaypay, &read(&body), 1)
}

fn void_change(jaypay: &JayPay, asked: &Value, change_type: i64) -> Response {
    jaypay.with(|ledger| {
        let id = text(&asked["requestId"]);
        ledger.void_calls.push(id.clone());
        if ledger.voids_silent {
            return respond(503, "");
        }
        let stored = ledger
            .money_results
            .get(&id)
            .map(|result| read(&Bytes::from(result.clone()))["moneyChangingResultStatus"].clone());
        let outcome = match stored.as_ref().and_then(Value::as_i64) {
            Some(1) => "APPLIED",
            Some(2) => "FAILED",
            Some(_) => "VOIDED",
            None => {
                ledger.money_results.insert(
                    id.clone(),
                    json!({"moneyChangingRequestId": id, "moneyChangingType": change_type, "moneyChangingResultStatus": 4, "amount": asked["amount"]}).to_string(),
                );
                "VOIDED"
            }
        };
        voiding(&id, outcome)
    })
}

fn recorded(ledger: &mut Ledger, call: &str, request: &Value) {
    let id = text(&request["requestId"]);
    let closed = format!("{call} {id} ");
    if ledger
        .closings
        .iter()
        .any(|closing| closing.starts_with(&closed))
    {
        return;
    }
    let staff = request["staff"].as_str().unwrap_or("SYSTEM");
    ledger.closings.push(format!(
        "{closed}{staff} {} {} {}",
        text(&request["reasonCode"]),
        text(&request["reason"]),
        text(&request["reference"])
    ));
}

async fn void_transfer(State(jaypay): State<JayPay>, headers: HeaderMap, body: Bytes) -> Response {
    let request = read(&body);
    let id = text(&request["requestId"]);
    jaypay.with(|ledger| {
        ledger.void_calls.push(id.clone());
        if ledger.voids_silent {
            return respond(503, "");
        }
        if headers.contains_key("x-jaypay-staff") {
            return respond(403, r#"{"error":"STAFF_HEADER_NOT_FROM_GATEWAY"}"#);
        }
        recorded(ledger, "void", &request);
        let outcome = match ledger.transfer_results.get(&id).map(String::as_str) {
            Some("SUCCEEDED" | REFUSED_BUT_MOVED) => "APPLIED",
            Some("FAILED") => "FAILED",
            Some(_) => "VOIDED",
            None if ledger.cancels_unanswered && ledger.asked_without_an_answer.contains(&id) => {
                "BANK_ANSWER_UNKNOWN"
            }
            None => {
                ledger.asked_without_an_answer.remove(&id);
                ledger
                    .transfer_results
                    .insert(id.clone(), "CANCELLED".to_owned());
                "VOIDED"
            }
        };
        voiding(&id, outcome)
    })
}

async fn close_transfer_as_not_paid(
    State(jaypay): State<JayPay>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request = read(&body);
    let id = text(&request["requestId"]);
    jaypay.with(|ledger| {
        ledger.close_calls.push(id.clone());
        if headers.contains_key("x-jaypay-staff") {
            return respond(403, r#"{"error":"STAFF_HEADER_NOT_FROM_GATEWAY"}"#);
        }
        if request["staff"].as_str().is_none() {
            return respond(403, r#"{"error":"STAFF_NOT_NAMED"}"#);
        }
        recorded(ledger, "close-as-not-paid", &request);
        let outcome = match ledger.transfer_results.get(&id).map(String::as_str) {
            Some("SUCCEEDED" | REFUSED_BUT_MOVED) => "APPLIED",
            Some("FAILED") => "FAILED",
            Some(_) => "VOIDED",
            None if ledger.asked_without_an_answer.contains(&id) => {
                ledger.closed_by_hand.insert(id.clone());
                "CLOSED_AS_NOT_PAID"
            }
            None => {
                ledger
                    .transfer_results
                    .insert(id.clone(), "CANCELLED".to_owned());
                "VOIDED"
            }
        };
        voiding(&id, outcome)
    })
}

async fn alone_action(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let action = read(&body);
    jaypay.with(|ledger| {
        if ledger.alone_book_down {
            return respond(503, r#"{"status":503}"#);
        }
        let staff = text(&action["staff"]);
        let key = format!(
            "{}:{}:{}:{staff}",
            text(&action["service"]),
            text(&action["action"]),
            text(&action["subject"])
        );
        let total_before: i64 = ledger
            .alone_actions
            .iter()
            .filter(|(by, earlier, _)| *by == staff && *earlier != key)
            .map(|(_, _, amount)| amount)
            .sum();
        let earlier = ledger.alone_actions.iter().any(|(_, at, _)| *at == key);
        let recorded = earlier || total_before <= action["limit"].as_i64().unwrap();
        if recorded && !earlier {
            ledger
                .alone_actions
                .push((staff, key, action["amount"].as_i64().unwrap()));
        }
        respond(
            200,
            json!({"recorded": recorded, "totalBefore": total_before}).to_string(),
        )
    })
}

async fn answer_bank_claim(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let answer = read(&body);
    jaypay.with(|ledger| {
        if ledger.bank_claims_down {
            return respond(503, r#"{"status":503}"#);
        }
        let request_id = text(&answer["requestId"]);
        let paid = answer["bankPaid"].as_bool().unwrap();
        ledger.bank_claim_answers.push((request_id.clone(), paid));
        let status = if paid { "RECOVERABLE" } else { "SETTLED" };
        respond(
            200,
            json!({"requestId": request_id, "status": status}).to_string(),
        )
    })
}

async fn recover_bank_claim(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let recovery = read(&body);
    jaypay.with(|ledger| {
        if ledger.bank_claim_recoveries_lost > 0 {
            ledger.bank_claim_recoveries_lost -= 1;
            return respond(503, r#"{"status":503}"#);
        }
        let request_id = text(&recovery["requestId"]);
        if !ledger
            .bank_claim_answers
            .contains(&(request_id.clone(), true))
        {
            return respond(409, r#"{"error":"BANK_CLAIM_NOT_RECOVERABLE"}"#);
        }
        ledger.bank_claim_recoveries.push(recovery.clone());
        respond(
            200,
            json!({"requestId": request_id, "status": "RECOVERED"}).to_string(),
        )
    })
}

async fn refund(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let refund = read(&body);
    jaypay.with(|ledger| {
        let request_id = text(&refund["requestId"]);
        if refund["aheadOfBank"] == json!(true) {
            ledger.refunds_ahead_of_bank.push(request_id.clone());
        }
        if ledger.refunds_not_postable {
            ledger.money_calls.push(request_id.clone());
            return not_postable(&request_id);
        }
        if ledger.refund_silent {
            ledger.money_calls.push(request_id);
            return respond(503, "");
        }
        if let Some(refused) = &ledger.refund_refused {
            let refused = refused.to_string();
            ledger.money_calls.push(request_id);
            return respond(409, refused);
        }
        let decrease = ledger
            .succeeded_decreases
            .get(&text(&refund["refundedRequestId"]))
            .cloned();
        let Some((member, amount)) = decrease else {
            ledger.money_calls.push(request_id);
            return respond(409, r#"{"error":"NOT_REFUNDABLE","message":"no decrease"}"#);
        };
        if ledger.refund_unknown.contains(&member) {
            ledger.money_calls.push(request_id);
            return respond(404, r#"{"status":404,"error":"Not Found"}"#);
        }
        answer(ledger, &request_id, |ledger, id| {
            *ledger.balances.entry(member.clone()).or_default() += amount;
            json!({"moneyChangingRequestId": id, "moneyChangingType": 1, "moneyChangingResultStatus": 1, "amount": amount}).to_string()
        })
    })
}

fn take(rules: &mut HashMap<String, i32>, request_id: &str) -> bool {
    rules.iter_mut().any(|(suffix, times)| {
        if request_id.ends_with(suffix.as_str()) {
            *times -= 1;
            *times >= 0
        } else {
            false
        }
    })
}

fn answer(
    ledger: &mut Ledger,
    request_id: &str,
    first_result: impl FnOnce(&mut Ledger, &str) -> String,
) -> Response {
    ledger.money_calls.push(request_id.to_owned());
    if take(&mut ledger.failing, request_id) {
        return respond(500, r#"{"status":500}"#);
    }
    let result = match ledger.money_results.get(request_id) {
        Some(result) => result.clone(),
        None => {
            let result = first_result(ledger, request_id);
            ledger
                .money_results
                .insert(request_id.to_owned(), result.clone());
            result
        }
    };
    if take(&mut ledger.unanswered, request_id) {
        return respond(503, "");
    }
    respond(200, result)
}

fn apply(ledger: &mut Ledger, request_id: &str, member: &str, sign: i64, amount: i64) -> String {
    let changing_type = if sign > 0 { 1 } else { 2 };
    let applied = if ledger.invalid.contains(member) {
        false
    } else if sign > 0 {
        let credited = !ledger.credit_refused.contains(member);
        if credited {
            *ledger.balances.entry(member.to_owned()).or_default() += amount;
        }
        credited
    } else {
        match ledger.balances.get_mut(member) {
            Some(balance) if *balance >= amount => {
                *balance -= amount;
                ledger
                    .succeeded_decreases
                    .insert(request_id.to_owned(), (member.to_owned(), amount));
                true
            }
            _ => false,
        }
    };
    json!({"moneyChangingRequestId": request_id, "moneyChangingType": changing_type, "moneyChangingResultStatus": if applied { 1 } else { 2 }, "amount": amount}).to_string()
}

async fn confirm(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let debit = text(&read(&body)["requestId"]);
    jaypay.with(|ledger| {
        let member = ledger
            .debited_members
            .get(&debit)
            .cloned()
            .unwrap_or_default();
        if ledger.ledger_silent.contains(&member) {
            return respond(503, r#"{"status":503}"#);
        }
        if !ledger.confirmed_transfers.contains(&debit) {
            ledger.confirmed_transfers.push(debit.clone());
        }
        respond(200, json!({"requestId": debit}).to_string())
    })
}

async fn banking_info(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let account = read(&body);
    let number = text(&account["bankAccountNumber"]);
    jaypay.with(|ledger| {
        if ledger.unchecked_accounts.contains(&number) {
            return respond(
                503,
                json!({
                    "error": "BANK_ACCOUNT_NOT_CONFIRMED",
                    "message": "The bank account could not be checked, so nothing changed. Send the same request again.",
                })
                .to_string(),
            );
        }
        let refused = ledger.invalid_accounts.contains(&number);
        respond(
            200,
            json!({
                "bankName": account["bankName"],
                "bankAccountNumber": number,
                "valid": !refused,
                "refusalCode": refused.then_some("NO_SUCH_ACCOUNT"),
            })
            .to_string(),
        )
    })
}

async fn firmbanking(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let transfer = read(&body);
    jaypay.with(|ledger| {
        ledger.asked.push(transfer.clone());
        if std::mem::take(&mut ledger.redirect_next_transfer) {
            return axum::response::Redirect::temporary("/banking/firmbanking/request")
                .into_response();
        }
        let account = text(&transfer["toBankAccountNumber"]);
        if ledger.failing_accounts.contains(&account) {
            return respond(500, r#"{"status":500}"#);
        }
        let id = text(&transfer["requestId"]);
        let status = match ledger.transfer_results.get(&id) {
            Some(status) if status == "CANCELLED" => "FAILED".to_owned(),
            Some(status) => status.clone(),
            None if ledger.closed_by_hand.contains(&id) => {
                return respond(
                    503,
                    r#"{"error":"TRANSFER_NOT_CONFIRMED","message":"closed as not paid"}"#,
                );
            }
            None if ledger.accounts_the_bank_is_silent_about.contains(&account) => {
                ledger.asked_without_an_answer.insert(id);
                return respond(
                    503,
                    r#"{"error":"TRANSFER_NOT_CONFIRMED","message":"no answer"}"#,
                );
            }
            None => {
                ledger.asked_without_an_answer.remove(&id);
                let status = if ledger.refused_accounts.contains(&account) {
                    "FAILED"
                } else if ledger.refused_but_moved_accounts.contains(&account) {
                    ledger.landed.insert(id.clone(), transfer.clone());
                    REFUSED_BUT_MOVED
                } else {
                    ledger.landed.insert(id.clone(), transfer.clone());
                    "SUCCEEDED"
                };
                ledger
                    .transfer_results
                    .insert(id.clone(), status.to_owned());
                status.to_owned()
            }
        };
        if ledger.silent_accounts.contains(&account) {
            return respond(
                503,
                r#"{"error":"TRANSFER_NOT_CONFIRMED","message":"no answer"}"#,
            );
        }
        let mut answer = bank_said(&status);
        answer["requestId"] = json!(id);
        answer["moneyAmount"] = transfer["moneyAmount"].clone();
        answer["transferStatus"] = json!(if status == REFUSED_BUT_MOVED {
            "SUCCEEDED"
        } else {
            status.as_str()
        });
        respond(200, answer.to_string())
    })
}

pub const REFUSED_BUT_MOVED: &str = "REFUSED_BUT_MOVED";
pub const REFUSAL_CODE: &str = "LIMIT_EXCEEDED";
pub const REFUSAL_MESSAGE: &str = "Daily limit exceeded";

fn bank_said(status: &str) -> Value {
    let refused = json!({
        "bankDecision": "REFUSED",
        "refusalCode": REFUSAL_CODE,
        "refusalMessage": REFUSAL_MESSAGE,
    });
    match status {
        "SUCCEEDED" => json!({"bankDecision": "ACCEPTED", "moneyMoved": true}),
        "FAILED" => {
            let mut said = refused;
            said["moneyMoved"] = json!(false);
            said
        }
        REFUSED_BUT_MOVED => {
            let mut said = refused;
            said["moneyMoved"] = json!(true);
            said
        }
        _ => json!({}),
    }
}

async fn inquire(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let id = text(&read(&body)["requestId"]);
    jaypay.with(|ledger| {
        ledger.inquired.push(id.clone());
        if ledger.inquiries_silent {
            return respond(503, "");
        }
        let asked = ledger
            .asked
            .iter()
            .rev()
            .find(|transfer| text(&transfer["requestId"]) == id)
            .cloned();
        let account = asked
            .as_ref()
            .map(|transfer| text(&transfer["toBankAccountNumber"]));
        let scripted = account
            .as_ref()
            .and_then(|account| ledger.inquiry_answers.get(account).cloned());
        let stored = ledger.transfer_results.get(&id).cloned();
        let outcome = match (scripted, stored.as_deref()) {
            (_, Some("CANCELLED")) => "VOIDED".to_owned(),
            (Some(outcome), _) => outcome,
            (None, Some("SUCCEEDED")) => "APPLIED".to_owned(),
            (None, Some("FAILED")) if ledger.never_received.contains(&id) => {
                "NEVER_RECEIVED".to_owned()
            }
            (None, Some("FAILED")) => "REFUSED".to_owned(),
            (None, Some(other)) => other.to_owned(),
            (None, None)
                if account.as_ref().is_some_and(|account| {
                    ledger.accounts_the_bank_is_silent_about.contains(account)
                }) =>
            {
                "BANK_DID_NOT_ANSWER".to_owned()
            }
            (None, None) if ledger.asked_without_an_answer.contains(&id) => {
                ledger.never_received.insert(id.clone());
                "NEVER_RECEIVED".to_owned()
            }
            (None, None) => "NO_TRANSFER".to_owned(),
        };
        let settled = match outcome.as_str() {
            "APPLIED" => Some("SUCCEEDED"),
            "REFUSED" | "NEVER_RECEIVED" => Some("FAILED"),
            REFUSED_BUT_MOVED => Some(REFUSED_BUT_MOVED),
            _ => None,
        };
        if let Some(settled) = settled
            && stored.is_none()
        {
            ledger.asked_without_an_answer.remove(&id);
            ledger
                .transfer_results
                .insert(id.clone(), settled.to_owned());
            if outcome == "NEVER_RECEIVED" {
                ledger.never_received.insert(id.clone());
            }
            if let (Some(transfer), "SUCCEEDED" | REFUSED_BUT_MOVED) = (asked, settled) {
                ledger.landed.insert(id.clone(), transfer);
            }
        }
        let mut answer = bank_said(settled.unwrap_or_default());
        answer["requestId"] = json!(id);
        answer["outcome"] = json!(outcome);
        respond(200, answer.to_string())
    })
}
