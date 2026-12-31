use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::http_client::Url;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{sync::Notify, time::sleep};

use super::{money::Money, serve, url};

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
    pub debits_not_postable: HashSet<String>,
    pub debits_applied_then_not_postable: HashSet<String>,
    pub lose_next_debit_answer: HashSet<String>,
    pub money_results: HashMap<String, String>,
    pub money_calls: Vec<String>,
    pub void_calls: Vec<String>,
    pub debits_still_running: HashSet<String>,
    pub debits: Vec<Value>,
    pub ledger_silent: HashSet<String>,
    pub ledger_refusing: HashSet<String>,
    pub ledger_refusing_with: HashMap<String, String>,
    pub payouts_not_postable: HashSet<String>,
    pub records_lost: i32,
    pub change_payout_reply: Option<fn(&mut Value)>,
    pub refund_decision_missing: bool,
    pub owed_recorded_over_the_asked: i64,
    pub recorded_payouts: HashMap<String, Value>,
    pub recorded: Vec<String>,
    pub payout_records: Vec<String>,
    pub payout_control: Option<(String, i64)>,
    pub payout_control_unread: bool,
    pub batches_prepared: Vec<Value>,
    pub designations_asked: Vec<(String, Value)>,
    pub designation_answers: VecDeque<(u16, Value)>,
    pub payout_accounts_read: Vec<String>,
    pub payout_account_answers: HashMap<String, (u16, Value)>,
    pub previews: HashMap<String, String>,
    pub previews_asked: Vec<(String, Value)>,
    pub previews_unanswered: HashSet<String>,
    pub batches_inquired: Vec<Value>,
    pub batches_read: Vec<String>,
    pub batch: Option<Value>,
    pub batches_silent: bool,
    pub journal: Vec<Journalled>,
    pub journal_bound: Option<u64>,
    pub journal_incarnation: Option<String>,
    pub journal_answers: VecDeque<(StatusCode, Value)>,
    pub journal_change: Option<fn(&mut Value)>,
    pub journal_delay: Duration,
    pub journal_walks: Vec<Value>,
    pub inquiry_status: Option<StatusCode>,
    pub change_registration: Option<fn(&mut Value)>,
    pub confirmations_lost: HashSet<String>,
    pub confirmed_payouts: Vec<String>,
    pub claims: Vec<Value>,
    pub claims_lost: usize,
    pub recoveries: Vec<Value>,
    pub recoveries_lost: usize,
    pub settled_elsewhere: HashSet<String>,
    pub reconciliation: Option<(u16, String)>,
    pub reconciliation_delay: Duration,
    pub reconciliation_reads: usize,
    pub accounts: HashMap<String, (String, String)>,
    pub account_failing: HashMap<String, u16>,
    pub account_unreadable: HashSet<String>,
    pub account_hanging: HashSet<String>,
    pub account_slow: HashSet<String>,
    pub account_lookups: Vec<String>,
    pub account_checks: Vec<Value>,
    pub account_checks_refused: HashMap<String, Value>,
    pub account_checks_unanswered: HashSet<String>,
    pub account_checks_without_the_holder: HashSet<String>,
    pub invalid_accounts: HashSet<String>,
    pub refused_accounts: HashSet<String>,
    pub silent_accounts: HashSet<String>,
    pub failing_accounts: HashSet<String>,
    pub refusal_codes: HashMap<String, String>,
    pub moved_despite_refusal: HashSet<String>,
    pub processing_accounts: HashSet<String>,
    pub never_received_accounts: HashSet<String>,
    pub old_payout_sender_closed: bool,
    pub payouts_stopped_by_the_staff: bool,
    pub single_grant_closure: Option<Value>,
    pub old_sender_closure: Option<Value>,
    pub closures_asked: Vec<(&'static str, Value)>,
    pub closure_answers_lost: Vec<&'static str>,
    pub closures_unanswered: Vec<&'static str>,
    pub closure_reads_unanswered: Vec<&'static str>,
    pub old_transfers_proved: HashMap<String, &'static str>,
    pub old_transfers_asked: Vec<Vec<String>>,
    pub old_transfers_unanswered: bool,
    pub handovers: Vec<Value>,
    pub handover_answers: VecDeque<(u16, Value)>,
    pub recorded_asked: Vec<(String, String)>,
    pub recorded_answers: VecDeque<(u16, Value)>,
    pub inquiries_unanswered: bool,
    pub inquired: Vec<String>,
    pub cancels_unanswered: bool,
    pub voids_failing: bool,
    pub voids: Vec<String>,
    pub closings: Vec<String>,
    pub transfers: HashMap<String, (Value, String)>,
    pub sent: Vec<String>,
    pub asked: Vec<Value>,
    pub merchant_ledgers_unanswered: bool,
    pub merchant_ledger_frozen: Option<Value>,
    pub merchant_ledger_shifts: HashMap<String, [i64; 3]>,
    pub merchant_refund_shifts: HashMap<String, [i64; 2]>,
    pub fee_revenue_shift: i64,
    pub merchant_ledger_reads: Vec<String>,
    pub refund_calls: Vec<String>,
    pub refund_void_calls: Vec<String>,
    pub refund_void_answer: Option<(u16, String)>,
    pub voided_refunds: HashSet<String>,
    pub refund_routes: Vec<String>,
    pub refund_hints: Vec<bool>,
    pub refund_answers_without_the_line: bool,
    pub refund_answers_of_another_refund: bool,
    pub recorded_refunds: HashMap<String, Value>,
    pub refunds_lost: i32,
    pub refund_refusing_with: Option<String>,
    pub refunds_not_postable: bool,
    pub refund_answer_held: Option<Arc<Notify>>,
    pub payers_without_wallet: HashSet<String>,
    pub alone_actions: Vec<(String, String, i64)>,
    pub alone_book_down: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Journalled {
    pub posting_xid: u64,
    pub key: String,
    pub payment_id: Value,
    pub recorded_at: String,
}

pub const FIRST_JOURNALLED: u64 = 100;

impl Ledger {
    pub fn journals(&mut self, key: &str, payment_id: Value) -> u64 {
        let posting_xid = self
            .journal
            .last()
            .map_or(FIRST_JOURNALLED, |last| last.posting_xid + 1);
        self.journal.push(Journalled {
            posting_xid,
            key: key.to_owned(),
            payment_id,
            recorded_at: "2026-12-28T00:00:00Z".to_owned(),
        });
        posting_xid
    }

    pub fn journals_the_return_of(&mut self, payment_id: i64) -> u64 {
        self.journals(
            &format!("returned:payout:{payment_id}"),
            json!(payment_id.to_string()),
        )
    }

    pub fn went_back() -> (StatusCode, Value) {
        (StatusCode::CONFLICT, json!({"error": "LEDGER_WENT_BACK"}))
    }

    fn page_of_the_journal(&self, asked: &HashMap<String, String>) -> Value {
        let place = |name: &str| asked.get(name).cloned();
        let after = place("after");
        let size: usize = asked["size"].parse().unwrap();
        let bound = self.journal_bound.unwrap_or_else(|| {
            self.journal
                .last()
                .map_or(FIRST_JOURNALLED, |last| last.posting_xid + 1)
        });
        let until: u64 = place("until").map_or(bound, |until| until.parse().unwrap());
        let (from, behind) = match after.as_deref().map(|after| after.split_once('.')) {
            None => (0, 0),
            Some(None) => (after.as_deref().unwrap().parse::<u64>().unwrap(), 0),
            Some(Some((_, read))) => (0, read.parse::<usize>().unwrap()),
        };
        let page: Vec<(usize, &Journalled)> = self
            .journal
            .iter()
            .enumerate()
            .skip(behind)
            .filter(|(_, entry)| (from..until).contains(&entry.posting_xid))
            .take(size)
            .collect();
        let next = page
            .last()
            .filter(|_| page.len() == size)
            .map(|(at, entry)| format!("{}.{}", entry.posting_xid, at + 1));
        let entries: Vec<Value> = page
            .iter()
            .map(|(_, entry)| {
                json!({
                    "entryKey": entry.key, "postingXid": entry.posting_xid.to_string(),
                    "recordedAt": entry.recorded_at, "lines": [], "lineCount": 2,
                    "paymentId": entry.payment_id,
                })
            })
            .collect();
        json!({
            "entries": [], "refundEntries": [], "payoutEntries": entries,
            "ofAnotherFlow": 0, "after": after, "until": until.to_string(), "next": next,
            "read": page.len(), "counted": page.len(), "countedOfPayments": 0, "countedOfRefunds": 0,
            "watermark": until.max(bound).to_string(), "incarnation": self.journal_incarnation,
            "entriesWithoutATransactionId": false,
        })
    }
}

#[derive(Clone, Default)]
pub struct JayPay {
    ledger: Arc<Mutex<Ledger>>,
    database: Arc<Mutex<Option<PgPool>>>,
    money: Arc<Mutex<Option<Arc<Money>>>>,
}

impl JayPay {
    pub fn with<R>(&self, change: impl FnOnce(&mut Ledger) -> R) -> R {
        change(&mut self.ledger.lock().unwrap())
    }

    pub fn settles_through(&self, database: PgPool) {
        *self.database.lock().unwrap() = Some(database);
    }

    pub fn keeps_the_payout_control_in(&self, money: Arc<Money>) {
        *self.money.lock().unwrap() = Some(money);
    }

    pub async fn payout_control_follows_the_ledger(&self) {
        let money = self.money.lock().unwrap().clone();
        let balanced = self.with(|ledger| match &ledger.reconciliation {
            Some((status, body)) => reconciles(*status, body),
            None => Some(true),
        });
        if let (Some(money), Some(balanced)) = (money, balanced) {
            money.the_ledger_is(balanced).await;
        }
    }

    async fn payout_control_hears_of_a_mismatch(&self, answer: &(u16, String)) {
        self.payout_control_follows_the_ledger().await;
        let money = self.money.lock().unwrap().clone();
        if let (Some(money), Some(false)) = (money, reconciles(answer.0, &answer.1)) {
            money.reconciles().await;
        }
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

    pub fn corporate_member(&self) -> String {
        let member = self.next_member();
        self.with(|ledger| ledger.corporate.insert(member.clone()));
        member
    }

    pub fn registers_account(&self, member: &str, bank: &str, number: &str) {
        self.with(|ledger| {
            ledger
                .accounts
                .insert(member.to_owned(), (bank.to_owned(), number.to_owned()))
        });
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

    pub async fn freezes_the_merchant_ledger(&self) {
        let frozen = agreeing_ledger(&self.pool(), i64::MAX).await;
        self.with(|ledger| ledger.merchant_ledger_frozen = Some(frozen));
    }

    pub fn shifts_the_ledger_of(&self, merchant: &str, shift: [i64; 3]) {
        self.with(|ledger| {
            ledger
                .merchant_ledger_shifts
                .insert(merchant.to_owned(), shift)
        });
    }

    pub fn shifts_the_refunds_of(&self, merchant: &str, shift: [i64; 2]) {
        self.with(|ledger| {
            ledger
                .merchant_refund_shifts
                .insert(merchant.to_owned(), shift)
        });
    }

    fn pool(&self) -> PgPool {
        self.database.lock().unwrap().clone().unwrap()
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

    pub fn refund_calls(&self) -> Vec<String> {
        self.with(|ledger| ledger.refund_calls.clone())
    }

    pub fn recorded_refunds(&self) -> usize {
        self.with(|ledger| ledger.recorded_refunds.len())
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
        self.start_beside(Router::new()).await
    }

    pub async fn start_beside(&self, beside: Router) -> Url {
        let router = Router::new()
            .route("/memberships/{member}", get(membership))
            .route("/money/decrease", post(decrease))
            .route("/money/decrease/void", post(void_decrease))
            .route("/ledger/payouts", post(record_payout))
            .route("/ledger/payouts/confirm", post(confirm_payout))
            .route("/ledger/payout-batches/{batch}", get(read_batch))
            .route("/ledger/payment-entries", get(payment_entries))
            .route("/ledger/bank-claims/paid-twice", post(claim_paid_twice))
            .route("/ledger/bank-claims/recover", post(recover_claim))
            .route("/ledger/staff-alone-actions", post(alone_action))
            .route("/ledger/refund-decisions", post(record_refund_decided))
            .route("/ledger/refunds/void", post(void_refund))
            .route("/ledger/reconciliation", get(reconciliation))
            .route("/ledger/merchants", get(merchant_ledgers))
            .route("/banking/account/{member}", get(account))
            .route("/banking/payout-accounts/{member}", get(payout_account))
            .route("/banking/info", post(check_account))
            .route("/banking/payout-batches/prepare", post(prepare_batch))
            .route(
                "/banking/payout-accounts/{member}/designation",
                post(designate),
            )
            .route(
                "/banking/payout-accounts/{member}/designation/preview",
                post(preview_designation),
            )
            .route("/banking/payout-batches/inquire", post(inquire_batch))
            .route("/banking/old-payout-sender/transfers", get(old_transfers))
            .route("/ledger/payout-batches/handovers", post(hand_over))
            .route(
                "/ledger/payouts/single-grant-closure",
                get(single_grant_closure).post(close_single_grants),
            )
            .route(
                "/banking/old-payout-sender/closure",
                get(old_sender_closure).post(close_the_old_sender),
            )
            .route(
                "/ledger/payout-batches/recorded/{paymentId}",
                get(recorded_for),
            )
            .route("/banking/firmbanking/request", post(firmbanking))
            .route("/banking/firmbanking/inquire", post(inquire))
            .route("/banking/firmbanking/void", post(void))
            .route(
                "/banking/firmbanking/close-as-not-paid",
                post(close_as_not_paid),
            )
            .with_state(self.clone())
            .merge(beside);
        url(serve(router).await)
    }
}

fn reconciles(status: u16, body: &str) -> Option<bool> {
    let answer: Value = serde_json::from_str(body).ok().filter(|_| status == 200)?;
    let counts: Option<Vec<i64>> = ["difference", "unbalancedEntries", "mismatchedWalletCount"]
        .into_iter()
        .map(|count| answer[count].as_i64())
        .collect();
    Some(counts?.iter().all(|count| *count == 0) && answer["result"] != "MISMATCH")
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

fn not_postable(entry_key: &str) -> Response {
    respond(
        500,
        json!({"error": "ENTRY_NOT_POSTABLE", "message": "The entry cannot be posted.", "entryKey": entry_key, "reason": "NOT_BALANCED"}).to_string(),
    )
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
        if ledger.debits_not_postable.contains(&member)
            && !ledger.money_results.contains_key(&request_id)
        {
            return not_postable(&request_id);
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
        if ledger.debits_applied_then_not_postable.remove(&member) {
            return not_postable(&request_id);
        }
        respond(200, result)
    })
}

async fn void_decrease(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let change = read(&body);
    jaypay.with(|ledger| {
        let request_id = text(&change["requestId"]);
        let member = text(&change["targetMembershipId"]);
        let amount = change["amount"].as_i64().unwrap();
        ledger.void_calls.push(request_id.clone());
        if ledger.money_silent.contains(&member) {
            return respond(500, r#"{"status":500}"#);
        }
        if ledger.debits_still_running.contains(&request_id) {
            return respond(
                200,
                json!({"requestId": request_id, "outcome": "NOT_SETTLED"}).to_string(),
            );
        }
        let stored = ledger.money_results.get(&request_id).cloned().unwrap_or_else(|| {
            let voided = json!({"moneyChangingRequestId": request_id, "moneyChangingType": 2, "moneyChangingResultStatus": 4, "amount": amount}).to_string();
            ledger.money_results.insert(request_id.clone(), voided.clone());
            voided
        });
        let outcome = match read(&Bytes::from(stored))["moneyChangingResultStatus"].as_i64() {
            Some(1) => "APPLIED",
            Some(2) => "FAILED",
            _ => "VOIDED",
        };
        respond(
            200,
            json!({"requestId": request_id, "outcome": outcome}).to_string(),
        )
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
        if ledger
            .payouts_not_postable
            .contains(&text(&record["merchantId"]))
        {
            return (not_postable(&format!("payout:{payment_id}")), false);
        }
        if ledger.records_lost > 0 {
            ledger.records_lost -= 1;
            return (respond(503, r#"{"status":503}"#), false);
        }
        let before = ledger.recorded_payouts.contains_key(&payment_id);
        if !before {
            ledger
                .recorded_payouts
                .insert(payment_id.clone(), record.clone());
            ledger.recorded.push(payment_id.clone());
        }
        let kept = ledger.recorded_payouts[&payment_id].clone();
        let owed = kept["amount"].as_i64().unwrap() + ledger.owed_recorded_over_the_asked;
        let offset = kept["offset"].as_i64().unwrap_or(0);
        let mut fact = json!({
            "paymentId": payment_id,
            "merchantId": kept["merchantId"],
            "amount": owed,
            "recorded": if before { "BEFORE" } else { "NOW" },
            "debitRequestId": kept["debitRequestId"],
            "entryKey": format!("payout:{payment_id}"),
            "currency": "KRW",
            "owed": owed,
            "offset": offset,
            "sent": owed - offset,
            "controlRevision": null,
        });
        if let Some((incarnation, revision)) = &ledger.payout_control {
            fact["controlIncarnation"] = json!(incarnation);
            fact["controlRevision"] = json!(revision);
        }
        if let Some(change) = ledger.change_payout_reply {
            change(&mut fact);
        }
        (
            respond(200, fact.to_string()),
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

async fn alone_action(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let action = read(&body);
    jaypay.with(|ledger| {
        if ledger.alone_book_down {
            return (StatusCode::SERVICE_UNAVAILABLE, "").into_response();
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
        axum::Json(json!({"recorded": recorded, "totalBefore": total_before})).into_response()
    })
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

async fn claim_paid_twice(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let claim = read(&body);
    jaypay.with(|ledger| {
        if ledger.claims_lost > 0 {
            ledger.claims_lost -= 1;
            return respond(503, r#"{"status":503}"#);
        }
        if !ledger
            .confirmed_payouts
            .contains(&text(&claim["paymentId"]))
        {
            return respond(409, r#"{"error":"PAYOUT_NOT_CONFIRMED"}"#);
        }
        if !ledger.claims.contains(&claim) {
            ledger.claims.push(claim.clone());
        }
        respond(
            200,
            json!({"requestId": claim["requestId"], "status": "RECOVERABLE"}).to_string(),
        )
    })
}

async fn recover_claim(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let recovery = read(&body);
    jaypay.with(|ledger| {
        if ledger.recoveries_lost > 0 {
            ledger.recoveries_lost -= 1;
            return respond(503, r#"{"status":503}"#);
        }
        if !ledger
            .claims
            .iter()
            .any(|claim| claim["requestId"] == recovery["requestId"])
        {
            return respond(409, r#"{"error":"NO_BANK_CLAIM"}"#);
        }
        if !ledger
            .recoveries
            .iter()
            .any(|earlier| earlier["requestId"] == recovery["requestId"])
        {
            ledger.recoveries.push(recovery.clone());
        }
        respond(
            200,
            json!({"requestId": recovery["requestId"], "status": "RECOVERED"}).to_string(),
        )
    })
}

async fn record_refund_decided(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    if jaypay.with(|ledger| ledger.refund_decision_missing) {
        jaypay.with(|ledger| {
            ledger
                .refund_routes
                .push("/ledger/refund-decisions".to_owned())
        });
        return respond(404, "");
    }
    let record = read(&body);
    let payment_id = text(&record["paymentId"]);
    let entry_key = format!("refund:{payment_id}:{}", text(&record["refundId"]));
    let held = jaypay.with(|ledger| ledger.refund_answer_held.take());
    let answer = jaypay.with(|ledger| {
        ledger.refund_calls.push(entry_key.clone());
        ledger
            .refund_routes
            .push("/ledger/refund-decisions".to_owned());
        ledger.refund_hints.push(record["afterPayout"] == true);
        if ledger.refunds_lost > 0 {
            ledger.refunds_lost -= 1;
            return respond(503, r#"{"status":503}"#);
        }
        if ledger.refunds_not_postable {
            return not_postable(&entry_key);
        }
        if let Some(error) = &ledger.refund_refusing_with {
            return respond(409, json!({ "error": error }).to_string());
        }
        let asked = |after_payout: &Value| {
            let mut asked = record.clone();
            asked["afterPayout"] = after_payout.clone();
            asked
        };
        let after_payout = if let Some(earlier) = ledger.recorded_refunds.get(&entry_key) {
            let line = earlier["afterPayout"].clone();
            if *earlier != asked(&line) {
                return respond(409, r#"{"error":"REFUND_RECORDED_OTHERWISE"}"#);
            }
            line
        } else if ledger.voided_refunds.contains(&entry_key) {
            return respond(409, r#"{"error":"REFUND_VOIDED"}"#);
        } else {
            let after_payout = json!(ledger.recorded_payouts.contains_key(&payment_id));
            let payer = text(&record["payerId"]);
            if ledger.payers_without_wallet.contains(&payer) {
                return respond(409, r#"{"error":"NO_WALLET_TO_RECEIVE"}"#);
            }
            *ledger.balances.entry(payer).or_default() += record["amount"].as_i64().unwrap();
            ledger
                .recorded_refunds
                .insert(entry_key.clone(), asked(&after_payout));
            after_payout
        };
        let mut answer = json!({"paymentId": payment_id, "refundId": text(&record["refundId"]), "entryKey": entry_key, "amount": record["amount"], "fee": record["fee"]});
        if !ledger.refund_answers_without_the_line {
            answer["afterPayout"] = after_payout;
        }
        if ledger.refund_answers_of_another_refund {
            answer["refundId"] = json!("0");
        }
        respond(200, answer.to_string())
    });
    if let Some(held) = held {
        held.notified().await;
    }
    answer
}

async fn void_refund(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let asked = read(&body);
    let (payment_id, refund_id) = (text(&asked["paymentId"]), text(&asked["refundId"]));
    let entry_key = format!("refund:{payment_id}:{refund_id}");
    jaypay.with(|ledger| {
        ledger.refund_void_calls.push(entry_key.clone());
        if let Some((status, body)) = ledger.refund_void_answer.clone() {
            return respond(status, body);
        }
        let outcome = if ledger.recorded_refunds.contains_key(&entry_key) {
            "RECORDED"
        } else {
            ledger.voided_refunds.insert(entry_key);
            "VOIDED"
        };
        respond(
            200,
            json!({"paymentId": payment_id, "refundId": refund_id, "outcome": outcome}).to_string(),
        )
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
    jaypay.payout_control_hears_of_a_mismatch(&answer).await;
    respond(answer.0, answer.1)
}

async fn account(State(jaypay): State<JayPay>, Path(member): Path<String>) -> Response {
    if jaypay.with(|ledger| ledger.account_hanging.contains(&member)) {
        jaypay.with(|ledger| ledger.account_lookups.push(member.clone()));
        sleep(Duration::from_secs(5)).await;
        return respond(503, "");
    }
    if jaypay.with(|ledger| ledger.account_slow.contains(&member)) {
        sleep(Duration::from_millis(1500)).await;
    }
    jaypay.with(|ledger| {
        ledger.account_lookups.push(member.clone());
        if let Some(status) = ledger.account_failing.get(&member) {
            return respond(*status, format!(r#"{{"status":{status}}}"#));
        }
        if ledger.account_unreadable.contains(&member) {
            return respond(200, "not json");
        }
        let valid = !ledger.invalid_accounts.contains(&member);
        match ledger.accounts.get(&member) {
            Some((bank, number)) => {
                let mut registration = json!({"registeredBankAccountId": "1", "membershipId": member, "bankName": bank, "bankAccountNumber": number, "linkedStatusIsValid": valid});
                if let Some(change) = ledger.change_registration {
                    change(&mut registration);
                }
                respond(200, registration.to_string())
            }
            None => respond(404, ""),
        }
    })
}

async fn payout_account(State(jaypay): State<JayPay>, Path(member): Path<String>) -> Response {
    jaypay.with(|ledger| {
        ledger.payout_accounts_read.push(member.clone());
        if let Some((status, answer)) = ledger.payout_account_answers.get(&member) {
            return respond(*status, answer.to_string());
        }
        if ledger.accounts.contains_key(&member) {
            respond(
                200,
                json!({
                    "merchantId": member, "accountId": "1", "revision": 1,
                    "designatedAt": "2026-01-05T00:00:00Z", "eligibleAt": "2026-01-07T00:00:00Z",
                })
                .to_string(),
            )
        } else {
            respond(404, r#"{"error":"PAYOUT_ACCOUNT_NOT_DESIGNATED"}"#)
        }
    })
}

async fn old_transfers(
    State(jaypay): State<JayPay>,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let asked: Vec<String> = asked.into_iter().map(|(_, id)| id).collect();
    jaypay.with(|ledger| {
        ledger.old_transfers_asked.push(asked.clone());
        if ledger.old_transfers_unanswered {
            return respond(503, r#"{"error":"INTERNAL_SERVER_ERROR"}"#);
        }
        let closed = ledger.old_payout_sender_closed;
        let transfers: Vec<Value> = asked
            .iter()
            .map(|id| {
                let proved = ledger
                    .old_transfers_proved
                    .get(id)
                    .copied()
                    .unwrap_or(if closed { "NOT_SENT" } else { "NOTHING" });
                json!({ "requestId": id, "kept": "FAILED", "bank": "REFUSED", "proved": proved })
            })
            .collect();
        respond(
            200,
            json!({ "closed": closed, "transfers": transfers }).to_string(),
        )
    })
}

async fn recorded_for(
    State(jaypay): State<JayPay>,
    Path(payment): Path<String>,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    jaypay.with(|ledger| {
        ledger
            .recorded_asked
            .push((payment.clone(), asked["merchantId"].clone()));
        let (status, answer) = ledger.recorded_answers.pop_front().unwrap_or((
            200,
            json!({
                "paymentId": payment, "nothingRecorded": true,
                "singleGrantsClosed": true, "payoutsStopped": true,
            }),
        ));
        respond(status, answer.to_string())
    })
}

async fn hand_over(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let asked = read(&body);
    jaypay.with(|ledger| {
        ledger.handovers.push(asked.clone());
        let (status, answer) = ledger.handover_answers.pop_front().unwrap_or((
            200,
            json!({
                "decision": "HANDED_OVER", "runId": asked["runId"],
                "handedOverAt": "2027-01-18T01:02:03Z",
            }),
        ));
        respond(status, answer.to_string())
    })
}

const LEDGER_SIDE: &str = "LEDGER";
const BANKING_SIDE: &str = "BANKING";

fn once(waiting: &mut Vec<&'static str>, side: &str) -> bool {
    let found = waiting.iter().position(|waits| *waits == side);
    found.map(|at| waiting.remove(at)).is_some()
}

fn closure_kept(asked: &Value) -> Value {
    json!({
        "closedAt": "2027-01-18T01:02:03Z", "staff": asked["staff"],
        "reasonCode": asked["reasonCode"], "reference": asked["reference"],
        "service": "payment-service",
    })
}

fn closure_answered(ledger: &mut Ledger, side: &'static str, kept: &Value) -> Response {
    if once(&mut ledger.closure_answers_lost, side) {
        return respond(503, r#"{"error":"INTERNAL_SERVER_ERROR"}"#);
    }
    let mut answer = kept.clone();
    answer["decision"] = json!("CLOSED");
    respond(200, answer.to_string())
}

fn closure_read(ledger: &mut Ledger, side: &'static str, kept: Option<Value>) -> Response {
    if ledger.closure_reads_unanswered.contains(&side) {
        return respond(503, r#"{"error":"INTERNAL_SERVER_ERROR"}"#);
    }
    let mut answer = match kept {
        None => json!({"closed": false}),
        Some(mut kept) => {
            kept["closed"] = json!(true);
            kept["refused"] = json!(0);
            kept["lastRefusedAt"] = Value::Null;
            kept
        }
    };
    if side == LEDGER_SIDE {
        answer["payoutsStoppedByTheStaff"] = json!(ledger.payouts_stopped_by_the_staff);
    }
    respond(200, answer.to_string())
}

async fn close_single_grants(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let asked = read(&body);
    jaypay.with(|ledger| {
        ledger.closures_asked.push((LEDGER_SIDE, asked.clone()));
        if once(&mut ledger.closures_unanswered, LEDGER_SIDE) {
            return respond(503, r#"{"error":"INTERNAL_SERVER_ERROR"}"#);
        }
        if ledger.single_grant_closure.is_none() {
            if !ledger.payouts_stopped_by_the_staff {
                return respond(
                    200,
                    r#"{"decision":"REFUSED","reason":"PAYOUTS_NOT_STOPPED"}"#,
                );
            }
            ledger.single_grant_closure = Some(closure_kept(&asked));
        }
        let kept = ledger.single_grant_closure.clone().unwrap();
        closure_answered(ledger, LEDGER_SIDE, &kept)
    })
}

async fn single_grant_closure(State(jaypay): State<JayPay>) -> Response {
    jaypay.with(|ledger| {
        let kept = ledger.single_grant_closure.clone();
        closure_read(ledger, LEDGER_SIDE, kept)
    })
}

async fn close_the_old_sender(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let asked = read(&body);
    jaypay.with(|ledger| {
        ledger.closures_asked.push((BANKING_SIDE, asked.clone()));
        if once(&mut ledger.closures_unanswered, BANKING_SIDE) {
            return respond(503, r#"{"error":"INTERNAL_SERVER_ERROR"}"#);
        }
        if ledger.old_sender_closure.is_none() {
            ledger.old_sender_closure = Some(closure_kept(&asked));
            ledger.old_payout_sender_closed = true;
        }
        let kept = ledger.old_sender_closure.clone().unwrap();
        closure_answered(ledger, BANKING_SIDE, &kept)
    })
}

async fn old_sender_closure(State(jaypay): State<JayPay>) -> Response {
    jaypay.with(|ledger| {
        let kept = ledger.old_sender_closure.clone();
        closure_read(ledger, BANKING_SIDE, kept)
    })
}

async fn check_account(State(jaypay): State<JayPay>, body: Bytes) -> Response {
    let asked = read(&body);
    let number = text(&asked["bankAccountNumber"]);
    jaypay.with(|ledger| {
        ledger.account_checks.push(asked.clone());
        if ledger.account_checks_unanswered.contains(&number) {
            return respond(
                503,
                json!({"error": "BANK_ACCOUNT_NOT_CONFIRMED", "message": "The bank account could not be checked, so nothing changed. Send the same request again."}).to_string(),
            );
        }
        let refusal = ledger.account_checks_refused.get(&number);
        let mut answer = json!({"bankName": asked["bankName"], "bankAccountNumber": number, "valid": refusal.is_none(), "refusalCode": refusal});
        if !ledger.account_checks_without_the_holder.contains(&number) {
            answer["holderConfirmed"] =
                json!(refusal.is_none() && asked["holderBusinessNumber"].is_string());
        }
        respond(200, answer.to_string())
    })
}

async fn designate(
    State(jaypay): State<JayPay>,
    Path(member): Path<String>,
    body: Bytes,
) -> Response {
    let (status, answer) = jaypay.with(|ledger| {
        ledger
            .designations_asked
            .push((member.clone(), read(&body)));
        ledger
            .designation_answers
            .pop_front()
            .unwrap_or_else(|| (200, json!({ "merchantId": member, "revision": 1 })))
    });
    respond(status, answer.to_string())
}

async fn preview_designation(
    State(jaypay): State<JayPay>,
    Path(member): Path<String>,
    body: Bytes,
) -> Response {
    jaypay.with(|ledger| {
        ledger.previews_asked.push((member.clone(), read(&body)));
        if ledger.previews_unanswered.contains(&member) {
            return respond(503, "");
        }
        let outcome = ledger.previews.get(&member).map_or("READY", String::as_str);
        let registration = (outcome == "READY").then_some("1");
        respond(
            200,
            json!({ "merchantId": member, "outcome": outcome, "accountRegistration": registration })
                .to_string(),
        )
    })
}

async fn prepare_batch(State(jaypay): State<JayPay>, body: Bytes) -> StatusCode {
    jaypay.with(|ledger| ledger.batches_prepared.push(read(&body)));
    StatusCode::ACCEPTED
}

async fn inquire_batch(State(jaypay): State<JayPay>, body: Bytes) -> StatusCode {
    jaypay.with(|ledger| ledger.batches_inquired.push(read(&body)));
    StatusCode::ACCEPTED
}

async fn read_batch(State(jaypay): State<JayPay>, Path(batch): Path<String>) -> Response {
    let (silent, told) = jaypay.with(|ledger| {
        ledger.batches_read.push(batch);
        (ledger.batches_silent, ledger.batch.clone())
    });
    if silent {
        sleep(Duration::from_secs(3)).await;
    }
    match told {
        Some(told) => axum::Json(told).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn payment_entries(
    State(jaypay): State<JayPay>,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    let (delay, status, answer) = jaypay.with(|ledger| {
        ledger.journal_walks.push(json!(asked));
        let (status, mut answer) = ledger
            .journal_answers
            .pop_front()
            .unwrap_or_else(|| (StatusCode::OK, ledger.page_of_the_journal(&asked)));
        if let Some(change) = ledger.journal_change.filter(|_| status == StatusCode::OK) {
            change(&mut answer);
        }
        (ledger.journal_delay, status, answer)
    });
    sleep(delay).await;
    (status, axum::Json(answer)).into_response()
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
        if ledger.old_payout_sender_closed && !ledger.transfers.contains_key(&id) {
            return respond(403, r#"{"error":"OLD_PAYOUT_SENDER_CLOSED"}"#);
        }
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

async fn void(State(jaypay): State<JayPay>, headers: HeaderMap, body: Bytes) -> Response {
    cancelled(&jaypay, &headers, &body, "void")
}

async fn close_as_not_paid(
    State(jaypay): State<JayPay>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    cancelled(&jaypay, &headers, &body, "close-as-not-paid")
}

fn cancelled(jaypay: &JayPay, headers: &HeaderMap, body: &Bytes, call: &str) -> Response {
    let request = read(body);
    let id = text(&request["requestId"]);
    let staff = request["staff"].as_str().map(str::to_owned);
    jaypay.with(|ledger| {
        ledger.voids.push(format!("{call} {id}"));
        if ledger.voids_failing {
            return respond(503, r#"{"status":503}"#);
        }
        if headers.contains_key("x-jaypay-staff") {
            return respond(403, r#"{"error":"STAFF_HEADER_NOT_FROM_GATEWAY"}"#);
        }
        if call == "close-as-not-paid" && staff.is_none() {
            return respond(403, r#"{"error":"STAFF_NOT_NAMED"}"#);
        }
        let closed = format!("{call} {id} ");
        if !ledger
            .closings
            .iter()
            .any(|closing| closing.starts_with(&closed))
        {
            ledger.closings.push(format!(
                "{closed}{} {} {}",
                staff.as_deref().unwrap_or("SYSTEM"),
                text(&request["reasonCode"]),
                text(&request["reason"])
            ));
        }
        let Some((transfer, status)) = ledger.transfers.get(&id).cloned() else {
            return respond(500, r#"{"status":500}"#);
        };
        let unanswered = ledger.cancels_unanswered
            || ledger
                .silent_accounts
                .contains(&text(&transfer["toBankAccountNumber"]));
        let outcome = match status.as_str() {
            "SUCCEEDED" | "REFUSED_BUT_MOVED" => "APPLIED",
            "FAILED" | "NEVER_RECEIVED" => "FAILED",
            "CANCELLED" => "VOIDED",
            _ if call == "close-as-not-paid" => "CLOSED_AS_NOT_PAID",
            _ if unanswered => "BANK_ANSWER_UNKNOWN",
            _ => {
                ledger
                    .transfers
                    .insert(id.clone(), (transfer, "CANCELLED".to_owned()));
                "VOIDED"
            }
        };
        respond(
            200,
            json!({"requestId": id, "outcome": outcome}).to_string(),
        )
    })
}

async fn agreeing_ledger(database: &PgPool, up_to: i64) -> Value {
    let rows: Vec<(i64, i64, i64, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT franchise_id, \
                coalesce(sum(payout - before_shares) FILTER (WHERE payment_status = 'PAID' AND NOT tried), 0)::bigint, \
                coalesce(sum(payout - before_shares - offset_kept) FILTER (WHERE (payment_status = 'PAID' AND tried) OR returned), 0)::bigint, \
                coalesce(sum(payout - before_shares - offset_kept) FILTER (WHERE payment_status = 'SETTLED' AND NOT returned), 0)::bigint, \
                coalesce(sum(fee - fees_back), 0)::bigint, \
                coalesce(sum(entries), 0)::bigint, \
                coalesce(sum(after_shares), 0)::bigint \
                  - coalesce(sum(offset_kept) FILTER (WHERE payment_status = 'SETTLED' OR tried), 0)::bigint \
         FROM (SELECT payment.*, coalesce(batches.returned, false) AS returned, \
                      (batches.payment_id IS NOT NULL OR EXISTS (SELECT 1 FROM payout_payment \
                                         WHERE payout_payment.payment_id = payment.payment_id)) AS tried, \
                      coalesce(payment.payout_offset, 0) AS offset_kept, \
                      coalesce((SELECT sum(merchant_share) FROM refund WHERE refund.payment_id = payment.payment_id \
                                AND refund.refund_status = 'SUCCEEDED' AND NOT refund.after_payout), 0) AS before_shares, \
                      coalesce((SELECT sum(merchant_share) FROM refund WHERE refund.payment_id = payment.payment_id \
                                AND refund.refund_status = 'SUCCEEDED' AND refund.after_payout), 0) AS after_shares, \
                      coalesce((SELECT sum(fee_back) FROM refund WHERE refund.payment_id = payment.payment_id \
                                AND refund.refund_status = 'SUCCEEDED'), 0) AS fees_back, \
                      (SELECT count(*) FROM refund WHERE refund.payment_id = payment.payment_id \
                       AND refund.refund_status = 'SUCCEEDED' AND refund.merchant_share > 0) AS entries \
               FROM payment LEFT JOIN (SELECT linked.payment_id, bool_or(return_number IS NOT NULL) AS returned \
                   FROM payout_batch_payment linked JOIN payout_batch USING (batch_id) \
                   WHERE outcome IS NULL OR outcome = 'MOVED' GROUP BY linked.payment_id) batches USING (payment_id) \
               WHERE payment_status IN ('PAID', 'SETTLED') AND payment_id <= $1) paid \
         GROUP BY franchise_id ORDER BY franchise_id::text",
    )
    .bind(up_to)
    .fetch_all(database)
    .await
    .unwrap();
    json!({
        "feeRevenue": rows.iter().map(|row| row.4).sum::<i64>(),
        "merchants": rows
            .iter()
            .map(|(merchant, payables, open, confirmed, _, refunds, receivable)| json!({
                "merchantId": merchant.to_string(),
                "payables": payables,
                "openPayouts": open,
                "confirmedPayouts": confirmed,
                "refunds": refunds,
                "receivable": receivable,
            }))
            .collect::<Vec<_>>(),
        "nextAfter": null,
    })
}

async fn merchant_ledgers(
    State(jaypay): State<JayPay>,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let up_to = asked
        .iter()
        .find(|(name, _)| name == "upTo")
        .map_or(i64::MAX, |(_, value)| value.parse().unwrap());
    let (unanswered, frozen) = jaypay.with(|ledger| {
        ledger.merchant_ledger_reads.push(up_to.to_string());
        (
            ledger.merchant_ledgers_unanswered,
            ledger.merchant_ledger_frozen.clone(),
        )
    });
    if unanswered {
        return respond(503, r#"{"status":503}"#);
    }
    let mut answer = match frozen {
        Some(frozen) => frozen,
        None => agreeing_ledger(&jaypay.pool(), up_to).await,
    };
    jaypay.with(|ledger| {
        answer["feeRevenue"] =
            json!(answer["feeRevenue"].as_i64().unwrap() + ledger.fee_revenue_shift);
        let merchants = answer["merchants"].as_array_mut().unwrap();
        for (merchant, shift) in &ledger.merchant_ledger_shifts {
            if !merchants.iter().any(|held| held["merchantId"] == *merchant) {
                merchants.push(json!({
                    "merchantId": merchant,
                    "payables": 0,
                    "openPayouts": 0,
                    "confirmedPayouts": 0,
                }));
            }
            let held = merchants
                .iter_mut()
                .find(|held| held["merchantId"] == *merchant)
                .unwrap();
            for (field, by) in ["payables", "openPayouts", "confirmedPayouts"]
                .into_iter()
                .zip(shift)
            {
                held[field] = json!(held[field].as_i64().unwrap() + by);
            }
        }
        for (merchant, shift) in &ledger.merchant_refund_shifts {
            let held = merchants
                .iter_mut()
                .find(|held| held["merchantId"] == *merchant)
                .unwrap();
            for (field, by) in ["refunds", "receivable"].into_iter().zip(shift) {
                held[field] = json!(held[field].as_i64().unwrap() + by);
            }
        }
    });
    respond(200, answer.to_string())
}
