mod support;

use std::{
    collections::BTreeMap,
    fmt::{self, Write as _},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use money_service::{
    DEADLINE_ATTEMPTS, Settings,
    adapter::recharge::{CHARGE, ROLL_BACK},
    failpoints::{FailPointRegistry, OF_A_RECHARGE_STEP, OF_A_REQUEST},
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
    Members, Money, Postgres, RECHARGE_TIMING, TEST_TIMEOUT, change_body, concurrently,
    payment_body, serve, url,
};
use tokio::{runtime::Runtime, sync::watch, task::JoinError, time::timeout};
use uuid::Uuid;

const CASES: u32 = 24;
const SHRINKS: u32 = 150;
const MOST_EVENTS: usize = 30;
const MEMBERS: usize = 2;
const FIRST_MEMBER: u64 = 100_000_000_001;
const MERCHANT: &str = "900000000001";
const ROUNDS_TO_SETTLE: usize = 40;
const STEPS_BEFORE_THE_BANK: usize = 8;
const A_CASE_ENDS_WITHIN: Duration = Duration::from_secs(120);

const EVERY_ENTRY_BALANCES: &str =
    "every ledger entry balances: its debit lines and its credit lines sum to the same amount";
const LEDGER_AND_WALLET_AGREE: &str = "the ledger and the wallet balance agree for every member";
const MONEY_IS_CONSERVED: &str = "money is conserved inside the system: what came in from the bank, minus what went out to the bank and to fees, equals the wallets and the accounts that hold money in transit";
const CHARGED_AT_MOST_ONCE: &str = "the bank is charged at most once for a request";
const REFUNDED_AT_MOST_ONCE: &str = "the refund happens at most once";
const EVERY_SAGA_ENDS: &str = "every saga ends or reaches review";
const CREDITED_WHEN_CHARGED: &str =
    "a top-up credits the wallet once when the bank kept the charge, and never otherwise";
const NEVER_DEBITS_TWICE: &str = "concurrent payments and repeats of one request never debit twice";
const NEVER_BELOW_ZERO: &str = "no wallet goes below zero";
const EVENTS_ADD_UP: &str = "the events of every wallet add up to its balance";
const NO_WORKER_PANICS: &str = "a worker without a fail point does not panic";
const A_CASE_ENDS: &str = "an order of events ends";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Charging {
    #[default]
    Confirms,
    Refuses,
    AnswersUnconfirmed,
    DoesNotAnswer,
    LosesTheAnswer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Refunding {
    #[default]
    Finishes,
    Refuses,
    AnswersUnconfirmed,
    DoesNotAnswer,
    LosesTheAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    BeforeTheBankActs,
    AfterTheBankActs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meanwhile {
    AnotherWorkerTakesOver,
    TheDeadlinePasses,
    TheDeadlinePassesAndAnotherWorkerTakesOver,
}

#[derive(Clone, Debug, Default)]
struct Transfer {
    amount: i64,
    charged: Option<bool>,
    refunded: Option<bool>,
}

#[derive(Default)]
struct Books {
    charging: Charging,
    refunding: Refunding,
    transfers: BTreeMap<String, Transfer>,
    charges: Vec<(String, i64)>,
    refunds: Vec<(String, i64)>,
    complaints: Vec<String>,
}

impl Books {
    fn charge(&mut self, id: &str, amount: i64) -> Option<bool> {
        let transfer = self.transfers.entry(id.to_owned()).or_default();
        if transfer.amount == 0 {
            transfer.amount = amount;
        }
        if transfer.amount != amount {
            self.complaints.push(format!(
                "{id} was charged {amount} after {}",
                transfer.amount
            ));
        }
        if transfer.charged.is_none() {
            transfer.charged = match self.charging {
                Charging::Confirms | Charging::LosesTheAnswer => Some(true),
                Charging::Refuses => Some(false),
                Charging::AnswersUnconfirmed | Charging::DoesNotAnswer => None,
            };
            if transfer.charged == Some(true) {
                self.charges.push((id.to_owned(), amount));
            }
        }
        transfer.charged
    }

    fn refund(&mut self, id: &str) -> Option<bool> {
        let transfer = self.transfers.entry(id.to_owned()).or_default();
        match transfer.charged {
            None => {
                transfer.charged = Some(false);
                Some(true)
            }
            Some(false) => Some(true),
            Some(true) => {
                if transfer.refunded.is_none() {
                    transfer.refunded = match self.refunding {
                        Refunding::Finishes | Refunding::LosesTheAnswer => Some(true),
                        Refunding::Refuses => Some(false),
                        Refunding::AnswersUnconfirmed | Refunding::DoesNotAnswer => None,
                    };
                    if transfer.refunded == Some(true) {
                        self.refunds.push((id.to_owned(), transfer.amount));
                    }
                }
                transfer.refunded
            }
        }
    }

    fn kept(&self, id: &str) -> i64 {
        let moved = |moves: &[(String, i64)]| -> i64 {
            moves
                .iter()
                .filter(|(moved, _)| moved == id)
                .map(|(_, amount)| amount)
                .sum()
        };
        moved(&self.charges) - moved(&self.refunds)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Gate {
    armed: Option<Held>,
    parked: bool,
}

#[derive(Clone)]
struct Bank {
    books: Arc<Mutex<Books>>,
    gate: watch::Sender<Gate>,
}

impl Default for Bank {
    fn default() -> Self {
        Self {
            books: Arc::default(),
            gate: watch::Sender::new(Gate::default()),
        }
    }
}

impl Bank {
    async fn start(&self) -> jaypay_common::http_client::Url {
        url(serve(
            Router::new()
                .route("/banking/account/{membershipId}", get(account))
                .route("/banking/info", post(info))
                .route("/banking/firmbanking/recharge", post(charge))
                .route("/banking/firmbanking/inquire", post(inquire))
                .route("/banking/firmbanking/recharge/rollback", post(roll_back))
                .with_state(self.clone()),
        )
        .await)
    }

    fn with<T>(&self, read: impl FnOnce(&mut Books) -> T) -> T {
        read(&mut self.books.lock().unwrap())
    }

    fn opens_again(&self) {
        self.with(|books| *books = Books::default());
        self.gate.send_replace(Gate::default());
    }

    fn answers_again(&self) {
        self.with(|books| {
            books.charging = Charging::Confirms;
            books.refunding = Refunding::Finishes;
        });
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

fn recharge_of(request: &Value) -> String {
    request["rechargeRequestId"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

async fn account(Path(member): Path<String>) -> Response {
    Json(json!({
        "registeredBankAccountId": "1",
        "membershipId": member,
        "bankName": "jay-bank",
        "bankAccountNumber": format!("1002-{member}"),
        "linkedStatusIsValid": true,
        "aggregateIdentifier": "account-aggregate",
    }))
    .into_response()
}

async fn info(Json(request): Json<Value>) -> Response {
    Json(json!({
        "bankName": request["bankName"],
        "bankAccountNumber": request["bankAccountNumber"],
        "valid": true,
    }))
    .into_response()
}

async fn charge(State(bank): State<Bank>, Json(request): Json<Value>) -> Response {
    let id = recharge_of(&request);
    let amount = request["moneyAmount"].as_i64().unwrap_or_default();
    bank.park(Held::BeforeTheBankActs).await;
    let charging = bank.with(|books| books.charging);
    if charging == Charging::DoesNotAnswer {
        return unavailable();
    }
    let charged = bank.with(|books| books.charge(&id, amount));
    bank.park(Held::AfterTheBankActs).await;
    if charging == Charging::LosesTheAnswer {
        return unavailable();
    }
    let status = match charged {
        Some(true) => 0,
        Some(false) => 1,
        None => 2,
    };
    Json(json!({
        "rechargeRequestId": id,
        "toBankName": "jaypay",
        "toBankAccountNumber": "0000",
        "moneyAmount": amount,
        "status": status,
    }))
    .into_response()
}

async fn inquire(State(bank): State<Bank>, Json(request): Json<Value>) -> Response {
    let asked = request["requestId"].as_str().unwrap_or_default().to_owned();
    let id = asked.trim_start_matches("recharge-").to_owned();
    let charged = bank.with(|books| {
        books
            .transfers
            .get(&id)
            .and_then(|transfer| transfer.charged)
    });
    let outcome = match charged {
        Some(true) => "APPLIED",
        Some(false) => "REFUSED",
        None => "STILL_PROCESSING",
    };
    Json(json!({ "requestId": asked, "outcome": outcome })).into_response()
}

async fn roll_back(State(bank): State<Bank>, Json(request): Json<Value>) -> Response {
    let id = recharge_of(&request);
    bank.park(Held::BeforeTheBankActs).await;
    let refunding = bank.with(|books| books.refunding);
    if refunding == Refunding::DoesNotAnswer {
        return unavailable();
    }
    let refunded = bank.with(|books| books.refund(&id));
    bank.park(Held::AfterTheBankActs).await;
    if refunding == Refunding::LosesTheAnswer {
        return unavailable();
    }
    let outcome = match refunded {
        Some(true) => "FINISHED",
        Some(false) => "REFUSED",
        None => "UNCONFIRMED",
    };
    Json(json!({ "rechargeRequestId": id, "outcome": outcome })).into_response()
}

#[derive(Clone, Debug)]
enum Event {
    TopUp {
        member: usize,
        amount: i64,
        dies_at: Option<&'static str>,
    },
    TopUpAgain {
        top_up: usize,
    },
    Pay {
        member: usize,
        amount: i64,
        fee: i64,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    PayAgain {
        payment: usize,
    },
    PayTwiceAtOnce {
        member: usize,
        amounts: [i64; 2],
    },
    BankCharges(Charging),
    BankRefunds(Refunding),
    WorkerSends {
        steps: usize,
    },
    WorkerDies {
        at: &'static str,
    },
    WorkerStalls {
        held: Held,
        meanwhile: Meanwhile,
    },
    LeasesExpire,
    RetriesAreDue,
    DeadlinesPass,
    DeadlineWorkerDies {
        at: &'static str,
    },
}

#[derive(Clone, Debug)]
struct Drawn {
    opening: Vec<i64>,
    top_ups: usize,
    payments: usize,
}

struct Orders;

fn points_of_a_step() -> Vec<&'static str> {
    outlast::outbox::failpoints::ALL
        .iter()
        .chain(outlast::saga::failpoints::ALL)
        .chain(OF_A_RECHARGE_STEP)
        .copied()
        .collect()
}

fn death_of_a_request() -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        5 => Just(None),
        1 => select(OF_A_REQUEST).prop_map(Some),
    ]
}

fn payment() -> impl Strategy<Value = (i64, i64)> {
    (1..=600_i64, 0..=20_i64).prop_map(|(amount, percent)| (amount, amount * percent / 100))
}

impl ReferenceStateMachine for Orders {
    type State = Drawn;
    type Transition = Event;

    fn init_state() -> BoxedStrategy<Drawn> {
        proptest::collection::vec(0..=1000_i64, MEMBERS)
            .prop_map(|opening| Drawn {
                opening,
                top_ups: 0,
                payments: 0,
            })
            .boxed()
    }

    fn transitions(drawn: &Drawn) -> BoxedStrategy<Event> {
        let members = 0..drawn.opening.len();
        let mut events = vec![
            (
                5,
                (members.clone(), 1..=600_i64, death_of_a_request())
                    .prop_map(|(member, amount, dies_at)| Event::TopUp {
                        member,
                        amount,
                        dies_at,
                    })
                    .boxed(),
            ),
            (
                3,
                (
                    members.clone(),
                    payment(),
                    1..=3_usize,
                    death_of_a_request(),
                )
                    .prop_map(|(member, (amount, fee), copies, dies_at)| Event::Pay {
                        member,
                        amount,
                        fee,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ),
            (
                1,
                (members, [1..=600_i64, 1..=600_i64])
                    .prop_map(|(member, amounts)| Event::PayTwiceAtOnce { member, amounts })
                    .boxed(),
            ),
            (
                3,
                select(vec![
                    Charging::Confirms,
                    Charging::Refuses,
                    Charging::AnswersUnconfirmed,
                    Charging::DoesNotAnswer,
                    Charging::LosesTheAnswer,
                ])
                .prop_map(Event::BankCharges)
                .boxed(),
            ),
            (
                3,
                select(vec![
                    Refunding::Finishes,
                    Refunding::Refuses,
                    Refunding::AnswersUnconfirmed,
                    Refunding::DoesNotAnswer,
                    Refunding::LosesTheAnswer,
                ])
                .prop_map(Event::BankRefunds)
                .boxed(),
            ),
            (
                10,
                (1..=4_usize)
                    .prop_map(|steps| Event::WorkerSends { steps })
                    .boxed(),
            ),
            (
                5,
                select(points_of_a_step())
                    .prop_map(|at| Event::WorkerDies { at })
                    .boxed(),
            ),
            (
                5,
                (
                    select(vec![Held::BeforeTheBankActs, Held::AfterTheBankActs]),
                    select(vec![
                        Meanwhile::AnotherWorkerTakesOver,
                        Meanwhile::TheDeadlinePasses,
                        Meanwhile::TheDeadlinePassesAndAnotherWorkerTakesOver,
                    ]),
                )
                    .prop_map(|(held, meanwhile)| Event::WorkerStalls { held, meanwhile })
                    .boxed(),
            ),
            (2, Just(Event::LeasesExpire).boxed()),
            (3, Just(Event::RetriesAreDue).boxed()),
            (4, Just(Event::DeadlinesPass).boxed()),
            (
                2,
                select(outlast::saga::failpoints::ALL)
                    .prop_map(|at| Event::DeadlineWorkerDies { at })
                    .boxed(),
            ),
        ];
        if drawn.top_ups > 0 {
            events.push((
                2,
                (0..drawn.top_ups)
                    .prop_map(|top_up| Event::TopUpAgain { top_up })
                    .boxed(),
            ));
        }
        if drawn.payments > 0 {
            events.push((
                2,
                (0..drawn.payments)
                    .prop_map(|payment| Event::PayAgain { payment })
                    .boxed(),
            ));
        }
        Union::new_weighted(events).boxed()
    }

    fn apply(mut drawn: Drawn, event: &Event) -> Drawn {
        match event {
            Event::TopUp { .. } => drawn.top_ups += 1,
            Event::Pay { .. } => drawn.payments += 1,
            Event::PayTwiceAtOnce { .. } => drawn.payments += 2,
            _ => {}
        }
        drawn
    }

    fn preconditions(drawn: &Drawn, event: &Event) -> bool {
        match event {
            Event::TopUpAgain { top_up } => *top_up < drawn.top_ups,
            Event::PayAgain { payment } => *payment < drawn.payments,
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

struct TopUp {
    id: String,
    member: usize,
    amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Debited,
    Refused,
    Lost,
    Other(String),
}

struct Payment {
    id: String,
    member: usize,
    amount: i64,
    fee: i64,
    answers: Vec<Answer>,
}

fn member(index: usize) -> String {
    (FIRST_MEMBER + u64::try_from(index).unwrap()).to_string()
}

struct Stack {
    money: Money,
    bank: Bank,
    failpoints: Arc<FailPointRegistry>,
}

struct Run<'a> {
    stack: &'a Stack,
    opening: Vec<i64>,
    top_ups: Vec<TopUp>,
    payments: Vec<Payment>,
}

impl Stack {
    async fn start() -> Self {
        let bank = Bank::default();
        let members = Members::default();
        let settings = Settings {
            membership: members.start().await,
            banking: bank.start().await,
            request_timeout: TEST_TIMEOUT,
            recharge: RECHARGE_TIMING,
            deadline_attempts: DEADLINE_ATTEMPTS,
            tiers: support::owner_tiers(),
            approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            top_ups_open: true,
            starts_top_ups: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let failpoints = settings.failpoints.clone();
        let money = Money::start_wired(Postgres::start().await, members, settings).await;
        Self {
            money,
            bank,
            failpoints,
        }
    }

    fn pool(&self) -> &PgPool {
        self.money.database.pool()
    }

    async fn starts_empty(&self, opening: &[i64]) {
        self.money
            .execute(
                "DELETE FROM review_action; DELETE FROM ledger_command; DELETE FROM account_balance; DELETE FROM account_balance_recount; DELETE FROM ledger_line; \
                 DELETE FROM ledger_fact; DELETE FROM ledger_entry; \
                 DELETE FROM outlast_outbox; DELETE FROM outlast_inbox; \
                 DELETE FROM outlast_deadline; DELETE FROM outlast_saga; \
                 DELETE FROM outlast_event; DELETE FROM wallet_change; DELETE FROM wallet",
            )
            .await;
        self.bank.opens_again();
        for (index, balance) in opening.iter().enumerate() {
            let member = member(index);
            let (status, _) = self
                .money
                .post_json(
                    "/money/create-member-money",
                    &json!({ "membershipId": member }).to_string(),
                )
                .await;
            assert_eq!(status, StatusCode::OK);
            if *balance > 0 {
                self.money
                    .applied(
                        "/money/increase",
                        &format!("opening-{index}"),
                        &member,
                        *balance,
                    )
                    .await;
            }
        }
    }

    async fn dying_at<T>(&self, point: Option<&'static str>, work: impl Future<Output = T>) -> T {
        if let Some(point) = point {
            fail_parallel::cfg(self.failpoints.clone(), point, "panic").unwrap();
        }
        let done = work.await;
        if let Some(point) = point {
            fail_parallel::remove(self.failpoints.clone(), point);
        }
        done
    }

    async fn leases_expire(&self) {
        self.money
            .execute(
                "UPDATE outlast_outbox SET lease_until = now() - interval '1 minute'; \
                 UPDATE outlast_deadline SET lease_until = now() - interval '1 minute'",
            )
            .await;
    }

    async fn retries_are_due(&self) {
        self.money
            .execute("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
            .await;
    }

    async fn deadlines_are_due(&self) {
        self.money
            .execute(
                "UPDATE outlast_deadline SET due_at = now() - interval '1 minute' \
                 WHERE failed_at IS NULL",
            )
            .await;
    }

    async fn a_worker_sends(&self, steps: usize) {
        let worker = self.money.process().await;
        for _ in 0..steps {
            self.money.new_steps_are_due().await;
            if worker.steps.run_once().await.unwrap().is_none() {
                return;
            }
        }
    }

    async fn deadlines_pass(&self) {
        self.deadlines_are_due().await;
        let worker = self.money.process().await;
        while worker.deadlines.run_once().await.unwrap().is_some() {}
    }

    async fn a_worker_dies(&self, at: &'static str) {
        let worker = self.money.process().await;
        self.money.new_steps_are_due().await;
        let _ = self
            .dying_at(
                Some(at),
                tokio::spawn(async move { worker.steps.run_once().await.map(|_| ()) }),
            )
            .await;
    }

    async fn a_deadline_worker_dies(&self, at: &'static str) {
        self.deadlines_are_due().await;
        let worker = self.money.process().await;
        let _ = self
            .dying_at(
                Some(at),
                tokio::spawn(async move { worker.deadlines.run_once().await.map(|_| ()) }),
            )
            .await;
    }

    async fn a_worker_sends_until_the_bank_is_next(&self) {
        let worker = self.money.process().await;
        for _ in 0..STEPS_BEFORE_THE_BANK {
            self.money.new_steps_are_due().await;
            let next: Option<String> = sqlx::query_scalar(
                "SELECT h.kind FROM outlast_outbox h \
                 WHERE h.kind NOT IN ('wallet-recharged', 'ledger-entry-posted') AND h.available_at <= now() \
                   AND (h.lease_until IS NULL OR h.lease_until <= now()) \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM outlast_outbox e WHERE e.key = h.key AND e.id < h.id) \
                 ORDER BY h.id LIMIT 1",
            )
            .fetch_optional(self.pool())
            .await
            .unwrap();
            if next.is_none_or(|kind| kind == CHARGE || kind == ROLL_BACK) {
                return;
            }
            let _ = worker.steps.run_once().await.unwrap();
        }
    }

    async fn a_worker_stalls(&self, held: Held, meanwhile: Meanwhile) -> Result<(), Broken> {
        self.a_worker_sends_until_the_bank_is_next().await;
        let stalled = self.money.process().await;
        self.bank.holds_the_next_call(held);
        let mut sending = tokio::spawn(async move { stalled.steps.run_once().await.map(|_| ()) });
        let sent = tokio::select! {
            sent = &mut sending => Some(sent),
            () = self.bank.holds_a_call() => None,
        };
        self.bank.holds_no_call();
        let sent = match sent {
            Some(sent) => sent,
            None => {
                match meanwhile {
                    Meanwhile::AnotherWorkerTakesOver => {
                        self.leases_expire().await;
                        self.a_worker_sends(usize::MAX).await;
                    }
                    Meanwhile::TheDeadlinePasses => self.deadlines_pass().await,
                    Meanwhile::TheDeadlinePassesAndAnotherWorkerTakesOver => {
                        self.leases_expire().await;
                        self.deadlines_pass().await;
                        self.a_worker_sends(usize::MAX).await;
                    }
                }
                self.bank.lets_go();
                sending.await
            }
        };
        self.bank.lets_go();
        no_panic(sent)
    }

    async fn asks_a_top_up(&self, top_up: &TopUp, dies_at: Option<&'static str>) {
        let request = self
            .money
            .client()
            .post(format!("{}/money/increase-eda", self.money.service))
            .header("content-type", "application/json")
            .body(change_body(
                &top_up.id,
                &member(top_up.member),
                &top_up.amount.to_string(),
            ))
            .send();
        let _ = self.dying_at(dies_at, request).await;
    }

    fn payment_request(&self, payment: &Payment) -> reqwest::RequestBuilder {
        self.money
            .client()
            .post(format!("{}/money/decrease", self.money.service))
            .header("content-type", "application/json")
            .body(payment_body(
                &payment.id,
                &member(payment.member),
                MERCHANT,
                payment.amount,
                &payment.fee.to_string(),
            ))
    }

    async fn sagas_wait(&self) -> bool {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM outlast_saga WHERE ended_at IS NULL) \
             OR EXISTS (SELECT 1 FROM outlast_outbox WHERE kind NOT IN ('wallet-recharged', 'ledger-entry-posted'))",
        )
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    async fn sums(&self, sql: &'static str) -> Vec<(String, i64)> {
        sqlx::query_as(sql).fetch_all(self.pool()).await.unwrap()
    }

    async fn lines(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar(sql)
            .fetch_all(self.pool())
            .await
            .unwrap()
    }

    async fn conditions(&self) -> String {
        let mut text = String::new();
        for (title, sql) in [
            (
                "wallets",
                "SELECT format('member %s holds %s', membership_id, balance) FROM wallet \
                 ORDER BY membership_id",
            ),
            (
                "wallet changes",
                "SELECT format('%s %s %s of member %s is %s%s', request_id, change_type, amount, \
                 membership_id, status, CASE WHEN review_needed_at IS NULL THEN '' \
                 ELSE ' and needs review' END) FROM wallet_change ORDER BY requested_at, request_id",
            ),
            (
                "ledger lines",
                "SELECT format('%s: %s %s %s', entry_key, account_type, account_owner, amount) \
                 FROM ledger_line ORDER BY line_id",
            ),
            (
                "sagas",
                "SELECT format('%s is %s%s', id, COALESCE(state #>> '{}', \
                 (SELECT min(name) FROM jsonb_object_keys(state) AS name)), \
                 CASE WHEN ended_at IS NULL THEN '' ELSE ' and ended' END) \
                 FROM outlast_saga ORDER BY started_at, id",
            ),
            (
                "steps that wait",
                "SELECT format('%s %s after %s attempts: %s', key, kind, attempts, last_error) \
                 FROM outlast_outbox ORDER BY id",
            ),
        ] {
            let _ = writeln!(text, "{title}:");
            for line in self.lines(sql).await {
                let _ = writeln!(text, "  {line}");
            }
        }
        self.bank.with(|books| {
            let _ = writeln!(text, "the bank:");
            for (id, transfer) in &books.transfers {
                let _ = writeln!(text, "  {id}: {transfer:?}");
            }
            let _ = writeln!(text, "  charges {:?}", books.charges);
            let _ = writeln!(text, "  refunds {:?}", books.refunds);
            let _ = writeln!(text, "  complaints {:?}", books.complaints);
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
            top_ups: Vec::new(),
            payments: Vec::new(),
        };
        let checked = async {
            run.holds_after_every_event().await?;
            for event in events {
                if let Some(seen) = seen {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
                run.applies(event).await?;
                run.holds_after_every_event().await?;
            }
            run.settles().await;
            run.holds_after_every_event().await?;
            run.holds_once_settled().await
        };
        let outcome = timeout(A_CASE_ENDS_WITHIN, checked)
            .await
            .unwrap_or_else(|_| broken(A_CASE_ENDS, format!("not within {A_CASE_ENDS_WITHIN:?}")));
        for point in points_of_a_step()
            .into_iter()
            .chain(OF_A_REQUEST.iter().copied())
        {
            fail_parallel::remove(self.failpoints.clone(), point);
        }
        self.bank.lets_go();
        match outcome {
            Ok(()) => Ok(()),
            Err(mut failure) => {
                let _ = write!(failure.detail, "\n{}", self.conditions().await);
                Err(failure)
            }
        }
    }
}

fn no_panic<T>(joined: Result<T, JoinError>) -> Result<(), Broken> {
    match joined {
        Err(death) if death.is_panic() => broken(NO_WORKER_PANICS, death.to_string()),
        _ => Ok(()),
    }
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
    match (status, body["moneyChangingResultStatus"].as_i64()) {
        (StatusCode::OK, Some(1)) => Answer::Debited,
        (StatusCode::OK, Some(2)) => Answer::Refused,
        _ => Answer::Other(format!("{status} {text}")),
    }
}

impl Run<'_> {
    fn new_payment(&mut self, member: usize, amount: i64, fee: i64) -> usize {
        self.payments.push(Payment {
            id: format!("payment-{}", self.payments.len()),
            member,
            amount,
            fee,
            answers: Vec::new(),
        });
        self.payments.len() - 1
    }

    async fn pays(&mut self, payment: usize, copies: usize, dies_at: Option<&'static str>) {
        let stack = self.stack;
        let asked = &self.payments[payment];
        let answers = stack
            .dying_at(
                dies_at,
                concurrently(copies, || answer_of(stack.payment_request(asked))),
            )
            .await;
        self.payments[payment].answers.extend(answers);
    }

    async fn applies(&mut self, event: &Event) -> Result<(), Broken> {
        let stack = self.stack;
        match *event {
            Event::TopUp {
                member,
                amount,
                dies_at,
            } => {
                let top_up = TopUp {
                    id: format!("top-up-{}", self.top_ups.len()),
                    member,
                    amount,
                };
                stack.asks_a_top_up(&top_up, dies_at).await;
                self.top_ups.push(top_up);
            }
            Event::TopUpAgain { top_up } => stack.asks_a_top_up(&self.top_ups[top_up], None).await,
            Event::Pay {
                member,
                amount,
                fee,
                copies,
                dies_at,
            } => {
                let payment = self.new_payment(member, amount, fee);
                let copies = if dies_at.is_some() { 1 } else { copies };
                self.pays(payment, copies, dies_at).await;
            }
            Event::PayAgain { payment } => self.pays(payment, 1, None).await,
            Event::PayTwiceAtOnce { member, amounts } => {
                let first = self.new_payment(member, amounts[0], 0);
                let second = self.new_payment(member, amounts[1], 0);
                let (one, other) = tokio::join!(
                    answer_of(stack.payment_request(&self.payments[first])),
                    answer_of(stack.payment_request(&self.payments[second])),
                );
                self.payments[first].answers.push(one);
                self.payments[second].answers.push(other);
            }
            Event::BankCharges(charging) => stack.bank.with(|books| books.charging = charging),
            Event::BankRefunds(refunding) => stack.bank.with(|books| books.refunding = refunding),
            Event::WorkerSends { steps } => stack.a_worker_sends(steps).await,
            Event::WorkerDies { at } => stack.a_worker_dies(at).await,
            Event::WorkerStalls { held, meanwhile } => {
                stack.a_worker_stalls(held, meanwhile).await?;
            }
            Event::LeasesExpire => stack.leases_expire().await,
            Event::RetriesAreDue => stack.retries_are_due().await,
            Event::DeadlinesPass => stack.deadlines_pass().await,
            Event::DeadlineWorkerDies { at } => stack.a_deadline_worker_dies(at).await,
        }
        Ok(())
    }

    async fn settles(&mut self) {
        let stack = self.stack;
        stack.bank.answers_again();
        for top_up in &self.top_ups {
            stack.asks_a_top_up(top_up, None).await;
        }
        for payment in 0..self.payments.len() {
            self.pays(payment, 1, None).await;
        }
        for _ in 0..ROUNDS_TO_SETTLE {
            stack.leases_expire().await;
            stack.retries_are_due().await;
            stack.a_worker_sends(usize::MAX).await;
            if !stack.sagas_wait().await {
                return;
            }
            stack.deadlines_pass().await;
        }
    }

    async fn holds_after_every_event(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let unbalanced = stack
            .lines(
                "SELECT format('%s has debits of %s and credits of %s', entry_key, \
                 COALESCE(sum(amount) FILTER (WHERE amount > 0), 0), \
                 COALESCE(-sum(amount) FILTER (WHERE amount < 0), 0)) \
                 FROM ledger_line GROUP BY entry_key HAVING sum(amount) <> 0 ORDER BY entry_key",
            )
            .await;
        holds(EVERY_ENTRY_BALANCES, unbalanced.is_empty(), || {
            unbalanced.join("\n")
        })?;

        let apart = stack
            .lines(
                "SELECT format('member %s holds %s and the ledger says %s', w.membership_id, \
                 w.balance, l.balance) FROM wallet w CROSS JOIN LATERAL ( \
                 SELECT COALESCE(-sum(amount), 0) AS balance FROM ledger_line \
                 WHERE account_type = 'WALLET' AND account_owner = w.membership_id::text) l \
                 WHERE w.balance <> l.balance ORDER BY w.membership_id",
            )
            .await;
        holds(LEDGER_AND_WALLET_AGREE, apart.is_empty(), || {
            apart.join("\n")
        })?;

        let below = stack
            .lines(
                "SELECT format('member %s holds %s', membership_id, balance) FROM wallet \
                 WHERE balance < 0",
            )
            .await;
        holds(NEVER_BELOW_ZERO, below.is_empty(), || below.join("\n"))?;

        let accounts: BTreeMap<String, i64> = stack
            .sums("SELECT account_type, sum(amount)::bigint FROM ledger_line GROUP BY account_type")
            .await
            .into_iter()
            .collect();
        let debit = |account: &str| accounts.get(account).copied().unwrap_or_default();
        let wallets: i64 =
            sqlx::query_scalar("SELECT COALESCE(sum(balance), 0)::bigint FROM wallet")
                .fetch_one(stack.pool())
                .await
                .unwrap();
        let came_in = debit("BANK") + debit("DIRECT_TOP_UP_CLEARING");
        let fees = -debit("FEE_REVENUE");
        let in_transit = -debit("MERCHANT_PAYABLES")
            - debit("RECHARGE_SUSPENSE")
            - debit("BANK_TRANSFER_CLEARING");
        holds(
            MONEY_IS_CONSERVED,
            came_in - fees == wallets + in_transit,
            || {
                format!(
                    "in the ledger {came_in} came in net of what went out and {fees} went to \
                     fees, the wallets hold {wallets} and {in_transit} is in transit"
                )
            },
        )?;

        let debited = stack
            .sums(
                "SELECT entry_key, sum(amount)::bigint FROM ledger_line \
                 WHERE account_type = 'WALLET' AND amount > 0 GROUP BY entry_key",
            )
            .await;
        for (entry, amount) in debited {
            let asked = self.payments.iter().find(|payment| payment.id == entry);
            holds(
                NEVER_DEBITS_TWICE,
                asked.is_some_and(|payment| payment.amount == amount),
                || format!("the entry {entry} debits wallets by {amount}"),
            )?;
        }

        let (charges, refunds, complaints) = stack.bank.with(|books| {
            (
                books.charges.clone(),
                books.refunds.clone(),
                books.complaints.clone(),
            )
        });
        self.moved_once(CHARGED_AT_MOST_ONCE, "charged", &charges)?;
        self.moved_once(REFUNDED_AT_MOST_ONCE, "refunded", &refunds)?;
        holds(CHARGED_AT_MOST_ONCE, complaints.is_empty(), || {
            complaints.join("\n")
        })?;
        for (id, _) in &refunds {
            holds(
                REFUNDED_AT_MOST_ONCE,
                charges.iter().any(|(charged, _)| charged == id),
                || format!("the bank refunded {id}, which it never charged"),
            )?;
        }
        Ok(())
    }

    fn moved_once(
        &self,
        invariant: &'static str,
        moved: &str,
        moves: &[(String, i64)],
    ) -> Result<(), Broken> {
        let mut times: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
        for (id, amount) in moves {
            times.entry(id).or_default().push(*amount);
        }
        for (id, amounts) in times {
            let asked = self.top_ups.iter().find(|top_up| top_up.id == id);
            holds(
                invariant,
                asked.is_some_and(|top_up| amounts == [top_up.amount]),
                || {
                    format!(
                        "the bank {moved} {id} {} times, by {amounts:?}, and the request asked \
                         for {:?}",
                        amounts.len(),
                        asked.map(|top_up| top_up.amount)
                    )
                },
            )?;
        }
        Ok(())
    }

    async fn holds_once_settled(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let waiting = stack
            .lines(
                "SELECT format('the saga %s has not ended', id) FROM outlast_saga \
                 WHERE ended_at IS NULL \
                 UNION ALL \
                 SELECT format('the step %s of %s was never sent: %s', kind, key, last_error) \
                 FROM outlast_outbox WHERE kind NOT IN ('wallet-recharged', 'ledger-entry-posted')",
            )
            .await;
        holds(EVERY_SAGA_ENDS, waiting.is_empty(), || waiting.join("\n"))?;

        let mut expected = self.opening.clone();
        let mut in_review_at_the_bank = 0;
        for top_up in &self.top_ups {
            let stored: Option<(String, bool, bool, i64, i64, i64)> = sqlx::query_as(
                "SELECT c.status, c.review_needed_at IS NOT NULL, \
                 EXISTS (SELECT 1 FROM outlast_saga s \
                         WHERE s.kind = 'recharge' AND s.id = c.request_id \
                           AND s.ended_at IS NOT NULL), \
                 (SELECT COALESCE(-sum(amount), 0)::bigint FROM ledger_line \
                  WHERE entry_key = c.request_id AND account_type = 'WALLET'), \
                 (SELECT COALESCE(-sum(amount), 0)::bigint FROM ledger_line \
                  WHERE account_type = 'RECHARGE_SUSPENSE' AND account_owner = c.request_id), \
                 (SELECT count(*) FROM outlast_event WHERE event_type = 'wallet-charged-from-bank' \
                  AND metadata ->> 'toldFrom' = 'events' AND payload ->> 'requestId' = c.request_id) \
                 FROM wallet_change c WHERE c.request_id = $1",
            )
            .bind(&top_up.id)
            .fetch_optional(stack.pool())
            .await
            .unwrap();
            let Some((status, review, ended, credited, held, told)) = stored else {
                return broken(
                    EVERY_SAGA_ENDS,
                    format!("{} was asked for and is not stored", top_up.id),
                );
            };
            let kept = stack.bank.with(|books| books.kept(&top_up.id));
            let said = || {
                format!(
                    "{} of {} is {status}, review {review}, the saga ended {ended}, the ledger \
                     credited {credited} and holds {held} in suspense, {told} messages tell it, \
                     and the bank kept {kept}",
                    top_up.id, top_up.amount
                )
            };
            holds(EVERY_SAGA_ENDS, ended, said)?;
            match (status.as_str(), review) {
                ("SUCCEEDED", false) => {
                    holds(
                        CREDITED_WHEN_CHARGED,
                        kept == top_up.amount
                            && credited == top_up.amount
                            && held == 0
                            && told == 1,
                        said,
                    )?;
                    expected[top_up.member] += top_up.amount;
                }
                ("FAILED", false) => holds(
                    CREDITED_WHEN_CHARGED,
                    kept == 0 && credited == 0 && held == 0 && told == 0,
                    said,
                )?,
                ("ROLLBACK_UNCONFIRMED", true) => {
                    holds(
                        CREDITED_WHEN_CHARGED,
                        credited == 0 && held == top_up.amount && told == 0,
                        said,
                    )?;
                    in_review_at_the_bank += kept;
                }
                _ => return broken(EVERY_SAGA_ENDS, said()),
            }
        }

        let mut payables = 0;
        let mut fees = 0;
        for payment in &self.payments {
            let outcomes: Vec<&Answer> = payment
                .answers
                .iter()
                .filter(|answer| **answer != Answer::Lost)
                .collect();
            let debited = outcomes.first() == Some(&&Answer::Debited);
            holds(
                NEVER_DEBITS_TWICE,
                !outcomes.is_empty()
                    && outcomes.iter().all(|answer| answer == &outcomes[0])
                    && !matches!(outcomes[0], Answer::Other(_)),
                || format!("{} was answered {:?}", payment.id, payment.answers),
            )?;
            if debited {
                expected[payment.member] -= payment.amount;
                payables += payment.amount - payment.fee;
                fees += payment.fee;
            }
        }
        let mut wallets = 0;
        for (index, expected) in expected.iter().enumerate() {
            let balance = stack.money.balance_of(&member(index)).await;
            wallets += balance;
            holds(NEVER_DEBITS_TWICE, balance == *expected, || {
                format!(
                    "member {} holds {balance}, and {expected} is the opening balance plus the \
                     top-ups that succeeded minus the payments that were answered as debited",
                    member(index)
                )
            })?;
        }

        let (charged, refunded) = stack.bank.with(|books| {
            let total = |moves: &[(String, i64)]| moves.iter().map(|(_, amount)| amount).sum();
            let (charged, refunded): (i64, i64) = (total(&books.charges), total(&books.refunds));
            (charged, refunded)
        });
        let opened: i64 = self.opening.iter().sum();
        holds(
            MONEY_IS_CONSERVED,
            charged + opened - refunded - fees == wallets + payables + in_review_at_the_bank,
            || {
                format!(
                    "the bank charged {charged} and refunded {refunded}, {opened} was topped up \
                     directly and {fees} went to fees, while the wallets hold {wallets}, the \
                     merchants are owed {payables} and the bank keeps {in_review_at_the_bank} of \
                     the top-ups in review"
                )
            },
        )?;

        let (status, mismatches) = stack.money.get("/ledger/wallet-events/mismatches").await;
        holds(
            EVENTS_ADD_UP,
            status == StatusCode::OK && mismatches["mismatchedWalletCount"] == 0,
            || format!("{status} {mismatches}"),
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
fn any_order_of_requests_repeats_crashes_takeovers_and_late_answers_keeps_the_money_right() {
    let config = config();
    let again = format!(
        "PROPTEST_RNG_SEED={} PROPTEST_CASES={} cargo test -p money-service --test orders_of_events",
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
