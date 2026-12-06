use std::{
    collections::{HashMap, HashSet},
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
use jaypay_common::http_client::Url;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::sleep;

use super::{serve, url};

pub const BALANCED: &str = r#"{"difference":0,"unbalancedEntries":0,"mismatchedWalletCount":0}"#;

#[derive(Default)]
pub struct Ledger {
    pub next_member: i64,
    pub corporate: HashSet<String>,
    pub invalid: HashSet<String>,
    pub unknown: HashSet<String>,
    pub membership_failing: HashSet<String>,
    pub membership_calls: Vec<String>,
    pub balances: HashMap<String, i64>,
    pub money_silent: HashSet<String>,
    pub fail_next_debit: HashSet<String>,
    pub lose_next_debit_answer: HashSet<String>,
    pub money_results: HashMap<String, String>,
    pub money_calls: Vec<String>,
    pub debits: Vec<Value>,
    pub ledger_silent: HashSet<String>,
    pub ledger_refusing: HashSet<String>,
    pub ledger_refusing_with: HashMap<String, String>,
    pub records_lost: i32,
    pub recorded_payouts: HashMap<String, Value>,
    pub recorded: Vec<String>,
    pub payout_records: Vec<String>,
    pub confirmations_lost: HashSet<String>,
    pub confirmed_payouts: Vec<String>,
    pub settled_elsewhere: HashSet<String>,
    pub reconciliation: Option<(u16, String)>,
    pub reconciliation_delay: Duration,
    pub reconciliation_reads: usize,
    pub accounts: HashMap<String, (String, String)>,
    pub account_failing: HashSet<String>,
    pub account_unreadable: HashSet<String>,
    pub account_lookups: Vec<String>,
    pub refused_accounts: HashSet<String>,
    pub silent_accounts: HashSet<String>,
    pub failing_accounts: HashSet<String>,
    pub refusal_codes: HashMap<String, String>,
    pub moved_despite_refusal: HashSet<String>,
    pub processing_accounts: HashSet<String>,
    pub never_received_accounts: HashSet<String>,
    pub inquiries_unanswered: bool,
    pub inquired: Vec<String>,
    pub transfers: HashMap<String, (Value, String)>,
    pub sent: Vec<String>,
    pub asked: Vec<Value>,
}

#[derive(Clone, Default)]
pub struct JayPay {
    ledger: Arc<Mutex<Ledger>>,
    database: Arc<Mutex<Option<PgPool>>>,
}

impl JayPay {
    pub fn with<R>(&self, change: impl FnOnce(&mut Ledger) -> R) -> R {
        change(&mut self.ledger.lock().unwrap())
    }

    pub fn settles_through(&self, database: PgPool) {
        *self.database.lock().unwrap() = Some(database);
    }

    fn next_member(&self) -> String {
        self.with(|ledger| {
            ledger.next_member += 1;
            (9000 + ledger.next_member).to_string()
        })
    }

    pub fn member_with_balance(&self, balance: i64) -> String {
        let member = self.next_member();
        self.with(|ledger| ledger.balances.insert(member.clone(), balance));
        member
    }

    pub fn merchant(&self) -> String {
        let merchant = self.next_member();
        self.with(|ledger| ledger.corporate.insert(merchant.clone()));
        merchant
    }

    pub fn merchant_with_account(&self, bank: &str, number: &str) -> String {
        let merchant = self.merchant();
        self.with(|ledger| {
            ledger
                .accounts
                .insert(merchant.clone(), (bank.to_owned(), number.to_owned()))
        });
        merchant
    }

    pub fn balance(&self, member: &str) -> i64 {
        self.with(|ledger| ledger.balances[member])
    }

    pub fn money_calls(&self) -> Vec<String> {
        self.with(|ledger| ledger.money_calls.clone())
    }

    pub fn payout_records(&self) -> Vec<String> {
        self.with(|ledger| ledger.payout_records.clone())
    }

    pub fn confirmed_payouts(&self) -> Vec<String> {
        self.with(|ledger| ledger.confirmed_payouts.clone())
    }

    pub fn reconciliation_answers(&self, status: u16, body: &str) {
        self.with(|ledger| ledger.reconciliation = Some((status, body.to_owned())));
    }

    pub fn already_paid(&self, request_id: &str, bank: &str, account: &str, amount: i64) {
        self.with(|ledger| {
            ledger.transfers.insert(
                request_id.to_owned(),
                (
                    json!({"requestId": request_id, "toBankName": bank, "toBankAccountNumber": account, "moneyAmount": amount}),
                    "SUCCEEDED".to_owned(),
                ),
            );
            ledger.sent.push(format!("{account}:{amount} SUCCEEDED"));
        });
    }

    pub fn transfer_becomes(&self, request_id: &str, status: &str) {
        self.with(|ledger| {
            ledger.transfers.get_mut(request_id).unwrap().1 = status.to_owned();
        });
    }

    pub fn inquired(&self) -> Vec<String> {
        self.with(|ledger| ledger.inquired.clone())
    }

    pub fn sent(&self) -> Vec<String> {
        self.with(|ledger| ledger.sent.clone())
    }

    pub fn recorded(&self) -> Vec<String> {
        self.with(|ledger| ledger.recorded.clone())
    }

    pub fn asked_ids(&self) -> Vec<String> {
        self.with(|ledger| {
            ledger
                .asked
                .iter()
                .map(|transfer| transfer["requestId"].as_str().unwrap().to_owned())
                .collect()
        })
    }

    pub fn landed_on(&self, account: &str) -> Vec<String> {
        self.with(|ledger| {
            ledger
                .transfers
                .iter()
                .filter(|(_, (transfer, status))| {
                    transfer["toBankAccountNumber"] == account && moved(status)
                })
                .map(|(id, _)| id.clone())
                .collect()
        })
    }

    pub fn landed(&self) -> usize {
        self.with(|ledger| {
            ledger
                .transfers
                .values()
                .filter(|(_, status)| moved(status))
                .count()
        })
    }

    pub async fn start(&self) -> Url {
        let router = Router::new()
            .route("/memberships/{member}", get(membership))
            .route("/money/decrease", post(decrease))
            .route("/ledger/payouts", post(record_payout))
            .route("/ledger/payouts/confirm", post(confirm_payout))
            .route("/ledger/reconciliation", get(reconciliation))
            .route("/banking/account/{member}", get(account))
            .route("/banking/firmbanking/request", post(firmbanking))
            .route("/banking/firmbanking/inquire", post(inquire))
            .with_state(self.clone());
        url(serve(router).await)
    }
}

fn moved(status: &str) -> bool {
    matches!(status, "SUCCEEDED" | "REFUSED_BUT_MOVED")
}

fn refusal_of(ledger: &Ledger, account: &str) -> String {
    ledger
        .refusal_codes
        .get(account)
        .cloned()
        .unwrap_or_else(|| "NO_SUCH_ACCOUNT".to_owned())
}

fn answer_of(ledger: &Ledger, status: &str, account: &str) -> Value {
    let code = refusal_of(ledger, account);
    let refused = json!({"bankDecision": "REFUSED", "refusalCode": code, "refusalMessage": format!("The bank refused: {code}")});
    match status {
        "SUCCEEDED" => json!({"bankDecision": "ACCEPTED", "moneyMoved": true}),
        "FAILED" => {
            let mut answer = refused;
            answer["moneyMoved"] = json!(false);
            answer
        }
        "REFUSED_BUT_MOVED" => {
            let mut answer = refused;
            answer["moneyMoved"] = json!(true);
            answer
        }
        _ => json!({}),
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
            json!({"membershipId": member, "name": "Member", "email": "member@example.com", "address": "Seocho", "valid": !ledger.invalid.contains(&member), "corp": ledger.corporate.contains(&member)}).to_string(),
        )
    })
}

