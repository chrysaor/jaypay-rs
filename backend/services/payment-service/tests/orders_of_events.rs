mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Write as _},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    database::Database,
    flow::{FlowEvents, WaitingSteps},
    metrics::Metrics,
    server::App,
};
use payment_service::{
    Neighbours, Payments,
    failpoints::{
        FailPointRegistry, OF_A_CLOSE_AS_NOT_PAID, OF_A_NEW_ATTEMPT, OF_A_REFUND,
        OF_A_REFUND_SWEEP, OF_A_REQUEST, OF_A_REVIEW_RETRY, OF_A_SETTLEMENT, OF_A_SWEEP, OF_AN_ASK,
        OF_AN_INQUIRY,
    },
};
use proptest::{
    prelude::*,
    sample::select,
    strategy::Union,
    test_runner::{Config, RngSeed, TestCaseError, TestError, TestRunner},
};
use proptest_state_machine::ReferenceStateMachine;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{
    Postgres, TEST_SWEEP,
    money::{BALANCED, Money},
    payment as payment_body, serve, test_policy, url,
};
use tokio::{runtime::Runtime, sync::watch, task::JoinError, time::timeout};
use uuid::Uuid;

const CASES: u32 = 128;
const SHRINKS: u32 = 300;
const MOST_EVENTS: usize = 30;
const PAYERS: usize = 2;
const MERCHANTS: usize = 2;
const FIRST_PAYER: i64 = 100_000_000_001;
const FIRST_MERCHANT: i64 = 900_000_000_001;
const FEE_RATES_THAT_LEAVE_A_PAYOUT: [i64; 6] = [0, 1, 250, 300, 333, 1000];
const RUNS_TO_SETTLE: usize = 2;
const STAFF: &str = "operator-1";
const A_CASE_ENDS_WITHIN: Duration = Duration::from_secs(120);

const DEBITED_AT_MOST_ONCE: &str = "the payer is debited at most once per payment, by its price";
const PAID_OUT_AT_MOST_ONCE: &str = "a payout lands at the bank at most once per payment, over all its attempts, by the stored payout and on the stored account";
const FEE_AND_PAYOUT_ADD_UP: &str =
    "the fee and the payout of every payment add up to the price that was asked";
const NO_ATTEMPT_AFTER_AN_UNANSWERED_ONE: &str = "a payout attempt is replaced only after the bank never received it or refused it without moving the money";
const PAYOUT_STOP_HOLDS: &str =
    "no transfer goes to the bank while a payout stop is in force or the ledger is off or unread";
const SWITCHED_OFF_IS_NOT_PAID: &str =
    "no transfer goes out for a merchant that was switched off before the run read its list";
const STATUS_AND_MONEY_AGREE: &str = "the status of a payment agrees with the money: a payout lands only after the ledger recorded it, SETTLED has one landed and confirmed payout, PAID has a debit and at most one landed payout, REQUESTED has no payout, FAILED has neither a debit nor a payout";
const MONEY_IS_CONSERVED: &str = "money is conserved: what the payers were debited and not refunded equals the payouts that landed, the fees and the payouts still owed, less what the merchants owe for refunds after their payouts";
const ANSWERS_STAY_TRUE: &str = "an answer about a payment stays true";
const EVERY_PAYMENT_ENDS: &str =
    "every payment ends as FAILED or SETTLED, or waits where a person finds it";
const REFUNDED_WITHIN_THE_PAYMENT: &str = "the refunds of a payment add up to at most its price and its fee, each reaches the payer once and only through the ledger, a refund after the payout is owed by the merchant and a payout keeps back no more than the merchant owes, and a refund the ledger recorded is never refused";
const A_STEP_IS_PUBLISHED_ONCE: &str =
    "the flow of a payment holds its accepted request and the debit of its payer at most once";
const A_REFUSAL_IS_PUBLISHED_ONCE: &str =
    "the flow of a payment holds a refused payout at most once for each attempt the bank refused";
const NO_WORKER_PANICS: &str = "a worker without a fail point does not panic";
const A_CASE_ENDS: &str = "an order of events ends";
const EVERY_MERCHANT_RECONCILES: &str = "once every payment ended, the payments of every merchant reconcile with the ledger and the payouts, and no mismatch stays open";
const A_PAYOUT_PAID_TWICE_IS_NAMED: &str = "a payment whose payout landed twice had an attempt a person closed as not paid without the bank, that attempt is CLOSED_BUT_PAID once a settlement run asked the bank, and the reconciliation holds the merchant until a person acknowledges it";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Answering {
    #[default]
    Answers,
    DoesNotAnswer,
    LosesTheAnswer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Transferring {
    #[default]
    Confirms,
    Refuses,
    RefusesAndMovesTheMoney,
    Processes,
    NeverReceives,
    DoesNotAnswer,
    LosesTheAnswer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Inquiring {
    #[default]
    Answers,
    DoesNotAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Landed,
    Refused,
    MovedDespiteRefusal,
    Processing,
    NeverReceived,
    Cancelled,
}

impl Outcome {
    fn landed(self) -> bool {
        matches!(self, Self::Landed | Self::MovedDespiteRefusal)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reconciling {
    #[default]
    Balanced,
    Off,
    DoesNotAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    BeforeTheBankActs,
    AfterTheBankActs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meanwhile {
    AnotherRunSettles,
    EveryMerchantChangesItsAccountAndAnotherRunSettles,
    EveryMerchantIsSwitchedOff,
    EveryPaymentIsRefunded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Debit {
    payer: String,
    merchant: String,
    amount: i64,
    fee: i64,
    applied: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Recorded {
    debit: String,
    merchant: String,
    amount: i64,
    offset: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Refunded {
    payment: String,
    debit: String,
    payer: String,
    merchant: String,
    amount: i64,
    fee: i64,
    after_payout: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Transfer {
    account: String,
    amount: i64,
    outcome: Outcome,
    closed_by_hand: bool,
}

impl Transfer {
    fn landed(&self) -> bool {
        self.outcome.landed()
    }
}

#[derive(Clone, Debug)]
struct Landing {
    id: String,
    account: String,
    amount: i64,
}

enum Transferred {
    Answered(Outcome),
    Invalid,
    Reused,
}

#[derive(Clone, Default)]
struct Books {
    debiting: Answering,
    recording: Answering,
    confirming: Answering,
    refunding: Answering,
    transferring: Transferring,
    inquiring: Inquiring,
    reconciling: Reconciling,
    balances: BTreeMap<String, i64>,
    accounts: BTreeMap<String, u32>,
    debits: BTreeMap<String, Debit>,
    recorded: BTreeMap<String, Recorded>,
    confirmed: BTreeSet<String>,
    claimed: BTreeSet<String>,
    recovered: BTreeSet<String>,
    refunds: BTreeMap<String, Refunded>,
    transfers: BTreeMap<String, Transfer>,
    landings: Vec<Landing>,
    asked: Vec<String>,
    wallet_complaints: Vec<String>,
    ledger_complaints: Vec<String>,
    refund_complaints: Vec<String>,
    bank_complaints: Vec<String>,
}

impl Books {
    fn debit(&mut self, id: &str, asked: Debit) -> Option<bool> {
        if let Some(first) = self.debits.get(id) {
            let same = Debit {
                applied: first.applied,
                ..asked.clone()
            };
            if *first != same {
                self.wallet_complaints
                    .push(format!("{id} was asked as {asked:?} after {first:?}"));
                return None;
            }
            return Some(first.applied);
        }
        let applied = match self.balances.get_mut(&asked.payer) {
            Some(balance) if *balance >= asked.amount => {
                *balance -= asked.amount;
                true
            }
            _ => false,
        };
        self.debits
            .insert(id.to_owned(), Debit { applied, ..asked });
        Some(applied)
    }

    fn receivable_of(&self, merchant: &str) -> i64 {
        self.refunds
            .values()
            .filter(|refund| refund.after_payout && refund.merchant == merchant)
            .map(|refund| refund.amount - refund.fee)
            .sum::<i64>()
            - self
                .recorded
                .values()
                .filter(|recorded| recorded.merchant == merchant)
                .map(|recorded| recorded.offset)
                .sum::<i64>()
    }

    fn stale_quote(&self, asked: &Recorded) -> bool {
        let Some(debit) = self.debits.get(&asked.debit) else {
            return false;
        };
        let original = debit.amount - debit.fee;
        let returned: i64 = self
            .refunds
            .values()
            .filter(|refund| refund.debit == asked.debit && !refund.after_payout)
            .map(|refund| refund.amount - refund.fee)
            .sum();
        debit.applied
            && debit.merchant == asked.merchant
            && asked.amount <= original
            && asked.amount > original - returned
    }

    fn record(&mut self, payment: &str, asked: Recorded) -> bool {
        if !self.recorded.contains_key(payment)
            && (asked.offset < 0
                || asked.offset > asked.amount
                || asked.offset > self.receivable_of(&asked.merchant))
        {
            self.refund_complaints.push(format!(
                "the payout of payment {payment} keeps back {} while merchant {} owes {}",
                asked.offset,
                asked.merchant,
                self.receivable_of(&asked.merchant)
            ));
            return false;
        }
        match self.recorded.get(payment) {
            Some(first) if *first != asked => {
                self.ledger_complaints.push(format!(
                    "the payout of payment {payment} was recorded as {asked:?} after {first:?}"
                ));
                false
            }
            Some(_) => true,
            None => {
                if !self
                    .debits
                    .get(&asked.debit)
                    .is_some_and(|debit| debit.applied)
                {
                    self.ledger_complaints.push(format!(
                        "the payout of payment {payment} was recorded and its debit {} never took the money",
                        asked.debit
                    ));
                }
                self.recorded.insert(payment.to_owned(), asked);
                true
            }
        }
    }

    fn refund(&mut self, key: &str, asked: Refunded) -> Result<bool, &'static str> {
        if let Some(first) = self.refunds.get(key) {
            let same = Refunded {
                after_payout: first.after_payout,
                ..asked.clone()
            };
            if *first == same {
                return Ok(first.after_payout);
            }
            self.refund_complaints
                .push(format!("{key} was asked as {asked:?} after {first:?}"));
            return Err("REFUND_RECORDED_OTHERWISE");
        }
        let Some(debit) = self
            .debits
            .get(&asked.debit)
            .filter(|debit| debit.applied)
            .cloned()
        else {
            self.refund_complaints.push(format!(
                "{key} names the debit {}, which took no money",
                asked.debit
            ));
            return Err("PAYMENT_DEBIT_NOT_IN_LEDGER");
        };
        let (amount, fee) = self
            .refunds
            .values()
            .filter(|refund| refund.payment == asked.payment)
            .fold((asked.amount, asked.fee), |(amount, fee), refund| {
                (amount + refund.amount, fee + refund.fee)
            });
        if debit.payer != asked.payer
            || debit.merchant != asked.merchant
            || asked.amount < 1
            || asked.fee < 0
            || asked.fee > asked.amount
            || amount > debit.amount
            || fee > debit.fee
        {
            self.refund_complaints.push(format!(
                "{key} was asked as {asked:?}, which the debit {debit:?} does not cover"
            ));
            return Err("REFUND_OVER_THE_PAYMENT");
        }
        *self.balances.entry(asked.payer.clone()).or_default() += asked.amount;
        let after_payout = self.recorded.contains_key(&asked.payment);
        self.refunds.insert(
            key.to_owned(),
            Refunded {
                after_payout,
                ..asked
            },
        );
        Ok(after_payout)
    }

    fn refunded_to(&self, payment: i64) -> (i64, i64) {
        let payment = payment.to_string();
        self.refunds
            .values()
            .filter(|refund| refund.payment == payment)
            .fold((0, 0), |(amount, fee), refund| {
                (amount + refund.amount, fee + refund.fee)
            })
    }

    fn transfer(&mut self, id: &str, account: &str, amount: i64) -> Transferred {
        if amount < 1 {
            return Transferred::Invalid;
        }
        let outcome = match self.transfers.get(id) {
            Some(first) if first.account != account || first.amount != amount => {
                self.bank_complaints.push(format!(
                    "{id} was sent to {account} by {amount} after {first:?}"
                ));
                return Transferred::Reused;
            }
            Some(first) => first.outcome,
            None => {
                let outcome = match self.transferring {
                    Transferring::Refuses => Outcome::Refused,
                    Transferring::RefusesAndMovesTheMoney => Outcome::MovedDespiteRefusal,
                    Transferring::Processes => Outcome::Processing,
                    Transferring::NeverReceives => Outcome::NeverReceived,
                    _ => Outcome::Landed,
                };
                self.transfers.insert(
                    id.to_owned(),
                    Transfer {
                        account: account.to_owned(),
                        amount,
                        outcome,
                        closed_by_hand: false,
                    },
                );
                if outcome.landed() {
                    self.lands(id, account, amount);
                }
                outcome
            }
        };
        Transferred::Answered(outcome)
    }

    fn lands(&mut self, id: &str, account: &str, amount: i64) {
        self.landings.push(Landing {
            id: id.to_owned(),
            account: account.to_owned(),
            amount,
        });
    }

    fn finishes_processing(&mut self) {
        let processing: Vec<(String, String, i64)> = self
            .transfers
            .iter_mut()
            .filter(|(_, transfer)| transfer.outcome == Outcome::Processing)
            .map(|(id, transfer)| {
                transfer.outcome = Outcome::Landed;
                (id.clone(), transfer.account.clone(), transfer.amount)
            })
            .collect();
        for (id, account, amount) in processing {
            self.lands(&id, &account, amount);
        }
    }

    fn cancels(&mut self, id: &str, by_hand: bool) -> Option<&'static str> {
        let unanswered = self.inquiring == Inquiring::DoesNotAnswer;
        let transfer = self.transfers.get_mut(id)?;
        Some(match transfer.outcome {
            Outcome::Landed | Outcome::MovedDespiteRefusal => "APPLIED",
            Outcome::Refused | Outcome::NeverReceived => "FAILED",
            Outcome::Cancelled => "VOIDED",
            Outcome::Processing if by_hand => {
                transfer.closed_by_hand = true;
                "CLOSED_AS_NOT_PAID"
            }
            Outcome::Processing if unanswered => "BANK_ANSWER_UNKNOWN",
            Outcome::Processing => {
                transfer.outcome = Outcome::Cancelled;
                "VOIDED"
            }
        })
    }

    fn closed_by_hand(&self, id: &str) -> bool {
        self.transfers
            .get(id)
            .is_some_and(|transfer| transfer.closed_by_hand)
    }

    fn account_of(&self, merchant: &str) -> String {
        format!(
            "{merchant}-{}",
            self.accounts.get(merchant).copied().unwrap_or_default()
        )
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Gate {
    armed: Option<Held>,
    parked: bool,
}

#[derive(Clone)]
struct World {
    books: Arc<Mutex<Books>>,
    gate: watch::Sender<Gate>,
    money: Arc<Money>,
}

impl World {
    fn beside(money: Arc<Money>) -> Self {
        Self {
            books: Arc::default(),
            gate: watch::Sender::new(Gate::default()),
            money,
        }
    }

    async fn the_payout_control_follows_the_ledger(&self) {
        match self.with(|books| books.reconciling) {
            Reconciling::Balanced => self.money.the_ledger_is(true).await,
            Reconciling::Off => self.money.the_ledger_is(false).await,
            Reconciling::DoesNotAnswer => {}
        }
    }

    async fn start(&self) -> jaypay_common::http_client::Url {
        url(serve(
            Router::new()
                .route("/memberships/{member}", get(membership))
                .route("/money/decrease", post(decrease))
                .route("/ledger/payouts", post(record_payout))
                .route("/ledger/payouts/confirm", post(confirm_payout))
                .route("/ledger/bank-claims/paid-twice", post(claim_paid_twice))
                .route("/ledger/bank-claims/recover", post(recover_claim))
                .route("/ledger/staff-alone-actions", post(acted_alone))
                .route("/ledger/refund-decisions", post(record_refund))
                .route("/ledger/reconciliation", get(reconciliation))
                .route("/ledger/merchants", get(merchant_ledgers))
                .route("/banking/account/{member}", get(account))
                .route("/banking/info", post(account_confirmed))
                .route("/banking/firmbanking/request", post(firmbanking))
                .route("/banking/firmbanking/inquire", post(inquire))
                .route("/banking/firmbanking/void", post(void))
                .route(
                    "/banking/firmbanking/close-as-not-paid",
                    post(close_as_not_paid),
                )
                .with_state(self.clone())
                .merge(self.money.routes()),
        )
        .await)
    }

    fn with<T>(&self, read: impl FnOnce(&mut Books) -> T) -> T {
        read(&mut self.books.lock().unwrap())
    }

    fn opens_again(&self, opening: &[i64]) {
        self.with(|books| {
            *books = Books {
                balances: opening
                    .iter()
                    .enumerate()
                    .map(|(index, balance)| (payer(index).to_string(), *balance))
                    .collect(),
                ..Books::default()
            };
        });
        self.gate.send_replace(Gate::default());
    }

    fn answers_again(&self) {
        self.with(|books| {
            books.debiting = Answering::Answers;
            books.recording = Answering::Answers;
            books.confirming = Answering::Answers;
            books.refunding = Answering::Answers;
            books.transferring = Transferring::Confirms;
            books.inquiring = Inquiring::Answers;
            books.reconciling = Reconciling::Balanced;
            books.finishes_processing();
        });
    }

    fn a_merchant_changes_its_account(&self, merchant: usize) {
        self.with(|books| {
            *books
                .accounts
                .entry(self::merchant(merchant).to_string())
                .or_default() += 1;
        });
    }

    fn sent(&self) -> usize {
        self.with(|books| books.asked.len())
    }

    fn holds_the_next_call(&self, held: Held) {
        self.gate.send_replace(Gate {
            armed: Some(held),
            parked: false,
        });
    }

    fn holds_no_call(&self) {
        self.gate.send_modify(|gate| gate.armed = None);
    }

    fn lets_go(&self) {
        self.gate.send_replace(Gate::default());
    }

    async fn holds_a_call(&self) {
        let _ = self.gate.subscribe().wait_for(|gate| gate.parked).await;
    }

    async fn park(&self, at: Held) {
        let parked = self.gate.send_if_modified(|gate| {
            let here = gate.armed == Some(at) && !gate.parked;
            if here {
                *gate = Gate {
                    armed: None,
                    parked: true,
                };
            }
            here
        });
        if parked {
            let _ = self.gate.subscribe().wait_for(|gate| !gate.parked).await;
        }
    }
}

fn unavailable() -> Response {
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

async fn membership(Path(member): Path<String>) -> Response {
    let corporate = member
        .parse::<i64>()
        .is_ok_and(|number| number >= FIRST_MERCHANT);
    Json(json!({
        "membershipId": member,
        "name": "Member",
        "email": "member@example.com",
        "address": "Seocho",
        "valid": true,
        "corp": corporate,
    }))
    .into_response()
}

async fn decrease(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let id = text(&request["requestId"]);
    let amount = request["amount"].as_i64().unwrap_or_default();
    let asked = Debit {
        payer: text(&request["targetMembershipId"]),
        merchant: text(&request["merchantId"]),
        amount,
        fee: request["fee"].as_i64().unwrap_or_default(),
        applied: false,
    };
    world.with(|books| {
        if books.debiting == Answering::DoesNotAnswer {
            return unavailable();
        }
        let applied = books.debit(&id, asked);
        if books.debiting == Answering::LosesTheAnswer {
            return unavailable();
        }
        match applied {
            Some(applied) => Json(json!({
                "moneyChangingRequestId": id,
                "moneyChangingType": 2,
                "moneyChangingResultStatus": if applied { 1 } else { 2 },
                "amount": amount,
            }))
            .into_response(),
            None => refused(StatusCode::CONFLICT, "REQUEST_ID_REUSED"),
        }
    })
}

async fn record_payout(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let payment = text(&request["paymentId"]);
    let asked = Recorded {
        debit: text(&request["debitRequestId"]),
        merchant: text(&request["merchantId"]),
        amount: request["amount"].as_i64().unwrap_or_default(),
        offset: request["offset"].as_i64().unwrap_or_default(),
    };
    world.with(|books| {
        if books.recording == Answering::DoesNotAnswer {
            return unavailable();
        }
        if asked.amount < 1 {
            return refused(StatusCode::BAD_REQUEST, "INVALID_AMOUNT");
        }
        if asked.offset < 0 || asked.offset > asked.amount {
            return refused(StatusCode::BAD_REQUEST, "INVALID_OFFSET");
        }
        let before = books.recorded.contains_key(&payment);
        let stale = !before && books.stale_quote(&asked);
        let recorded = !stale && books.record(&payment, asked);
        if books.recording == Answering::LosesTheAnswer {
            return unavailable();
        }
        if stale {
            return refused(StatusCode::CONFLICT, "PAYOUT_QUOTE_STALE");
        }
        if recorded {
            let kept = &books.recorded[&payment];
            Json(json!({
                "paymentId": payment,
                "recorded": if before { "BEFORE" } else { "NOW" },
                "entryKey": format!("payout:{payment}"),
                "debitRequestId": kept.debit,
                "merchantId": kept.merchant,
                "currency": "KRW",
                "amount": kept.amount,
                "owed": kept.amount,
                "offset": kept.offset,
                "sent": kept.amount - kept.offset,
                "controlRevision": null,
            }))
            .into_response()
        } else {
            refused(StatusCode::CONFLICT, "PAYOUT_RECORDED_OTHERWISE")
        }
    })
}

async fn confirm_payout(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let payment = text(&request["paymentId"]);
    world.with(|books| {
        if books.confirming == Answering::DoesNotAnswer {
            return unavailable();
        }
        if !books.recorded.contains_key(&payment) {
            return refused(StatusCode::CONFLICT, "PAYOUT_NOT_RECORDED");
        }
        books.confirmed.insert(payment.clone());
        if books.confirming == Answering::LosesTheAnswer {
            return unavailable();
        }
        Json(json!({ "paymentId": payment })).into_response()
    })
}

async fn claim_paid_twice(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let claim = text(&request["requestId"]);
    world.with(|books| books.claimed.insert(claim.clone()));
    Json(json!({"requestId": claim, "status": "RECOVERABLE"})).into_response()
}

async fn recover_claim(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let claim = text(&request["requestId"]);
    world.with(|books| {
        if !books.claimed.contains(&claim) {
            return refused(StatusCode::CONFLICT, "NO_BANK_CLAIM");
        }
        books.recovered.insert(claim.clone());
        Json(json!({"requestId": claim, "status": "RECOVERED"})).into_response()
    })
}

async fn acted_alone() -> Response {
    Json(json!({"recorded": true, "totalBefore": 0})).into_response()
}

async fn record_refund(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let payment = text(&request["paymentId"]);
    let refund = text(&request["refundId"]);
    let key = format!("refund:{payment}:{refund}");
    let asked = Refunded {
        payment: payment.clone(),
        debit: text(&request["debitRequestId"]),
        payer: text(&request["payerId"]),
        merchant: text(&request["merchantId"]),
        amount: request["amount"].as_i64().unwrap_or_default(),
        fee: request["fee"].as_i64().unwrap_or_default(),
        after_payout: false,
    };
    world.with(|books| {
        if books.refunding == Answering::DoesNotAnswer {
            return unavailable();
        }
        let recorded = books.refund(&key, asked.clone());
        if books.refunding == Answering::LosesTheAnswer {
            return unavailable();
        }
        match recorded {
            Ok(after_payout) => Json(json!({
                "paymentId": payment,
                "refundId": refund,
                "entryKey": key,
                "amount": asked.amount,
                "fee": asked.fee,
                "afterPayout": after_payout,
            }))
            .into_response(),
            Err(error) => refused(StatusCode::CONFLICT, error),
        }
    })
}

async fn reconciliation(State(world): State<World>) -> Response {
    let difference = match world.with(|books| books.reconciling) {
        Reconciling::Balanced => 0,
        Reconciling::Off => 5,
        Reconciling::DoesNotAnswer => return unavailable(),
    };
    world.the_payout_control_follows_the_ledger().await;
    if difference != 0 {
        world.money.reconciles().await;
    }
    Json(json!({
        "difference": difference,
        "unbalancedEntries": 0,
        "mismatchedWalletCount": 0,
    }))
    .into_response()
}

fn payment_of(key: &str) -> Option<i64> {
    key.strip_prefix("payment-")
        .and_then(|rest| rest.strip_suffix("-decrease"))
        .unwrap_or(key)
        .parse()
        .ok()
}

async fn merchant_ledgers(
    State(world): State<World>,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let up_to = asked
        .iter()
        .find(|(name, _)| name == "upTo")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .unwrap_or(i64::MAX);
    let counted = |key: &str| payment_of(key).is_none_or(|payment| payment <= up_to);
    world.with(|books| {
        if books.reconciling == Reconciling::DoesNotAnswer {
            return unavailable();
        }
        let mut fee_revenue = 0;
        let mut merchants: BTreeMap<String, [i64; 5]> = BTreeMap::new();
        for (key, debit) in &books.debits {
            if debit.applied && counted(key) {
                fee_revenue += debit.fee;
                merchants.entry(debit.merchant.clone()).or_default()[0] += debit.amount - debit.fee;
            }
        }
        for (payment, recorded) in &books.recorded {
            if counted(payment) {
                let held = merchants.entry(recorded.merchant.clone()).or_default();
                held[0] -= recorded.amount;
                held[4] -= recorded.offset;
                if books.confirmed.contains(payment) {
                    held[2] += recorded.amount - recorded.offset;
                } else {
                    held[1] += recorded.amount - recorded.offset;
                }
            }
        }
        for refund in books.refunds.values() {
            if counted(&refund.payment) {
                fee_revenue -= refund.fee;
                let held = merchants.entry(refund.merchant.clone()).or_default();
                if refund.after_payout {
                    held[4] += refund.amount - refund.fee;
                } else {
                    held[0] -= refund.amount - refund.fee;
                }
                if refund.amount > refund.fee {
                    held[3] += 1;
                }
            }
        }
        Json(json!({
            "feeRevenue": fee_revenue,
            "merchants": merchants
                .iter()
                .map(|(merchant, [payables, open, confirmed, refunds, receivable])| json!({
                    "merchantId": merchant,
                    "payables": payables,
                    "openPayouts": open,
                    "confirmedPayouts": confirmed,
                    "refunds": refunds,
                    "receivable": receivable,
                }))
                .collect::<Vec<_>>(),
            "nextAfter": null,
        }))
        .into_response()
    })
}

async fn account(State(world): State<World>, Path(member): Path<String>) -> Response {
    let number = world.with(|books| books.account_of(&member));
    Json(json!({
        "registeredBankAccountId": "1",
        "membershipId": member,
        "bankName": "jay-bank",
        "bankAccountNumber": number,
        "linkedStatusIsValid": true,
    }))
    .into_response()
}

async fn account_confirmed() -> Response {
    Json(json!({ "valid": true, "holderConfirmed": true })).into_response()
}

async fn firmbanking(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let id = text(&request["requestId"]);
    let to = text(&request["toBankAccountNumber"]);
    let amount = request["moneyAmount"].as_i64().unwrap_or_default();
    world.with(|books| books.asked.push(id.clone()));
    world.park(Held::BeforeTheBankActs).await;
    let transferring = world.with(|books| books.transferring);
    if transferring == Transferring::DoesNotAnswer {
        return unavailable();
    }
    let transferred = world.with(|books| books.transfer(&id, &to, amount));
    world.park(Held::AfterTheBankActs).await;
    if transferring == Transferring::LosesTheAnswer {
        return unavailable();
    }
    let outcome = match transferred {
        Transferred::Answered(outcome) => outcome,
        Transferred::Invalid => return refused(StatusCode::BAD_REQUEST, "INVALID_AMOUNT"),
        Transferred::Reused => return refused(StatusCode::CONFLICT, "REQUEST_ID_REUSED"),
    };
    let mut answer = match outcome {
        Outcome::Processing => {
            return refused(StatusCode::SERVICE_UNAVAILABLE, "TRANSFER_NOT_CONFIRMED");
        }
        Outcome::Landed => {
            json!({"transferStatus": "SUCCEEDED", "bankDecision": "ACCEPTED", "moneyMoved": true})
        }
        Outcome::MovedDespiteRefusal => {
            json!({"transferStatus": "SUCCEEDED", "bankDecision": "REFUSED", "moneyMoved": true, "refusalCode": "HOLDER_MISMATCH", "refusalMessage": "The holder differs"})
        }
        Outcome::Refused => {
            json!({"transferStatus": "FAILED", "bankDecision": "REFUSED", "moneyMoved": false, "refusalCode": "LIMIT_EXCEEDED", "refusalMessage": "Over the limit"})
        }
        Outcome::NeverReceived | Outcome::Cancelled => json!({"transferStatus": "FAILED"}),
    };
    answer["requestId"] = json!(id);
    answer["moneyAmount"] = json!(amount);
    Json(answer).into_response()
}

async fn inquire(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let id = text(&request["requestId"]);
    let outcome = world.with(|books| {
        if books.inquiring == Inquiring::DoesNotAnswer {
            return "BANK_DID_NOT_ANSWER";
        }
        match books.transfers.get(&id).map(|transfer| transfer.outcome) {
            None => "NO_TRANSFER",
            Some(Outcome::Landed) => "APPLIED",
            Some(Outcome::Refused) => "REFUSED",
            Some(Outcome::MovedDespiteRefusal) => "REFUSED_BUT_MOVED",
            Some(Outcome::Processing) => "STILL_PROCESSING",
            Some(Outcome::NeverReceived) => "NEVER_RECEIVED",
            Some(Outcome::Cancelled) => "VOIDED",
        }
    });
    Json(json!({
        "requestId": id,
        "outcome": outcome,
        "refusalCode": "LIMIT_EXCEEDED",
        "refusalMessage": "Over the limit",
    }))
    .into_response()
}

async fn void(State(world): State<World>, Json(request): Json<Value>) -> Response {
    cancelled(&world, &request, false)
}

async fn close_as_not_paid(State(world): State<World>, Json(request): Json<Value>) -> Response {
    cancelled(&world, &request, true)
}

fn cancelled(world: &World, request: &Value, by_hand: bool) -> Response {
    let id = text(&request["requestId"]);
    match world.with(|books| books.cancels(&id, by_hand)) {
        Some(outcome) => Json(json!({"requestId": id, "outcome": outcome})).into_response(),
        None => refused(StatusCode::INTERNAL_SERVER_ERROR, "NO_TRANSFER"),
    }
}

#[derive(Clone, Debug)]
enum Event {
    Pay {
        payer: usize,
        merchant: usize,
        price: i64,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    PayAgain {
        payment: usize,
    },
    PayTwiceAtOnce {
        payer: usize,
        merchants: [usize; 2],
        prices: [i64; 2],
    },
    WalletIsToppedUp {
        payer: usize,
        amount: i64,
    },
    MoneyDebits(Answering),
    Sweeps {
        at_once: usize,
    },
    SweepDies {
        at: &'static str,
    },
    OperatorRetries {
        payment: usize,
        dies_at: Option<&'static str>,
    },
    OperatorAsksTheBankAgain {
        payment: usize,
        dies_at: Option<&'static str>,
    },
    OperatorSendsANewAttempt {
        payment: usize,
        dies_at: Option<&'static str>,
    },
    OperatorClosesAsNotPaid {
        payment: usize,
        dies_at: Option<&'static str>,
    },
    UnansweredPayoutsWaitTooLong,
    Settles {
        runs: usize,
    },
    SettlementDies {
        at: &'static str,
        passes_first: usize,
    },
    RunStalls {
        held: Held,
        meanwhile: Meanwhile,
    },
    BankTransfers(Transferring),
    BankAnswersInquiries(Inquiring),
    BankFinishesProcessing,
    LedgerRecords(Answering),
    LedgerConfirms(Answering),
    LedgerReconciles(Reconciling),
    AdminLiftsTheStop,
    MerchantChangesItsAccount {
        merchant: usize,
    },
    MerchantIsSwitched {
        merchant: usize,
        on: bool,
        fee_rate: i64,
    },
    StaffRefund {
        payment: usize,
        amount: Option<i64>,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    LedgerRefunds(Answering),
    RefundsAreSwept {
        dies_at: Option<&'static str>,
    },
}

#[derive(Clone, Debug)]
struct Drawn {
    opening: Vec<i64>,
    payments: usize,
}

struct Orders;

fn death_at(points: &'static [&'static str]) -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        5 => Just(None),
        1 => select(points).prop_map(Some),
    ]
}

fn answering() -> impl Strategy<Value = Answering> {
    select(vec![
        Answering::Answers,
        Answering::DoesNotAnswer,
        Answering::LosesTheAnswer,
    ])
}

fn points_of_a_run() -> Vec<&'static str> {
    OF_A_SETTLEMENT
        .iter()
        .chain(OF_AN_INQUIRY)
        .copied()
        .collect()
}

fn every_point() -> impl Iterator<Item = &'static str> {
    points_of_a_run()
        .into_iter()
        .chain(OF_A_REQUEST.iter().copied())
        .chain(OF_A_SWEEP.iter().copied())
        .chain(OF_A_REVIEW_RETRY.iter().copied())
        .chain(OF_AN_ASK.iter().copied())
        .chain(OF_A_REFUND.iter().copied())
        .chain(OF_A_REFUND_SWEEP.iter().copied())
        .chain(OF_AN_INQUIRY.iter().copied())
        .chain(OF_A_NEW_ATTEMPT.iter().copied())
        .chain(OF_A_CLOSE_AS_NOT_PAID.iter().copied())
}

impl ReferenceStateMachine for Orders {
    type State = Drawn;
    type Transition = Event;

    fn init_state() -> BoxedStrategy<Drawn> {
        proptest::collection::vec(0..=1000_i64, PAYERS)
            .prop_map(|opening| Drawn {
                opening,
                payments: 0,
            })
            .boxed()
    }

    fn transitions(drawn: &Drawn) -> BoxedStrategy<Event> {
        let payers = 0..PAYERS;
        let merchants = 0..MERCHANTS;
        let mut events = vec![
            (
                6,
                (
                    payers.clone(),
                    merchants.clone(),
                    1..=600_i64,
                    1..=3_usize,
                    death_at(OF_A_REQUEST),
                )
                    .prop_map(|(payer, merchant, price, copies, dies_at)| Event::Pay {
                        payer,
                        merchant,
                        price,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ),
            (
                1,
                (
                    payers.clone(),
                    [merchants.clone(), merchants.clone()],
                    [1..=600_i64, 1..=600_i64],
                )
                    .prop_map(|(payer, merchants, prices)| Event::PayTwiceAtOnce {
                        payer,
                        merchants,
                        prices,
                    })
                    .boxed(),
            ),
            (
                1,
                (payers, 1..=600_i64)
                    .prop_map(|(payer, amount)| Event::WalletIsToppedUp { payer, amount })
                    .boxed(),
            ),
            (2, answering().prop_map(Event::MoneyDebits).boxed()),
            (
                4,
                (1..=3_usize)
                    .prop_map(|at_once| Event::Sweeps { at_once })
                    .boxed(),
            ),
            (
                1,
                select(OF_A_SWEEP)
                    .prop_map(|at| Event::SweepDies { at })
                    .boxed(),
            ),
            (
                8,
                (1..=4_usize)
                    .prop_map(|runs| Event::Settles { runs })
                    .boxed(),
            ),
            (
                3,
                (select(points_of_a_run()), 0..=1_usize)
                    .prop_map(|(at, passes_first)| Event::SettlementDies { at, passes_first })
                    .boxed(),
            ),
            (
                2,
                (
                    select(vec![Held::BeforeTheBankActs, Held::AfterTheBankActs]),
                    select(vec![
                        Meanwhile::AnotherRunSettles,
                        Meanwhile::EveryMerchantChangesItsAccountAndAnotherRunSettles,
                        Meanwhile::EveryMerchantIsSwitchedOff,
                        Meanwhile::EveryPaymentIsRefunded,
                    ]),
                )
                    .prop_map(|(held, meanwhile)| Event::RunStalls { held, meanwhile })
                    .boxed(),
            ),
            (
                3,
                select(vec![
                    Transferring::Confirms,
                    Transferring::Refuses,
                    Transferring::RefusesAndMovesTheMoney,
                    Transferring::Processes,
                    Transferring::NeverReceives,
                    Transferring::DoesNotAnswer,
                    Transferring::LosesTheAnswer,
                ])
                .prop_map(Event::BankTransfers)
                .boxed(),
            ),
            (
                1,
                select(vec![Inquiring::Answers, Inquiring::DoesNotAnswer])
                    .prop_map(Event::BankAnswersInquiries)
                    .boxed(),
            ),
            (1, Just(Event::BankFinishesProcessing).boxed()),
            (1, Just(Event::UnansweredPayoutsWaitTooLong).boxed()),
            (1, answering().prop_map(Event::LedgerRecords).boxed()),
            (1, answering().prop_map(Event::LedgerConfirms).boxed()),
            (1, answering().prop_map(Event::LedgerRefunds).boxed()),
            (
                2,
                death_at(OF_A_REFUND_SWEEP)
                    .prop_map(|dies_at| Event::RefundsAreSwept { dies_at })
                    .boxed(),
            ),
            (
                1,
                select(vec![
                    Reconciling::Balanced,
                    Reconciling::Off,
                    Reconciling::DoesNotAnswer,
                ])
                .prop_map(Event::LedgerReconciles)
                .boxed(),
            ),
            (1, Just(Event::AdminLiftsTheStop).boxed()),
            (
                2,
                merchants
                    .clone()
                    .prop_map(|merchant| Event::MerchantChangesItsAccount { merchant })
                    .boxed(),
            ),
            (
                1,
                (
                    merchants,
                    any::<bool>(),
                    select(FEE_RATES_THAT_LEAVE_A_PAYOUT.to_vec()),
                )
                    .prop_map(|(merchant, on, fee_rate)| Event::MerchantIsSwitched {
                        merchant,
                        on,
                        fee_rate,
                    })
                    .boxed(),
            ),
        ];
        if drawn.payments > 0 {
            events.push((
                2,
                (0..drawn.payments)
                    .prop_map(|payment| Event::PayAgain { payment })
                    .boxed(),
            ));
            events.push((
                1,
                (0..drawn.payments, death_at(OF_A_REVIEW_RETRY))
                    .prop_map(|(payment, dies_at)| Event::OperatorRetries { payment, dies_at })
                    .boxed(),
            ));
            events.push((
                2,
                (0..drawn.payments, death_at(OF_AN_ASK))
                    .prop_map(|(payment, dies_at)| Event::OperatorAsksTheBankAgain {
                        payment,
                        dies_at,
                    })
                    .boxed(),
            ));
            events.push((
                1,
                (0..drawn.payments, death_at(OF_A_NEW_ATTEMPT))
                    .prop_map(|(payment, dies_at)| Event::OperatorSendsANewAttempt {
                        payment,
                        dies_at,
                    })
                    .boxed(),
            ));
            events.push((
                2,
                (0..drawn.payments, death_at(OF_A_CLOSE_AS_NOT_PAID))
                    .prop_map(|(payment, dies_at)| Event::OperatorClosesAsNotPaid {
                        payment,
                        dies_at,
                    })
                    .boxed(),
            ));
            events.push((
                4,
                (
                    0..drawn.payments,
                    proptest::option::of(1..=600_i64),
                    1..=2_usize,
                    death_at(OF_A_REFUND),
                )
                    .prop_map(|(payment, amount, copies, dies_at)| Event::StaffRefund {
                        payment,
                        amount,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ));
        }
        Union::new_weighted(events).boxed()
    }

    fn apply(mut drawn: Drawn, event: &Event) -> Drawn {
        match event {
            Event::Pay { .. } => drawn.payments += 1,
            Event::PayTwiceAtOnce { .. } => drawn.payments += 2,
            _ => {}
        }
        drawn
    }

    fn preconditions(drawn: &Drawn, event: &Event) -> bool {
        match event {
            Event::PayAgain { payment }
            | Event::OperatorRetries { payment, .. }
            | Event::OperatorAsksTheBankAgain { payment, .. }
            | Event::StaffRefund { payment, .. }
            | Event::OperatorSendsANewAttempt { payment, .. }
            | Event::OperatorClosesAsNotPaid { payment, .. } => *payment < drawn.payments,
            _ => true,
        }
    }
}

#[derive(Debug)]
struct Broken {
    invariant: &'static str,
    detail: String,
}

impl fmt::Display for Broken {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(text, "{}\n{}", self.invariant, self.detail)
    }
}

fn broken(invariant: &'static str, detail: impl Into<String>) -> Result<(), Broken> {
    Err(Broken {
        invariant,
        detail: detail.into(),
    })
}

fn holds(
    invariant: &'static str,
    held: bool,
    detail: impl FnOnce() -> String,
) -> Result<(), Broken> {
    if held {
        Ok(())
    } else {
        broken(invariant, detail())
    }
}

fn no_panic<T>(joined: Result<T, JoinError>) -> Result<(), Broken> {
    match joined {
        Err(death) if death.is_panic() => broken(NO_WORKER_PANICS, death.to_string()),
        _ => Ok(()),
    }
}

fn payer(index: usize) -> i64 {
    FIRST_PAYER + i64::try_from(index).unwrap()
}

fn merchant(index: usize) -> i64 {
    FIRST_MERCHANT + i64::try_from(index).unwrap()
}

fn payment_of_debit(id: &str) -> Option<i64> {
    id.strip_prefix("payment-")?
        .strip_suffix("-decrease")?
        .parse()
        .ok()
}

fn attempt_of(id: &str) -> Option<(i64, i32)> {
    let numbers = id.strip_prefix("settlement-")?;
    match numbers.split_once('-') {
        None => Some((numbers.parse().ok()?, 1)),
        Some((payment, attempt)) => Some((payment.parse().ok()?, attempt.parse().ok()?)),
    }
}

fn paid_twice_by_hand(
    landed: &BTreeMap<i64, Vec<&Landing>>,
    attempts: &BTreeMap<i64, Vec<Attempt>>,
    books: &Books,
) -> BTreeSet<i64> {
    landed
        .iter()
        .filter(|(payment, landings)| {
            landings.len() == 2
                && landings.iter().any(|landing| {
                    books.closed_by_hand(&landing.id)
                        && attempts.get(payment).is_some_and(|all| {
                            all.iter().any(|attempt| {
                                attempt.request_id == landing.id
                                    && matches!(
                                        attempt.status.as_str(),
                                        "CLOSED_AS_NOT_PAID" | "CLOSED_BUT_PAID"
                                    )
                            })
                        })
                })
        })
        .map(|(payment, _)| *payment)
        .collect()
}

fn request_id_of(payment_id: i64, attempt: i32) -> String {
    if attempt == 1 {
        format!("settlement-{payment_id}")
    } else {
        format!("settlement-{payment_id}-{attempt}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Paid,
    Failed,
    NotConfirmed,
    MerchantSuspended,
    Lost,
    Other(String),
}

struct Asked {
    request_id: String,
    payer: usize,
    merchant: usize,
    price: i64,
    answers: Vec<Answer>,
}

#[derive(Debug, sqlx::FromRow)]
struct Stored {
    id: i64,
    request_id: String,
    payer: i64,
    merchant: i64,
    price: i64,
    fee: i64,
    payout: i64,
    status: String,
    sweeps: i32,
    refunded: i64,
    refunded_fee: i64,
    owed: Option<i64>,
    kept: Option<i64>,
}

impl Stored {
    fn due(&self) -> i64 {
        self.payout - (self.refunded - self.refunded_fee)
    }

    fn sent(&self) -> i64 {
        self.owed
            .map_or_else(|| self.due(), |owed| owed - self.kept.unwrap_or(0))
    }

    fn owes_no_payout(&self) -> bool {
        self.owed.is_none() && self.due() == 0
    }
}

#[derive(Debug, sqlx::FromRow)]
struct RefundRow {
    id: i64,
    payment: i64,
    amount: i64,
    fee_back: i64,
    status: String,
    entry_key: Option<String>,
}

#[derive(Debug)]
struct Attempt {
    attempt: i32,
    request_id: String,
    amount: i64,
    account: String,
    status: String,
}

struct Before {
    stopped: bool,
    reconciling: Reconciling,
    sent: usize,
    switched_off: BTreeSet<i64>,
}

struct Stack {
    payments: Arc<Payments>,
    service: String,
    database: Database,
    world: World,
    failpoints: Arc<FailPointRegistry>,
    client: reqwest::Client,
    steps: Mutex<WaitingSteps>,
    _postgres: Postgres,
}

struct Run<'a> {
    stack: &'a Stack,
    opening: Vec<i64>,
    topped_up: Vec<i64>,
    asked: Vec<Asked>,
    refunds_asked: usize,
    refunds_answered_succeeded: BTreeSet<i64>,
    published: BTreeMap<(String, String), usize>,
    refusals: BTreeMap<String, usize>,
}

fn is_published_once(step: &str, outcome: &str) -> bool {
    match step {
        "PAYER_DEBITED" => true,
        "PAYMENT_REQUESTED" | "SETTLEMENT_STARTED" | "MERCHANT_PAID_OUT" => outcome == "SUCCEEDED",
        _ => false,
    }
}

async fn at_once<T, F>(copies: usize, work: impl Fn() -> F) -> Vec<Result<T, JoinError>>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let running: Vec<_> = (0..copies).map(|_| tokio::spawn(work())).collect();
    let mut done = Vec::with_capacity(copies);
    for task in running {
        done.push(task.await);
    }
    done
}

async fn answer_of(request: reqwest::RequestBuilder) -> Answer {
    let Ok(answer) = request.send().await else {
        return Answer::Lost;
    };
    let status = answer.status();
    let text = answer.text().await.unwrap_or_default();
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status == StatusCode::SERVICE_UNAVAILABLE && body["error"] == "RECORD_BUSY" {
        return Answer::Lost;
    }
    let said = body["paymentStatus"]
        .as_str()
        .or(body["error"].as_str())
        .unwrap_or_default();
    match (status, said) {
        (StatusCode::OK, "PAID" | "SETTLED") => Answer::Paid,
        (StatusCode::OK, "FAILED") => Answer::Failed,
        (StatusCode::SERVICE_UNAVAILABLE, "PAYMENT_NOT_CONFIRMED") => Answer::NotConfirmed,
        (StatusCode::BAD_REQUEST, "MERCHANT_SUSPENDED") => Answer::MerchantSuspended,
        _ => Answer::Other(format!("{status} {text}")),
    }
}

impl Stack {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let control = Arc::new(Money::beside(&postgres, BALANCED).await);
        let world = World::beside(control.clone());
        let neighbour = world.start().await;
        let money = neighbour.clone();
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        let (flow, steps) = FlowEvents::waiting();
        let payments = Arc::new(
            payment_service::payments(
                database.clone(),
                Neighbours {
                    membership: neighbour.clone(),
                    banking: neighbour.clone(),
                    money: neighbour,
                },
                flow,
                metrics.clone(),
                test_policy(),
                support::test_encryption(),
            )
            .unwrap(),
        );
        control.is_adopted_by(&payments).await;
        let (router, _) =
            support::staffed_router(payments.clone(), database.pool().clone(), money, &metrics);
        let app = App::with_database(router, metrics, database.clone());
        Self {
            failpoints: payments.failpoints(),
            payments,
            service: format!("http://{}", serve(app.service).await),
            database,
            world,
            client: support::settlement_manager_client(),
            steps: Mutex::new(steps),
            _postgres: postgres,
        }
    }

    fn pool(&self) -> &PgPool {
        self.database.pool()
    }

    fn takes_flow_steps(&self) -> Vec<Value> {
        let mut steps = self.steps.lock().unwrap();
        let mut taken = Vec::new();
        while let Ok((step, _)) = steps.try_recv() {
            taken.push(serde_json::to_value(step).unwrap());
        }
        taken
    }

    async fn starts_empty(&self, opening: &[i64]) {
        sqlx::query(
            "TRUNCATE refund, payment, merchant, merchant_admission, payout, payout_payment, \
             payout_stop, review_action, merchant_reconciliation_mismatch, \
             merchant_reconciliation_run RESTART IDENTITY CASCADE",
        )
        .execute(self.pool())
        .await
        .unwrap();
        self.world.opens_again(opening);
        self.world.money.stops_nothing().await;
        for index in 0..MERCHANTS {
            self.admits(index).await;
        }
        let mut steps = self.steps.lock().unwrap();
        while steps.try_recv().is_ok() {}
    }

    async fn dying_at<T>(
        &self,
        point: Option<(&'static str, usize)>,
        work: impl Future<Output = T>,
    ) -> T {
        if let Some((point, passes_first)) = point {
            let how = if passes_first == 0 {
                "panic".to_owned()
            } else {
                format!("{passes_first}*off->panic")
            };
            fail_parallel::cfg(self.failpoints.clone(), point, &how).unwrap();
        }
        let done = work.await;
        if let Some((point, _)) = point {
            fail_parallel::remove(self.failpoints.clone(), point);
        }
        done
    }

    fn request(&self, asked: &Asked) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/payment/request", self.service))
            .header("content-type", "application/json")
            .body(payment_body(
                &asked.request_id,
                &payer(asked.payer).to_string(),
                &merchant(asked.merchant).to_string(),
                &asked.price.to_string(),
            ))
    }

    async fn sweeps(&self, copies: usize) -> Result<(), Broken> {
        let payments = &self.payments;
        for swept in at_once(copies, || {
            let payments = payments.clone();
            async move { payments.sweep().await.is_ok() }
        })
        .await
        {
            no_panic(swept)?;
        }
        Ok(())
    }

    async fn a_sweep_dies(&self, at: &'static str) {
        let payments = self.payments.clone();
        let _ = self
            .dying_at(
                Some((at, 0)),
                tokio::spawn(async move { payments.sweep().await.is_ok() }),
            )
            .await;
    }

    async fn settles(&self, runs: usize) -> Result<(), Broken> {
        let payments = &self.payments;
        for run in at_once(runs, || {
            let payments = payments.clone();
            async move { payments.settle_paid_payments().await.is_ok() }
        })
        .await
        {
            no_panic(run)?;
        }
        Ok(())
    }

    async fn a_run_dies(&self, at: &'static str, passes_first: usize) {
        let payments = self.payments.clone();
        let _ = self
            .dying_at(
                Some((at, passes_first)),
                tokio::spawn(async move { payments.settle_paid_payments().await.is_ok() }),
            )
            .await;
    }

    async fn a_run_stalls(&self, held: Held, meanwhile: Meanwhile) -> Result<(), Broken> {
        self.world.holds_the_next_call(held);
        let payments = self.payments.clone();
        let mut stalled =
            tokio::spawn(async move { payments.settle_paid_payments().await.is_ok() });
        let ended = tokio::select! {
            ended = &mut stalled => Some(ended),
            () = self.world.holds_a_call() => None,
        };
        self.world.holds_no_call();
        let ended = match ended {
            Some(ended) => ended,
            None => match meanwhile {
                Meanwhile::AnotherRunSettles => {
                    let another = self.settles(1).await;
                    self.world.lets_go();
                    let ended = stalled.await;
                    another?;
                    ended
                }
                Meanwhile::EveryMerchantChangesItsAccountAndAnotherRunSettles => {
                    for merchant in 0..MERCHANTS {
                        self.world.a_merchant_changes_its_account(merchant);
                    }
                    let another = self.settles(1).await;
                    self.world.lets_go();
                    let ended = stalled.await;
                    another?;
                    ended
                }
                Meanwhile::EveryMerchantIsSwitchedOff => {
                    let switched_on = self.merchants().await;
                    for merchant in 0..MERCHANTS {
                        self.switches(merchant, false, None).await;
                    }
                    self.world.lets_go();
                    let ended = stalled.await;
                    let sent = self.world.sent();
                    let later = self.settles(1).await;
                    let sent_later = self.world.sent() - sent;
                    for merchant in 0..MERCHANTS {
                        let (on, fee_rate) = switched_on
                            .get(&merchant)
                            .map_or((true, None), |(on, fee_rate)| (*on, Some(*fee_rate)));
                        self.switches(merchant, on, fee_rate).await;
                    }
                    later?;
                    holds(SWITCHED_OFF_IS_NOT_PAID, sent_later == 0, || {
                        format!(
                            "a run that started after every merchant was switched off sent {sent_later} transfers"
                        )
                    })?;
                    ended
                }
                Meanwhile::EveryPaymentIsRefunded => {
                    let refunded = self.refunds_every_payment().await;
                    self.world.lets_go();
                    let ended = stalled.await;
                    refunded?;
                    ended
                }
            },
        };
        self.world.lets_go();
        no_panic(ended)
    }

    async fn merchants(&self) -> BTreeMap<usize, (bool, i64)> {
        let mut stored = BTreeMap::new();
        for index in 0..MERCHANTS {
            let found: Option<(String, i32)> = sqlx::query_as(
                "SELECT merchant_status, fee_rate_basis_points FROM merchant \
                 WHERE merchant_id = $1",
            )
            .bind(merchant(index))
            .fetch_optional(self.pool())
            .await
            .unwrap();
            if let Some((status, fee_rate)) = found {
                stored.insert(index, (status == "ACTIVE", i64::from(fee_rate)));
            }
        }
        stored
    }

    async fn admits(&self, index: usize) {
        let answer = self
            .client
            .put(format!(
                "{}/merchants/{}/admission",
                self.service,
                merchant(index)
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({
                "businessNumber": support::business_number(u32::try_from(index).unwrap() + 1),
                "representativeName": "Kim Representative",
                "termsAccepted": true,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
    }

    async fn switches(&self, index: usize, on: bool, fee_rate: Option<i64>) {
        let fee_rate = match fee_rate {
            Some(fee_rate) => fee_rate,
            None => self
                .merchants()
                .await
                .get(&index)
                .map_or(i64::from(test_policy().fee_rate.basis_points()), |stored| {
                    stored.1
                }),
        };
        let answer = self
            .client
            .put(format!("{}/merchants/{}", self.service, merchant(index)))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({
                "feeRateBasisPoints": fee_rate,
                "merchantStatus": if on { "ACTIVE" } else { "SUSPENDED" },
                "reasonCode": "OTHER",
                "reason": "The merchant is switched as the order of events says",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
    }

    async fn lifts_the_stop(&self) -> StatusCode {
        self.world.the_payout_control_follows_the_ledger().await;
        let lift = self
            .world
            .money
            .naming_the_block(
                json!({ "reasonCode": "OTHER", "reason": "The ledger was looked at" }),
            )
            .await;
        self.client
            .post(format!("{}/settlement/payout-stop/lift", self.service))
            .header("x-jaypay-staff", STAFF)
            .json(&lift)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn negative_merchants(&self) -> BTreeSet<i64> {
        self.get("/settlement/negative-balances").await["merchants"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|negative| negative["merchantId"].as_str()?.parse().ok())
            .collect()
    }

    async fn refunds_every_payment(&self) -> Result<(), Broken> {
        for payment in self.stored().await.values() {
            if !matches!(payment.status.as_str(), "PAID" | "SETTLED") {
                continue;
            }
            let answer = self
                .client
                .post(format!("{}/payments/{}/refunds", self.service, payment.id))
                .header("x-jaypay-staff", STAFF)
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&json!({"reason": "DUPLICATE", "memo": "the payout waits for the bank"}))
                .send()
                .await;
            let status = answer.as_ref().map(reqwest::Response::status);
            holds(
                ANSWERS_STAY_TRUE,
                matches!(
                    status,
                    Err(_) | Ok(StatusCode::CREATED | StatusCode::CONFLICT)
                ),
                || {
                    format!(
                        "the refund of payment {} while a payout waits for the bank was answered {status:?}",
                        payment.id
                    )
                },
            )?;
        }
        Ok(())
    }

    async fn get(&self, path: &str) -> Value {
        let answer = self
            .client
            .get(format!("{}{path}", self.service))
            .header("x-jaypay-service", support::TEST_SERVICE)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        answer.json().await.unwrap()
    }

    async fn payouts_in(&self, status: &str) -> Vec<Value> {
        let mut payouts = Vec::new();
        let mut path = format!("/settlement/payouts?status={status}&size=200");
        loop {
            let page = self.get(&path).await;
            payouts.extend(page["payouts"].as_array().unwrap().iter().cloned());
            let Some(before) = page["nextBefore"].as_i64() else {
                return payouts;
            };
            path = format!("/settlement/payouts?status={status}&size=200&before={before}");
        }
    }

    async fn stopped(&self) -> bool {
        !self.world.money.open_blocks().await.is_empty()
    }

    async fn before(&self) -> Before {
        let switched_off: Vec<i64> = sqlx::query_scalar(
            "SELECT merchant_id FROM merchant WHERE merchant_status <> 'ACTIVE'",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        Before {
            stopped: self.stopped().await,
            reconciling: self.world.with(|books| books.reconciling),
            sent: self.world.sent(),
            switched_off: switched_off.into_iter().collect(),
        }
    }

    async fn sent_only_what_it_may(&self, before: &Before) -> Result<(), Broken> {
        let sent = self.world.with(|books| books.asked[before.sent..].to_vec());
        holds(
            PAYOUT_STOP_HOLDS,
            sent.is_empty() || (!before.stopped && before.reconciling == Reconciling::Balanced),
            || {
                format!(
                    "{sent:?} went to the bank, while a stop in force was {} and the ledger was {:?}",
                    before.stopped, before.reconciling
                )
            },
        )?;
        let stored = self.stored().await;
        for id in sent {
            let paid_to = attempt_of(&id)
                .and_then(|(payment, _)| stored.get(&payment))
                .map(|payment| payment.merchant);
            holds(
                SWITCHED_OFF_IS_NOT_PAID,
                paid_to.is_some_and(|merchant| !before.switched_off.contains(&merchant)),
                || {
                    format!(
                        "{id} went to the bank for the merchant {paid_to:?}, and {:?} were switched off before",
                        before.switched_off
                    )
                },
            )?;
        }
        Ok(())
    }

    async fn stored(&self) -> BTreeMap<i64, Stored> {
        let rows: Vec<Stored> = sqlx::query_as(
            "SELECT payment_id AS id, request_id, request_membership_id AS payer, \
             franchise_id AS merchant, request_price AS price, fee, payout, \
             payment_status AS status, sweep_attempts AS sweeps, refunded_amount AS refunded, \
             refunded_fee, payout_owed AS owed, payout_offset AS kept FROM payment ORDER BY payment_id",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        rows.into_iter()
            .map(|payment| (payment.id, payment))
            .collect()
    }

    async fn refunds(&self) -> Vec<RefundRow> {
        sqlx::query_as(
            "SELECT refund_id AS id, payment_id AS payment, amount, fee_back, \
             refund_status AS status, ledger_entry_key AS entry_key FROM refund ORDER BY refund_id",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    async fn refunds_sweep(&self) -> Result<(), Broken> {
        let payments = self.payments.clone();
        no_panic(tokio::spawn(async move { payments.sweep_refunds().await.is_ok() }).await)
    }

    async fn the_database_clock_passes_the_last_refund_try(&self) {
        while let Some(ahead) = sqlx::query_scalar::<_, f64>(
            "SELECT EXTRACT(EPOCH FROM max(last_tried_at) - now())::float8 FROM refund \
             WHERE refund_status = 'REQUESTED' HAVING max(last_tried_at) > now()",
        )
        .fetch_optional(self.pool())
        .await
        .unwrap()
        {
            tokio::time::sleep(Duration::from_secs_f64(ahead)).await;
        }
    }

    async fn a_refund_sweep_dies(&self, at: &'static str) {
        let payments = self.payments.clone();
        let _ = self
            .dying_at(
                Some((at, 0)),
                tokio::spawn(async move { payments.sweep_refunds().await.is_ok() }),
            )
            .await;
    }

    async fn attempts(&self) -> BTreeMap<i64, Vec<Attempt>> {
        let rows: Vec<(i64, i32, String, i64, String, String)> = sqlx::query_as(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.request_id, \
             payout.amount, payout.bank_account_number, payout.payout_status \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             ORDER BY payout_payment.payment_id, payout_payment.attempt",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        let mut attempts: BTreeMap<i64, Vec<Attempt>> = BTreeMap::new();
        for (payment, attempt, request_id, amount, account, status) in rows {
            attempts.entry(payment).or_default().push(Attempt {
                attempt,
                request_id,
                amount,
                account,
                status,
            });
        }
        attempts
    }

    async fn paid_twice(&self) -> BTreeSet<i64> {
        let attempts = self.attempts().await;
        self.world.with(|books| {
            let mut landed: BTreeMap<i64, Vec<&Landing>> = BTreeMap::new();
            for landing in &books.landings {
                if let Some((payment, _)) = attempt_of(&landing.id) {
                    landed.entry(payment).or_default().push(landing);
                }
            }
            paid_twice_by_hand(&landed, &attempts, books)
        })
    }

    async fn held_merchants(&self) -> BTreeSet<i64> {
        self.get("/settlement/merchant-reconciliation").await["mismatches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|mismatch| mismatch["merchantId"].as_str()?.parse().ok())
            .collect()
    }

    async fn conditions(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "payments:");
        for payment in self.stored().await.values() {
            let _ = writeln!(text, "  {payment:?}");
        }
        let _ = writeln!(text, "refunds:");
        for refund in self.refunds().await {
            let _ = writeln!(text, "  {refund:?}");
        }
        let _ = writeln!(text, "payout attempts:");
        for (payment, attempts) in self.attempts().await {
            for attempt in attempts {
                let _ = writeln!(text, "  of payment {payment}: {attempt:?}");
            }
        }
        let _ = writeln!(
            text,
            "merchants, switched on and their fee rate: {:?}",
            self.merchants().await
        );
        let _ = writeln!(text, "a payout stop is in force: {}", self.stopped().await);
        self.world.with(|books| {
            let _ = writeln!(text, "the wallets: {:?}", books.balances);
            let _ = writeln!(text, "the debits:");
            for (id, debit) in &books.debits {
                let _ = writeln!(text, "  {id}: {debit:?}");
            }
            let _ = writeln!(text, "the ledger recorded: {:?}", books.recorded);
            let _ = writeln!(text, "the ledger confirmed: {:?}", books.confirmed);
            let _ = writeln!(text, "the ledger refunded: {:?}", books.refunds);
            let _ = writeln!(text, "the bank:");
            for (id, transfer) in &books.transfers {
                let _ = writeln!(text, "  {id}: {transfer:?}");
            }
            let _ = writeln!(text, "  landed {:?}", books.landings);
            let _ = writeln!(text, "  was asked {:?}", books.asked);
            let _ = writeln!(text, "  accounts {:?}", books.accounts);
            let _ = writeln!(
                text,
                "complaints: {:?} {:?} {:?} {:?}",
                books.wallet_complaints,
                books.ledger_complaints,
                books.refund_complaints,
                books.bank_complaints
            );
        });
        text
    }

    async fn runs(
        &self,
        drawn: &Drawn,
        events: &[Event],
        seen: Option<&AtomicUsize>,
    ) -> Result<(), Broken> {
        self.starts_empty(&drawn.opening).await;
        let mut run = Run {
            stack: self,
            opening: drawn.opening.clone(),
            topped_up: vec![0; drawn.opening.len()],
            asked: Vec::new(),
            refunds_asked: 0,
            refunds_answered_succeeded: BTreeSet::new(),
            published: BTreeMap::new(),
            refusals: BTreeMap::new(),
        };
        let checked = async {
            run.holds_after_every_event().await?;
            for event in events {
                if let Some(seen) = seen {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
                let before = self.before().await;
                run.applies(event).await?;
                self.sent_only_what_it_may(&before).await?;
                run.holds_after_every_event().await?;
            }
            run.settles().await?;
            run.holds_after_every_event().await?;
            run.waits_where_a_person_finds_it().await?;
            run.operators_act().await?;
            run.holds_after_every_event().await?;
            run.holds_once_everything_ended().await
        };
        let outcome = timeout(A_CASE_ENDS_WITHIN, checked)
            .await
            .unwrap_or_else(|_| broken(A_CASE_ENDS, format!("not within {A_CASE_ENDS_WITHIN:?}")));
        for point in every_point() {
            fail_parallel::remove(self.failpoints.clone(), point);
        }
        self.world.lets_go();
        match outcome {
            Ok(()) => Ok(()),
            Err(mut failure) => {
                let _ = write!(failure.detail, "\n{}", self.conditions().await);
                Err(failure)
            }
        }
    }
}

impl Run<'_> {
    fn new_payment(&mut self, payer: usize, merchant: usize, price: i64) -> usize {
        self.asked.push(Asked {
            request_id: format!("order-{}", self.asked.len() + 1),
            payer,
            merchant,
            price,
            answers: Vec::new(),
        });
        self.asked.len() - 1
    }

    async fn pays(&mut self, payment: usize, copies: usize, dies_at: Option<&'static str>) {
        let stack = self.stack;
        let asked = &self.asked[payment];
        let answers = stack
            .dying_at(
                dies_at.map(|point| (point, 0)),
                at_once(copies, || answer_of(stack.request(asked))),
            )
            .await;
        self.asked[payment]
            .answers
            .extend(answers.into_iter().map(|answer| {
                answer.unwrap_or_else(|death| Answer::Other(format!("the request died: {death}")))
            }));
    }

    async fn payment_id_of(&self, payment: usize) -> Option<i64> {
        sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
            .bind(&self.asked[payment].request_id)
            .fetch_optional(self.stack.pool())
            .await
            .unwrap()
    }

    async fn an_operator_retries(
        &self,
        payment: usize,
        dies_at: Option<&'static str>,
    ) -> Result<(), Broken> {
        let stack = self.stack;
        let Some(id) = self.payment_id_of(payment).await else {
            return Ok(());
        };
        let retry = stack
            .client
            .post(format!("{}/payment/reviews/{id}/retry", stack.service))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "money-service answers again"}))
            .send();
        let answer = stack
            .dying_at(dies_at.map(|point| (point, 0)), retry)
            .await
            .map(|answer| answer.status());
        holds(
            ANSWERS_STAY_TRUE,
            matches!(answer, Err(_) | Ok(StatusCode::OK | StatusCode::CONFLICT)),
            || format!("the retry of payment {id} was answered {answer:?}"),
        )
    }

    async fn an_operator_acts_on_the_last_payout(
        &self,
        payment: usize,
        action: &str,
        dies_at: Option<&'static str>,
    ) -> Result<(), Broken> {
        let stack = self.stack;
        let Some(id) = self.payment_id_of(payment).await else {
            return Ok(());
        };
        let payout: Option<i64> = sqlx::query_scalar(
            "SELECT payout_id FROM payout_payment WHERE payment_id = $1 \
             ORDER BY attempt DESC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(stack.pool())
        .await
        .unwrap();
        let Some(payout) = payout else {
            return Ok(());
        };
        let ask = stack
            .client
            .post(format!(
                "{}/settlement/payouts/{payout}/{action}",
                stack.service
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "the bank answers again", "reference": "BANK-CASE-7"}))
            .send();
        let answer = stack
            .dying_at(dies_at.map(|point| (point, 0)), ask)
            .await
            .map(|answer| answer.status());
        holds(
            ANSWERS_STAY_TRUE,
            matches!(
                answer,
                Err(_)
                    | Ok(StatusCode::OK | StatusCode::CONFLICT | StatusCode::SERVICE_UNAVAILABLE)
            ),
            || {
                format!(
                    "the {action} of the payout {payout} of payment {id} was answered {answer:?}"
                )
            },
        )
    }

    async fn staff_refund(
        &mut self,
        payment: usize,
        amount: Option<i64>,
        copies: usize,
        dies_at: Option<&'static str>,
    ) -> Result<(), Broken> {
        let stack = self.stack;
        let Some(id) = self.payment_id_of(payment).await else {
            return Ok(());
        };
        self.refunds_asked += 1;
        let key = format!("refund-{}", self.refunds_asked);
        let mut body = json!({"reason": "REQUESTED_BY_CUSTOMER", "memo": "the customer asked"});
        if let Some(amount) = amount {
            body["amount"] = json!(amount);
        }
        let copies = if dies_at.is_some() { 1 } else { copies };
        let answers = stack
            .dying_at(
                dies_at.map(|point| (point, 0)),
                at_once(copies, || {
                    let sent = stack
                        .client
                        .post(format!("{}/payments/{id}/refunds", stack.service))
                        .header("x-jaypay-staff", STAFF)
                        .header("Idempotency-Key", &key)
                        .json(&body)
                        .send();
                    async move {
                        let answer = sent.await.ok()?;
                        let status = answer.status();
                        let body: Value = answer.json().await.unwrap_or(Value::Null);
                        Some((status, body))
                    }
                }),
            )
            .await;
        let mut taken = BTreeSet::new();
        for answer in answers {
            let Ok(Some((status, body))) = answer else {
                continue;
            };
            let refund_status = body["refundStatus"].as_str().unwrap_or_default();
            let error = body["error"].as_str().unwrap_or_default();
            if status == StatusCode::SERVICE_UNAVAILABLE && error == "RECORD_BUSY" {
                continue;
            }
            let expected = match status {
                StatusCode::CREATED => matches!(refund_status, "SUCCEEDED" | "REQUESTED"),
                StatusCode::CONFLICT => matches!(
                    error,
                    "PAYMENT_NOT_PAID" | "REFUND_OVER_THE_PAYMENT" | "REFUND_LIMIT_REACHED"
                ),
                _ => false,
            };
            holds(ANSWERS_STAY_TRUE, expected, || {
                format!("the refund {key} of payment {id} was answered {status} {body}")
            })?;
            if status == StatusCode::CREATED {
                let refund = body["refundId"].as_i64().unwrap_or_default();
                taken.insert(refund);
                if refund_status == "SUCCEEDED" {
                    self.refunds_answered_succeeded.insert(refund);
                }
            }
        }
        holds(REFUNDED_WITHIN_THE_PAYMENT, taken.len() <= 1, || {
            format!("the refund {key} of payment {id} was taken as {taken:?}")
        })
    }

    async fn applies(&mut self, event: &Event) -> Result<(), Broken> {
        let stack = self.stack;
        match *event {
            Event::Pay {
                payer,
                merchant,
                price,
                copies,
                dies_at,
            } => {
                let payment = self.new_payment(payer, merchant, price);
                let copies = if dies_at.is_some() { 1 } else { copies };
                self.pays(payment, copies, dies_at).await;
            }
            Event::PayAgain { payment } => self.pays(payment, 1, None).await,
            Event::PayTwiceAtOnce {
                payer,
                merchants,
                prices,
            } => {
                let first = self.new_payment(payer, merchants[0], prices[0]);
                let second = self.new_payment(payer, merchants[1], prices[1]);
                let (one, other) = tokio::join!(
                    answer_of(stack.request(&self.asked[first])),
                    answer_of(stack.request(&self.asked[second])),
                );
                self.asked[first].answers.push(one);
                self.asked[second].answers.push(other);
            }
            Event::WalletIsToppedUp { payer, amount } => {
                self.topped_up[payer] += amount;
                stack.world.with(|books| {
                    *books
                        .balances
                        .entry(self::payer(payer).to_string())
                        .or_default() += amount;
                });
            }
            Event::MoneyDebits(debiting) => stack.world.with(|books| books.debiting = debiting),
            Event::Sweeps { at_once } => stack.sweeps(at_once).await?,
            Event::SweepDies { at } => stack.a_sweep_dies(at).await,
            Event::OperatorRetries { payment, dies_at } => {
                self.an_operator_retries(payment, dies_at).await?;
            }
            Event::OperatorAsksTheBankAgain { payment, dies_at } => {
                self.an_operator_acts_on_the_last_payout(payment, "ask-again", dies_at)
                    .await?;
            }
            Event::OperatorSendsANewAttempt { payment, dies_at } => {
                self.an_operator_acts_on_the_last_payout(payment, "new-attempt", dies_at)
                    .await?;
            }
            Event::OperatorClosesAsNotPaid { payment, dies_at } => {
                self.an_operator_acts_on_the_last_payout(payment, "close-as-not-paid", dies_at)
                    .await?;
            }
            Event::UnansweredPayoutsWaitTooLong => {
                sqlx::query(
                    "UPDATE payout SET unanswered_since = unanswered_since - interval '1 day' \
                     WHERE unanswered_since IS NOT NULL",
                )
                .execute(stack.pool())
                .await
                .unwrap();
            }
            Event::Settles { runs } => stack.settles(runs).await?,
            Event::SettlementDies { at, passes_first } => stack.a_run_dies(at, passes_first).await,
            Event::RunStalls { held, meanwhile } => stack.a_run_stalls(held, meanwhile).await?,
            Event::BankTransfers(transferring) => {
                stack.world.with(|books| books.transferring = transferring);
            }
            Event::BankAnswersInquiries(inquiring) => {
                stack.world.with(|books| books.inquiring = inquiring);
            }
            Event::BankFinishesProcessing => stack.world.with(Books::finishes_processing),
            Event::LedgerRecords(recording) => {
                stack.world.with(|books| books.recording = recording);
            }
            Event::LedgerConfirms(confirming) => {
                stack.world.with(|books| books.confirming = confirming);
            }
            Event::LedgerReconciles(reconciling) => {
                stack.world.with(|books| books.reconciling = reconciling);
            }
            Event::AdminLiftsTheStop => {
                let answer = stack.lifts_the_stop().await;
                holds(
                    ANSWERS_STAY_TRUE,
                    matches!(answer, StatusCode::OK | StatusCode::CONFLICT),
                    || format!("the lift of the payout stop was answered {answer}"),
                )?;
            }
            Event::MerchantChangesItsAccount { merchant } => {
                stack.world.a_merchant_changes_its_account(merchant);
            }
            Event::MerchantIsSwitched {
                merchant,
                on,
                fee_rate,
            } => stack.switches(merchant, on, Some(fee_rate)).await,
            Event::StaffRefund {
                payment,
                amount,
                copies,
                dies_at,
            } => self.staff_refund(payment, amount, copies, dies_at).await?,
            Event::LedgerRefunds(refunding) => {
                stack.world.with(|books| books.refunding = refunding);
            }
            Event::RefundsAreSwept { dies_at } => match dies_at {
                Some(at) => stack.a_refund_sweep_dies(at).await,
                None => stack.refunds_sweep().await?,
            },
        }
        Ok(())
    }

    async fn settles(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        stack.world.answers_again();
        let before = stack.before().await;
        for payment in 0..self.asked.len() {
            self.pays(payment, 1, None).await;
        }
        for _ in 0..TEST_SWEEP.attempts {
            stack.sweeps(1).await?;
        }
        stack.the_database_clock_passes_the_last_refund_try().await;
        stack.refunds_sweep().await?;
        for _ in 0..RUNS_TO_SETTLE {
            stack.settles(1).await?;
        }
        stack.sent_only_what_it_may(&before).await
    }

    async fn names_what_was_paid_twice(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let twice = stack.paid_twice().await;
        let stored = stack.stored().await;
        let attempts = stack.attempts().await;
        let reconciled = stack.payments.reconcile_merchants().await;
        let held = stack.held_merchants().await;
        for payment in &twice {
            let named = attempts.get(payment).is_some_and(|all| {
                all.iter()
                    .any(|attempt| attempt.status == "CLOSED_BUT_PAID")
            });
            let settled = stored
                .get(payment)
                .filter(|stored| stored.status == "SETTLED");
            holds(
                A_PAYOUT_PAID_TWICE_IS_NAMED,
                named && settled.is_none_or(|settled| held.contains(&settled.merchant)),
                || {
                    format!(
                        "payment {payment} landed twice, named: {named}, the merchants held by the reconciliation are {held:?} after it answered {reconciled:?}"
                    )
                },
            )?;
        }
        for payout in stack
            .payouts_in("CLOSED_BUT_PAID")
            .await
            .iter()
            .filter(|payout| payout["acknowledgedAt"].is_null())
        {
            let id = payout["payoutId"].as_i64().unwrap();
            let answer = stack
                .client
                .post(format!(
                    "{}/settlement/payouts/{id}/acknowledge-closed-but-paid",
                    stack.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "the merchant returned the second payout", "reference": "RETURNED-1"}))
                .send()
                .await
                .map(|answer| answer.status());
            holds(
                A_PAYOUT_PAID_TWICE_IS_NAMED,
                matches!(answer, Ok(StatusCode::OK)),
                || format!("the acknowledgement of the payout {id} was answered {answer:?}"),
            )?;
        }
        Ok(())
    }

    async fn operators_act(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        self.names_what_was_paid_twice().await?;
        if stack.stopped().await {
            let answer = stack.lifts_the_stop().await;
            holds(EVERY_PAYMENT_ENDS, answer == StatusCode::OK, || {
                format!("the lift of the payout stop in force was answered {answer}")
            })?;
        }
        for (merchant, (_, fee_rate)) in stack.merchants().await {
            stack.switches(merchant, true, Some(fee_rate)).await;
        }
        for merchant in 0..MERCHANTS {
            stack.world.a_merchant_changes_its_account(merchant);
        }
        for _ in 0..RUNS_TO_SETTLE {
            stack.settles(1).await?;
        }
        Ok(())
    }

    async fn holds_after_every_event(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        for step in stack.takes_flow_steps() {
            let (flow_id, outcome, step) = (
                text(&step["flowId"]),
                text(&step["outcome"]),
                text(&step["step"]),
            );
            if step == "MERCHANT_PAID_OUT" && outcome == "FAILED" {
                *self.refusals.entry(flow_id.clone()).or_default() += 1;
            }
            if is_published_once(&step, &outcome) {
                *self.published.entry((flow_id, step)).or_default() += 1;
            }
        }
        for ((flow_id, step), times) in &self.published {
            holds(A_STEP_IS_PUBLISHED_ONCE, *times == 1, || {
                format!("the flow {flow_id} holds {step} {times} times")
            })?;
        }
        let stored = stack.stored().await;
        let attempts = stack.attempts().await;
        let books = stack.world.with(|books| books.clone());
        for (flow_id, times) in &self.refusals {
            let refused = attempts
                .iter()
                .find(|(payment, _)| format!("settlement-{payment}") == *flow_id)
                .map_or(0, |(_, attempts)| {
                    attempts
                        .iter()
                        .filter(|attempt| attempt.status == "REFUSED")
                        .count()
                });
            holds(A_REFUSAL_IS_PUBLISHED_ONCE, *times <= refused, || {
                format!(
                    "the flow {flow_id} holds MERCHANT_PAID_OUT FAILED {times} times for {refused} refused attempts"
                )
            })?;
        }

        for payment in stored.values() {
            let asked = self
                .asked
                .iter()
                .find(|asked| asked.request_id == payment.request_id);
            holds(
                FEE_AND_PAYOUT_ADD_UP,
                asked.is_some_and(|asked| {
                    payment.payer == payer(asked.payer)
                        && payment.merchant == merchant(asked.merchant)
                        && payment.price == asked.price
                }) && payment.fee >= 0
                    && payment.payout >= 0
                    && payment.fee + payment.payout == payment.price,
                || format!("{payment:?}"),
            )?;
        }

        holds(
            DEBITED_AT_MOST_ONCE,
            books.wallet_complaints.is_empty(),
            || books.wallet_complaints.join("\n"),
        )?;
        for (id, debit) in &books.debits {
            let payment = payment_of_debit(id).and_then(|payment| stored.get(&payment));
            holds(
                DEBITED_AT_MOST_ONCE,
                payment.is_some_and(|payment| {
                    debit.amount == payment.price
                        && debit.fee == payment.fee
                        && debit.payer == payment.payer.to_string()
                        && debit.merchant == payment.merchant.to_string()
                }),
                || format!("money-service was asked for {id} as {debit:?}, for {payment:?}"),
            )?;
        }
        let debit_of = |payment: &Stored| {
            books
                .debits
                .get(&format!("payment-{}-decrease", payment.id))
        };
        let debited = |payment: &Stored| debit_of(payment).is_some_and(|debit| debit.applied);
        for (index, opening) in self.opening.iter().enumerate() {
            let member = payer(index);
            let holds_now = books.balances[&member.to_string()];
            let taken = opening + self.topped_up[index] - holds_now;
            let priced: i64 = stored
                .values()
                .filter(|payment| payment.payer == member && debited(payment))
                .map(|payment| payment.price)
                .sum();
            let refunded: i64 = books
                .refunds
                .values()
                .filter(|refund| refund.payer == member.to_string())
                .map(|refund| refund.amount)
                .sum();
            holds(DEBITED_AT_MOST_ONCE, taken == priced - refunded, || {
                format!(
                    "member {member} lost {taken}, the payments that debited it are priced {priced} and the ledger refunded it {refunded}"
                )
            })?;
        }

        holds(
            PAID_OUT_AT_MOST_ONCE,
            books.bank_complaints.is_empty(),
            || books.bank_complaints.join("\n"),
        )?;
        let mut landed: BTreeMap<i64, Vec<&Landing>> = BTreeMap::new();
        for landing in &books.landings {
            let stored_as = attempt_of(&landing.id).and_then(|(payment, attempt)| {
                let payout = stored.get(&payment)?.sent();
                let attempt = attempts
                    .get(&payment)?
                    .iter()
                    .find(|stored| stored.attempt == attempt)?;
                landed.entry(payment).or_default().push(landing);
                Some((payout, attempt))
            });
            holds(
                PAID_OUT_AT_MOST_ONCE,
                stored_as.is_some_and(|(payout, attempt)| {
                    landing.amount == payout
                        && attempt.request_id == landing.id
                        && attempt.account == landing.account
                        && attempt.amount == landing.amount
                }),
                || format!("{landing:?} landed at the bank, for the stored {stored_as:?}"),
            )?;
        }
        let twice = paid_twice_by_hand(&landed, &attempts, &books);
        for (payment, landings) in &landed {
            holds(PAID_OUT_AT_MOST_ONCE, landings.len() <= 1, || {
                format!(
                    "payment {payment} landed at the bank {} times: {landings:?}",
                    landings.len()
                )
            })?;
            holds(
                A_PAYOUT_PAID_TWICE_IS_NAMED,
                landings.len() == 1 || twice.contains(payment),
                || {
                    format!(
                        "payment {payment} landed at the bank {} times, and no attempt that landed was closed as not paid without the bank: {landings:?}",
                        landings.len()
                    )
                },
            )?;
        }

        for (payment, all) in &attempts {
            for (index, attempt) in all.iter().enumerate() {
                let number = i32::try_from(index).unwrap() + 1;
                let replaced = index + 1 < all.len();
                let at_the_bank = books
                    .transfers
                    .get(&attempt.request_id)
                    .map(Transfer::landed);
                let closed_by_hand = books.closed_by_hand(&attempt.request_id);
                holds(
                    NO_ATTEMPT_AFTER_AN_UNANSWERED_ONE,
                    attempt.attempt == number
                        && attempt.request_id == request_id_of(*payment, number)
                        && (!replaced
                            || matches!(
                                attempt.status.as_str(),
                                "REFUSED" | "NOT_SENT" | "CLOSED_AS_NOT_PAID"
                            ) && at_the_bank == Some(false)
                            || matches!(
                                attempt.status.as_str(),
                                "CLOSED_AS_NOT_PAID" | "CLOSED_BUT_PAID"
                            ) && closed_by_hand),
                    || {
                        format!(
                            "payment {payment} has {} attempts, and attempt {number} is {attempt:?} while the bank says it landed: {at_the_bank:?}",
                            all.len()
                        )
                    },
                )?;
                holds(
                    STATUS_AND_MONEY_AGREE,
                    stored
                        .get(payment)
                        .is_some_and(|stored| stored.sent() == attempt.amount)
                        && match attempt.status.as_str() {
                            "PAID" | "PAID_DESPITE_REFUSAL" => at_the_bank == Some(true),
                            "REFUSED" | "NOT_SENT" => at_the_bank == Some(false),
                            "UNCONFIRMED" | "PROCESSING" | "NEEDS_REVIEW" => true,
                            "CLOSED_AS_NOT_PAID" => at_the_bank == Some(false) || closed_by_hand,
                            "CLOSED_BUT_PAID" => at_the_bank == Some(true) && closed_by_hand,
                            _ => false,
                        },
                    || {
                        format!(
                            "attempt {number} of payment {payment} is {attempt:?} while the bank says it landed: {at_the_bank:?}"
                        )
                    },
                )?;
            }
        }

        holds(
            STATUS_AND_MONEY_AGREE,
            books.ledger_complaints.is_empty(),
            || books.ledger_complaints.join("\n"),
        )?;
        for id in books.recorded.keys().chain(&books.confirmed) {
            holds(
                STATUS_AND_MONEY_AGREE,
                id.parse().is_ok_and(|id: i64| stored.contains_key(&id)),
                || format!("the ledger holds the payout of {id}, which is no payment"),
            )?;
        }
        for payment in stored.values() {
            let id = payment.id.to_string();
            let landings = landed.get(&payment.id).map_or(0, Vec::len);
            let recorded = books.recorded.get(&id);
            let confirmed = books.confirmed.contains(&id);
            let all = attempts.get(&payment.id);
            let last_is_paid = all.and_then(|all| all.last()).is_some_and(|last| {
                matches!(
                    last.status.as_str(),
                    "PAID" | "PAID_DESPITE_REFUSAL" | "CLOSED_BUT_PAID"
                )
            }) || all.is_some_and(|all| {
                all.iter()
                    .any(|attempt| attempt.status == "CLOSED_BUT_PAID")
            });
            let paid_twice = twice.contains(&payment.id);
            let landed_once = landings == 1 || paid_twice;
            let agrees = match payment.status.as_str() {
                "SETTLED" => {
                    debited(payment)
                        && confirmed
                        && if payment.sent() == 0 {
                            landings == 0 && recorded.is_some()
                        } else {
                            landed_once && last_is_paid
                        }
                }
                "PAID" => debited(payment) && (landings <= 1 || paid_twice),
                "REQUESTED" => landings == 0 && recorded.is_none(),
                "FAILED" => !debited(payment) && landings == 0 && recorded.is_none(),
                _ => false,
            };
            holds(
                STATUS_AND_MONEY_AGREE,
                agrees
                    && (landings == 0 || recorded.is_some())
                    && (!confirmed || landed_once || payment.sent() == 0)
                    && recorded.is_none_or(|recorded| {
                        payment.owed == Some(recorded.amount)
                            && payment.kept == Some(recorded.offset)
                            && recorded.merchant == payment.merchant.to_string()
                            && recorded.debit == format!("payment-{id}-decrease")
                    }),
                || {
                    format!(
                        "{payment:?} has the debit {:?}, {landings} landed payouts, the ledger recorded {recorded:?} and confirmed it: {confirmed}",
                        debit_of(payment)
                    )
                },
            )?;
        }

        let taken: i64 = books
            .debits
            .values()
            .filter(|debit| debit.applied)
            .map(|debit| debit.amount)
            .sum();
        let paid_twice: i64 = twice
            .iter()
            .filter_map(|payment| stored.get(payment))
            .map(Stored::sent)
            .sum();
        let paid_out: i64 = books
            .landings
            .iter()
            .map(|landing| landing.amount)
            .sum::<i64>()
            - paid_twice;
        let refunded: i64 = books.refunds.values().map(|refund| refund.amount).sum();
        let (mut fees, mut owed, mut owing) = (0, 0, 0);
        for payment in stored.values().filter(|payment| debited(payment)) {
            let (back, fee_back) = books.refunded_to(payment.id);
            fees += payment.fee - fee_back;
            if landed.contains_key(&payment.id) {
                let after: i64 = books
                    .refunds
                    .values()
                    .filter(|refund| {
                        refund.after_payout && refund.payment == payment.id.to_string()
                    })
                    .map(|refund| refund.amount - refund.fee)
                    .sum();
                owing += after - payment.kept.unwrap_or(0);
            } else {
                owed += payment.payout - (back - fee_back);
            }
        }
        holds(
            MONEY_IS_CONSERVED,
            taken - refunded == paid_out + fees + owed - owing,
            || {
                format!(
                    "the payers were debited {taken} and refunded {refunded}, {paid_out} landed at the bank once per payment, {paid_twice} landed a second time, {fees} are fees, {owed} are still owed to the merchants and the merchants owe {owing}"
                )
            },
        )?;
        for merchant in 0..MERCHANTS {
            let merchant = self::merchant(merchant).to_string();
            let receivable = books.receivable_of(&merchant);
            holds(REFUNDED_WITHIN_THE_PAYMENT, receivable >= 0, || {
                format!("the ledger holds that merchant {merchant} owes {receivable}")
            })?;
        }

        holds(
            REFUNDED_WITHIN_THE_PAYMENT,
            books.refund_complaints.is_empty(),
            || books.refund_complaints.join("\n"),
        )?;
        let refunds = stack.refunds().await;
        for payment in stored.values() {
            let (amount, fee) = refunds
                .iter()
                .filter(|refund| refund.payment == payment.id && refund.status != "REFUSED")
                .fold((0, 0), |(amount, fee), refund| {
                    (amount + refund.amount, fee + refund.fee_back)
                });
            let (in_ledger, fee_in_ledger) = books.refunded_to(payment.id);
            holds(
                REFUNDED_WITHIN_THE_PAYMENT,
                payment.refunded == amount
                    && payment.refunded_fee == fee
                    && amount <= payment.price
                    && fee <= payment.fee
                    && in_ledger <= amount
                    && fee_in_ledger <= fee
                    && (amount == 0 || matches!(payment.status.as_str(), "PAID" | "SETTLED")),
                || {
                    format!(
                        "{payment:?} holds refunds of {amount} with a fee of {fee}, and the ledger refunded {in_ledger} with a fee of {fee_in_ledger}"
                    )
                },
            )?;
        }
        for refund in &refunds {
            let key = format!("refund:{}:{}", refund.payment, refund.id);
            let in_ledger = books.refunds.get(&key);
            let agrees = in_ledger.is_none_or(|recorded| {
                recorded.amount == refund.amount && recorded.fee == refund.fee_back
            }) && match refund.status.as_str() {
                "SUCCEEDED" => {
                    in_ledger.is_some() && refund.entry_key.as_deref() == Some(key.as_str())
                }
                "REQUESTED" => true,
                _ => in_ledger.is_none(),
            } && (!self.refunds_answered_succeeded.contains(&refund.id)
                || refund.status == "SUCCEEDED");
            holds(REFUNDED_WITHIN_THE_PAYMENT, agrees, || {
                format!("{refund:?} and the ledger holds {in_ledger:?}")
            })?;
        }
        for key in books.refunds.keys() {
            holds(
                REFUNDED_WITHIN_THE_PAYMENT,
                refunds
                    .iter()
                    .any(|refund| format!("refund:{}:{}", refund.payment, refund.id) == *key),
                || format!("the ledger holds the refund {key}, which is no refund"),
            )?;
        }

        for asked in &self.asked {
            let status = stored
                .values()
                .find(|payment| payment.request_id == asked.request_id)
                .map(|payment| payment.status.as_str());
            let true_now = asked.answers.iter().all(|answer| match answer {
                Answer::Paid => matches!(status, Some("PAID" | "SETTLED")),
                Answer::Failed => status == Some("FAILED"),
                Answer::NotConfirmed => status.is_some(),
                Answer::MerchantSuspended | Answer::Lost => true,
                Answer::Other(_) => false,
            });
            holds(ANSWERS_STAY_TRUE, true_now, || {
                format!(
                    "{} was answered {:?} and is {status:?}",
                    asked.request_id, asked.answers
                )
            })?;
        }
        Ok(())
    }

    async fn waits_where_a_person_finds_it(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let stored = stack.stored().await;
        let attempts = stack.attempts().await;
        let in_review: BTreeSet<i64> = stack.get("/payment/reviews").await["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|review| review["paymentId"].as_i64())
            .collect();
        let stop_shown = stack.get("/settlement/payout-stop").await["stopped"] == true;
        let merchants = stack.merchants().await;
        let twice = stack.paid_twice().await;
        let held = stack.held_merchants().await;
        let held_for_paying_twice: BTreeSet<i64> = stored
            .values()
            .filter(|payment| twice.contains(&payment.id) && held.contains(&payment.merchant))
            .map(|payment| payment.merchant)
            .collect();
        let unpaid: BTreeMap<i64, Value> =
            stack.get("/settlement/unpaid-payments").await["payments"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|waiting| Some((waiting["paymentId"].as_i64()?, waiting.clone())))
                .collect();
        let negative = stack.negative_merchants().await;
        let unconfirmed: BTreeSet<i64> = stack
            .payouts_in("UNCONFIRMED")
            .await
            .iter()
            .filter_map(|payout| payout["paymentId"].as_i64())
            .collect();
        for payment in stored.values() {
            let listed = unpaid.get(&payment.id);
            let reason = listed
                .and_then(|waiting| waiting["reason"].as_str())
                .unwrap_or_default();
            let last = attempts.get(&payment.id).and_then(|all| all.last());
            let found = match payment.status.as_str() {
                "FAILED" | "SETTLED" => listed.is_none(),
                "PAID" if payment.owes_no_payout() => listed.is_none(),
                "REQUESTED" => {
                    listed.is_none()
                        && payment.sweeps >= TEST_SWEEP.attempts
                        && in_review.contains(&payment.id)
                }
                "PAID" => {
                    let switched_off = merchants
                        .iter()
                        .any(|(index, (on, _))| merchant(*index) == payment.merchant && !on);
                    let refused_on_the_account_it_still_has = last.is_some_and(|last| {
                        last.status == "REFUSED"
                            && last.account
                                == stack
                                    .world
                                    .with(|books| books.account_of(&payment.merchant.to_string()))
                    });
                    let sent_without_a_transfer_at_the_bank = last
                        .filter(|last| {
                            stack
                                .world
                                .with(|books| !books.transfers.contains_key(&last.request_id))
                        })
                        .and_then(|last| match last.status.as_str() {
                            "UNCONFIRMED" => Some("PAYOUT_UNCONFIRMED"),
                            "NEEDS_REVIEW" => Some("PAYOUT_NEEDS_REVIEW"),
                            _ => None,
                        });
                    let says_its_last_payout = match last.map(|last| last.status.as_str()) {
                        Some("UNCONFIRMED") => {
                            listed.is_some_and(|waiting| waiting["payoutStatus"] == "UNCONFIRMED")
                                && unconfirmed.contains(&payment.id)
                        }
                        Some(status) => {
                            listed.is_some_and(|waiting| waiting["payoutStatus"] == status)
                        }
                        None => listed.is_some_and(|waiting| waiting["payoutId"].is_null()),
                    };
                    says_its_last_payout
                        && if reason == "MERCHANT_BALANCE_NEGATIVE" {
                            negative.contains(&payment.merchant)
                        } else if switched_off {
                            reason
                                == sent_without_a_transfer_at_the_bank
                                    .unwrap_or("MERCHANT_SWITCHED_OFF")
                        } else if held_for_paying_twice.contains(&payment.merchant) {
                            reason == "MERCHANT_NOT_RECONCILED"
                        } else if stop_shown {
                            !reason.is_empty() && reason != "MERCHANT_SWITCHED_OFF"
                        } else {
                            refused_on_the_account_it_still_has && reason == "PAYOUT_REFUSED"
                        }
                }
                _ => false,
            };
            holds(EVERY_PAYMENT_ENDS, found, || {
                format!(
                    "{payment:?} neither ended nor waits in the review list or in the list of unpaid payments with the reason it waits for, a switched-off merchant, a payout to it that the bank holds no transfer of, the payout stop that is shown or a payout the bank refused on the account the merchant still has, once every call answers again, every request was repeated and the sweep and the settlement ran. The list says {listed:?}"
                )
            })?;
        }
        Ok(())
    }

    async fn holds_once_everything_ended(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let stored = stack.stored().await;
        let negative = stack.negative_merchants().await;
        for payment in stored.values() {
            holds(
                EVERY_PAYMENT_ENDS,
                matches!(payment.status.as_str(), "FAILED" | "SETTLED")
                    || payment.status == "PAID"
                        && (payment.owes_no_payout() || negative.contains(&payment.merchant)),
                || {
                    format!(
                        "{payment:?} did not end after an admin lifted the payout stop, every merchant was switched on and registered another account and the settlement ran"
                    )
                },
            )?;
        }
        for refund in stack.refunds().await {
            holds(
                EVERY_PAYMENT_ENDS,
                matches!(refund.status.as_str(), "SUCCEEDED" | "REFUSED"),
                || format!("{refund:?} did not end once the ledger answered and the sweep ran"),
            )?;
        }
        let twice = stack.paid_twice().await;
        let settled: i64 = stored
            .values()
            .filter(|payment| payment.status == "SETTLED")
            .map(|payment| payment.sent() * if twice.contains(&payment.id) { 2 } else { 1 })
            .sum();
        let (paid_out, confirmed) = stack.world.with(|books| {
            (
                books
                    .landings
                    .iter()
                    .map(|landing| landing.amount)
                    .sum::<i64>(),
                books.confirmed.len(),
            )
        });
        let settled_payments = stored
            .values()
            .filter(|payment| payment.status == "SETTLED")
            .count();
        holds(
            MONEY_IS_CONSERVED,
            settled == paid_out && confirmed == settled_payments,
            || {
                format!(
                    "the settled payments have payouts of {settled} and {paid_out} landed at the bank, and the ledger confirmed {confirmed} payouts of {settled_payments} settled payments"
                )
            },
        )?;
        let reconciled = stack.payments.reconcile_merchants().await;
        holds(
            EVERY_MERCHANT_RECONCILES,
            matches!(&reconciled, Ok(Some(reconciliation)) if reconciliation.mismatches.is_empty()),
            || format!("the reconciliation of each merchant answered {reconciled:?}"),
        )
    }
}

fn config() -> Config {
    let mut config = Config {
        failure_persistence: None,
        ..Config::default()
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = CASES;
    }
    if std::env::var_os("PROPTEST_MAX_SHRINK_ITERS").is_none() {
        config.max_shrink_iters = SHRINKS;
    }
    if config.rng_seed == RngSeed::Random {
        config.rng_seed = RngSeed::Fixed(Uuid::new_v4().as_u64_pair().0);
    }
    config
}

#[test]
fn any_order_of_payments_repeats_crashes_sweeps_settlement_runs_and_lost_answers_debits_and_pays_out_at_most_once()
 {
    let config = config();
    let again = format!(
        "PROPTEST_RNG_SEED={} PROPTEST_CASES={} cargo test -p payment-service --test orders_of_events",
        config.rng_seed, config.cases
    );
    let runtime = Runtime::new().unwrap();
    let stack = runtime.block_on(Stack::start());
    let outcome = TestRunner::new(config).run(
        &Orders::sequential_strategy(1..=MOST_EVENTS),
        |(drawn, events, seen)| {
            runtime
                .block_on(stack.runs(&drawn, &events, seen.as_deref()))
                .map_err(|failure| TestCaseError::fail(failure.to_string()))
        },
    );
    runtime.block_on(async move { drop(stack) });
    match outcome {
        Ok(()) => {}
        Err(TestError::Fail(reason, (drawn, events, _))) => {
            let mut order = String::new();
            for (index, event) in events.iter().enumerate() {
                let _ = writeln!(order, "  {}. {event:?}", index + 1);
            }
            panic!(
                "An order of events broke an invariant: {reason}\n\
                 The shortest order that breaks it, with opening balances of {:?}:\n{order}\
                 Run it again with: {again}",
                drawn.opening
            );
        }
        Err(TestError::Abort(reason)) => panic!("{reason}\nRun it again with: {again}"),
    }
}

fn closed_without_the_bank_then(after_the_close: &[Event]) -> Vec<Event> {
    let mut events = vec![
        Event::Pay {
            payer: 0,
            merchant: 0,
            price: 500,
            copies: 1,
            dies_at: None,
        },
        Event::BankTransfers(Transferring::Processes),
        Event::Settles { runs: 1 },
        Event::BankAnswersInquiries(Inquiring::DoesNotAnswer),
        Event::Settles { runs: 1 },
        Event::UnansweredPayoutsWaitTooLong,
        Event::Settles { runs: 1 },
        Event::OperatorClosesAsNotPaid {
            payment: 0,
            dies_at: None,
        },
    ];
    events.extend_from_slice(after_the_close);
    events
}

fn runs_in_order(events: &[Event]) -> (Vec<String>, usize, Vec<String>) {
    let runtime = Runtime::new().unwrap();
    let stack = runtime.block_on(Stack::start());
    let drawn = Drawn {
        opening: vec![1000; PAYERS],
        payments: 1,
    };
    let outcome = runtime.block_on(stack.runs(&drawn, events, None));
    let seen = runtime.block_on(async {
        let attempts: Vec<String> = stack
            .attempts()
            .await
            .into_values()
            .flatten()
            .map(|attempt| format!("{} {}", attempt.attempt, attempt.status))
            .collect();
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action || ' ' || coalesce(outcome, '-') FROM review_action ORDER BY action_id",
        )
        .fetch_all(stack.pool())
        .await
        .unwrap();
        (
            attempts,
            stack.world.with(|books| books.landings.len()),
            actions,
        )
    });
    runtime.block_on(async move { drop(stack) });
    if let Err(failure) = outcome {
        panic!("{failure}");
    }
    seen
}

#[test]
fn a_payout_closed_without_the_bank_that_the_bank_pays_before_a_new_attempt_is_sent_lands_once_and_is_named()
 {
    let (attempts, landings, actions) = runs_in_order(&closed_without_the_bank_then(&[
        Event::BankFinishesProcessing,
        Event::BankAnswersInquiries(Inquiring::Answers),
        Event::Settles { runs: 1 },
    ]));

    assert_eq!(attempts, ["1 CLOSED_BUT_PAID"]);
    assert_eq!(landings, 1);
    assert_eq!(
        actions,
        [
            "CLOSE_AS_NOT_PAID CLOSED_WITHOUT_THE_BANK",
            "ACKNOWLEDGE_CLOSED_BUT_PAID -"
        ]
    );
}

#[test]
fn a_payout_closed_without_the_bank_gets_no_new_attempt_from_the_runs_before_the_bank_pays_it_and_lands_once()
 {
    let (attempts, landings, actions) = runs_in_order(&closed_without_the_bank_then(&[
        Event::BankTransfers(Transferring::Confirms),
        Event::BankAnswersInquiries(Inquiring::Answers),
        Event::Settles { runs: 1 },
        Event::BankFinishesProcessing,
        Event::Settles { runs: 1 },
    ]));

    assert_eq!(attempts, ["1 CLOSED_BUT_PAID"]);
    assert_eq!(landings, 1);
    assert_eq!(
        actions,
        [
            "CLOSE_AS_NOT_PAID CLOSED_WITHOUT_THE_BANK",
            "ACKNOWLEDGE_CLOSED_BUT_PAID -"
        ]
    );
}

#[test]
fn a_lost_refund_answer_cannot_leave_the_old_payout_quote_recorded() {
    let (attempts, landings, _) = runs_in_order(&[
        Event::Pay {
            payer: 0,
            merchant: 0,
            price: 1,
            copies: 1,
            dies_at: None,
        },
        Event::LedgerRecords(Answering::DoesNotAnswer),
        Event::Settles { runs: 1 },
        Event::LedgerRefunds(Answering::LosesTheAnswer),
        Event::StaffRefund {
            payment: 0,
            amount: None,
            copies: 1,
            dies_at: None,
        },
        Event::LedgerRecords(Answering::LosesTheAnswer),
        Event::Settles { runs: 1 },
    ]);
    assert!(attempts.is_empty());
    assert_eq!(landings, 0);
}