async fn decrease(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let change = read(&body);
    jaypay.with(|ledger| {
        let request_id = text(&change["requestId"]);
        let member = text(&change["targetMembershipId"]);
        let amount = change["amount"].as_i64().unwrap();
        ledger.debits.push(change.clone());
        ledger.money_calls.push(request_id.clone());
        if ledger.money_silent.contains(&member) || ledger.fail_next_debit.remove(&member) {
            return respond(500, r#"{"status":500}"#);
        }
        let result = match ledger.money_results.get(&request_id) {
            Some(result) => result.clone(),
            None => {
                let applied = match ledger.balances.get_mut(&member) {
                    Some(balance) if *balance >= amount => {
                        *balance -= amount;
                        true
                    }
                    _ => false,
                };
                let result = json!({"moneyChangingRequestId": request_id, "moneyChangingType": 2, "moneyChangingResultStatus": if applied { 1 } else { 2 }, "amount": amount}).to_string();
                ledger
                    .money_results
                    .insert(request_id.clone(), result.clone());
                result
            }
        };
        if ledger.lose_next_debit_answer.remove(&member) {
            return respond(503, "{}");
        }
        respond(200, result)
    })
}

async fn record_payout(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let record = read(&body);
    let payment_id = text(&record["paymentId"]);
    let (answer, settle_elsewhere) = jaypay.with(|ledger| {
        ledger.payout_records.push(payment_id.clone());
        if ledger.ledger_silent.contains(&text(&record["merchantId"])) {
            return (respond(503, r#"{"status":503}"#), false);
        }
        if ledger
            .ledger_refusing
            .contains(&text(&record["merchantId"]))
        {
            return (
                respond(409, r#"{"error":"PAYOUT_RECORDED_OTHERWISE"}"#),
                false,
            );
        }
        if let Some(error) = ledger
            .ledger_refusing_with
            .get(&text(&record["merchantId"]))
        {
            return (respond(409, json!({ "error": error }).to_string()), false);
        }
        if ledger.records_lost > 0 {
            ledger.records_lost -= 1;
            return (respond(503, r#"{"status":503}"#), false);
        }
        if !ledger.recorded_payouts.contains_key(&payment_id) {
            ledger
                .recorded_payouts
                .insert(payment_id.clone(), record.clone());
            ledger.recorded.push(payment_id.clone());
        }
        (
            respond(200, json!({"paymentId": payment_id}).to_string()),
            ledger.settled_elsewhere.remove(&payment_id),
        )
    });
    if settle_elsewhere {
        let database = jaypay.database.lock().unwrap().clone().unwrap();
        sqlx::query("UPDATE payment SET payment_status = 'SETTLED', settled_at = now() WHERE payment_id = $1")
            .bind(payment_id.parse::<i64>().unwrap())
            .execute(&database)
            .await
            .unwrap();
    }
    answer
}

async fn confirm_payout(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let payment_id = text(&read(&body)["paymentId"]);
    jaypay.with(|ledger| {
        if ledger.confirmations_lost.remove(&payment_id)
            || !ledger.recorded_payouts.contains_key(&payment_id)
        {
            return respond(503, r#"{"status":503}"#);
        }
        if !ledger.confirmed_payouts.contains(&payment_id) {
            ledger.confirmed_payouts.push(payment_id.clone());
        }
        respond(200, json!({"paymentId": payment_id}).to_string())
    })
}

async fn reconciliation(State(jaypay): State<JayPay>) -> Response {
    let (answer, delay) = jaypay.with(|ledger| {
        ledger.reconciliation_reads += 1;
        (
            ledger
                .reconciliation
                .clone()
                .unwrap_or((200, BALANCED.to_owned())),
            ledger.reconciliation_delay,
        )
    });
    sleep(delay).await;
    respond(answer.0, answer.1)
}

async fn account(State(jaypay): State<JayPay>, Path(member): Path<String>) -> Response {
    jaypay.with(|ledger| {
        ledger.account_lookups.push(member.clone());
        if ledger.account_failing.contains(&member) {
            return respond(500, r#"{"status":500}"#);
        }
        if ledger.account_unreadable.contains(&member) {
            return respond(200, "not json");
        }
        match ledger.accounts.get(&member) {
            Some((bank, number)) => respond(
                200,
                json!({"registeredBankAccountId": "1", "membershipId": member, "bankName": bank, "bankAccountNumber": number, "linkedStatusIsValid": true}).to_string(),
            ),
            None => respond(404, ""),
        }
    })
}

async fn firmbanking(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let transfer = read(&body);
    jaypay.with(|ledger| {
        ledger.asked.push(transfer.clone());
        let account = text(&transfer["toBankAccountNumber"]);
        if ledger.failing_accounts.contains(&account) {
            return respond(500, r#"{"status":500}"#);
        }
        let id = text(&transfer["requestId"]);
        let status = match ledger.transfers.get(&id) {
            Some((bound, _)) if *bound != transfer => {
                return respond(409, r#"{"error":"REQUEST_ID_REUSED"}"#);
            }
            Some((_, status)) => status.clone(),
            None => {
                let status = if ledger.refused_accounts.contains(&account) {
                    "FAILED"
                } else if ledger.moved_despite_refusal.contains(&account) {
                    "REFUSED_BUT_MOVED"
                } else if ledger.processing_accounts.contains(&account) {
                    "PENDING"
                } else if ledger.never_received_accounts.contains(&account) {
                    "NEVER_RECEIVED"
                } else {
                    "SUCCEEDED"
                };
                ledger
                    .transfers
                    .insert(id.clone(), (transfer.clone(), status.to_owned()));
                ledger
                    .sent
                    .push(format!("{account}:{} {status}", transfer["moneyAmount"]));
                status.to_owned()
            }
        };
        if ledger.silent_accounts.contains(&account) || status == "PENDING" {
            return respond(503, r#"{"error":"TRANSFER_NOT_CONFIRMED"}"#);
        }
        let mut answer = answer_of(ledger, &status, &account);
        answer["requestId"] = json!(id);
        answer["moneyAmount"] = transfer["moneyAmount"].clone();
        answer["transferStatus"] = json!(match status.as_str() {
            "REFUSED_BUT_MOVED" => "SUCCEEDED",
            "NEVER_RECEIVED" => "FAILED",
            other => other,
        });
        respond(200, answer.to_string())
    })
}

async fn inquire(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let id = text(&read(&body)["requestId"]);
    jaypay.with(|ledger| {
        ledger.inquired.push(id.clone());
        let stored = ledger.transfers.get(&id).cloned();
        let (outcome, mut answer) = match stored {
            _ if ledger.inquiries_unanswered => ("BANK_DID_NOT_ANSWER", json!({})),
            None => ("NO_TRANSFER", json!({})),
            Some((transfer, _))
                if ledger
                    .silent_accounts
                    .contains(&text(&transfer["toBankAccountNumber"])) =>
            {
                ("BANK_DID_NOT_ANSWER", json!({}))
            }
            Some((transfer, status)) => {
                let account = text(&transfer["toBankAccountNumber"]);
                let outcome = match status.as_str() {
                    "SUCCEEDED" => "APPLIED",
                    "FAILED" => "REFUSED",
                    "REFUSED_BUT_MOVED" => "REFUSED_BUT_MOVED",
                    "PENDING" => "STILL_PROCESSING",
                    _ => "NEVER_RECEIVED",
                };
                (outcome, answer_of(ledger, &status, &account))
            }
        };
        answer["requestId"] = json!(id);
        answer["outcome"] = json!(outcome);
        respond(200, answer.to_string())
    })
}
