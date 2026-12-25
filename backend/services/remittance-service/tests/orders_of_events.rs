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
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use proptest::{
    prelude::*,
    sample::select,
    strategy::Union,
    test_runner::{Config, RngSeed, TestCaseError, TestError, TestRunner},
};
use proptest_state_machine::ReferenceStateMachine;
use remittance_service::{
    SWEEP,
    failpoints::{
        OF_A_CLOSING_BY_HAND, OF_A_REVIEW, OF_A_VOID, OF_AN_INQUIRY, OF_THE_CREDIT, OF_THE_DEBIT,
        OF_THE_REFUND, OF_THE_SWEEP, OF_THE_TRANSFER, all,
    },
};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use support::{JayPay, Postgres, Remittance, serve, to_bank, to_member, url};
use tokio::{
    runtime::Runtime,
    sync::watch,
    task::{JoinError, JoinHandle},
    time::timeout,
};
use uuid::Uuid;

const CASES: u32 = 128;
const SHRINKS: u32 = 200;
const MOST_EVENTS: usize = 30;
const MEMBERS: usize = 3;
const FIRST_MEMBER: u64 = 100_000_000_001;
const BANK: &str = "jay-bank";
const STAFF: &str = "operator-kim";
const A_CASE_ENDS_WITHIN: Duration = Duration::from_secs(120);

const DEBITED_AT_MOST_ONCE: &str =
    "the sender of a remittance is debited at most once, by its amount";
const CREDITED_AT_MOST_ONCE: &str =
    "the receiver of a remittance is credited at most once, by its amount";
const REFUNDED_AT_MOST_ONCE_AFTER_A_DEBIT: &str =
    "a remittance is refunded at most once, and only after its debit";
const NEVER_PAID_TWICE: &str = "a remittance never both reaches its receiver and is refunded, unless a person closed its transfer as not paid without an answer of the bank";
const PAID_TWICE_IS_NAMED: &str = "every remittance whose money went out twice is one a person closed without the bank, and once settled each is named as refunded but paid";
const LANDS_AT_MOST_ONCE: &str = "a bank transfer lands at the bank at most once per request id";
const ONE_MOVE_PER_REQUEST_ID: &str = "a request id always names the same move";
const MONEY_IS_CONSERVED: &str = "money is conserved: what left the senders is with the receivers, at the bank, refunded or in transit";
const ENDS_OR_IS_LISTED: &str = "every remittance ends or is listed for review";
const STATUS_MATCHES_THE_MONEY: &str =
    "the final status of a remittance matches the money that moved";
const AN_ANSWER_STAYS: &str = "a request is answered with its ended remittance or as not confirmed, and an answer never changes";
const NO_STATUS_GOES_BACK: &str =
    "a remittance only moves on to a status that follows the one it had, and an ended one stays";
const A_STEP_IS_PUBLISHED_ONCE: &str =
    "the flow of a remittance holds its request and each of its money moves at most once";
const NO_PANIC_WITHOUT_A_FAIL_POINT: &str = "a process without a fail point does not panic";
const A_CASE_ENDS: &str = "an order of events ends";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Answering {
    #[default]
    Acts,
    Refuses,
    DoesNotAnswer,
    LosesTheAnswer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Inquiring {
    #[default]
    Truthfully,
    StillProcessing,
    BeingSent,
    BankDidNotAnswer,
    DoesNotAnswer,
    RefusedButMoved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Call {
    Debit,
    Credit,
    Refund,
    Transfer,
    Confirmation,
}

impl Call {
    fn request_id_ends_with(self) -> &'static str {
        match self {
            Call::Debit | Call::Confirmation => "-decrease",
            Call::Credit => "-increase",
            Call::Refund => "-refund",
            Call::Transfer => "-transfer",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    BeforeTheOtherSideActs,
    AfterTheOtherSideActs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Runner {
    TheRequest,
    TheSweep,
    ARetryInReview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stall {
    of: Runner,
    in_the: Call,
    held: Held,
    answered: Answering,
    meanwhile: Runner,
    meanwhile_answered: Answering,
    then_dies_at: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Move {
    id: String,
    to: String,
    amount: i64,
}

#[derive(Default)]
struct Books {
    answering: BTreeMap<Call, Answering>,
    voids: Answering,
    inquiries: Inquiring,
    voided: BTreeSet<String>,
    asked_without_an_answer: BTreeSet<String>,
    unanswered: BTreeMap<String, Move>,
    cancels_unanswered: bool,
    closed_by_hand: BTreeSet<String>,
    checks_do_not_answer: bool,
    denies_once: Option<Call>,
    wallets: BTreeMap<String, i64>,
    asked: BTreeMap<String, (Move, bool)>,
    refunded: BTreeMap<String, String>,
    debits: Vec<Move>,
    credits: Vec<Move>,
    refunds: Vec<Move>,
    landings: Vec<Move>,
    confirmed: Vec<String>,
    complaints: Vec<String>,
}

impl Books {
    fn answering(&self, call: Call) -> Answering {
        self.answering.get(&call).copied().unwrap_or_default()
    }

    fn first_answer(&mut self, asked: &Move) -> Option<bool> {
        let (first, applied) = self.asked.get(&asked.id)?;
        if first != asked {
            self.complaints
                .push(format!("{asked:?} came after {first:?}"));
        }
        Some(*applied)
    }

    fn void(&mut self, id: &str) -> &'static str {
        match self.asked.get(id) {
            Some((_, true)) => "APPLIED",
            Some((_, false)) => "FAILED",
            None if self.cancels_unanswered && self.asked_without_an_answer.contains(id) => {
                "BANK_ANSWER_UNKNOWN"
            }
            None => {
                self.asked_without_an_answer.remove(id);
                self.voided.insert(id.to_owned());
                "VOIDED"
            }
        }
    }

    fn close_by_hand(&mut self, id: &str) -> &'static str {
        match self.asked.get(id) {
            Some((_, true)) => "APPLIED",
            Some((_, false)) => "FAILED",
            None if self.voided.contains(id) => "VOIDED",
            None if self.asked_without_an_answer.contains(id) => {
                self.closed_by_hand.insert(id.to_owned());
                "CLOSED_AS_NOT_PAID"
            }
            None => {
                self.voided.insert(id.to_owned());
                "VOIDED"
            }
        }
    }

    fn pays_what_a_person_closed(&mut self) {
        let closed: Vec<String> = self
            .closed_by_hand
            .iter()
            .filter(|id| self.asked_without_an_answer.contains(*id))
            .cloned()
            .collect();
        for id in closed {
            let Some(moved) = self.unanswered.get(&id).cloned() else {
                continue;
            };
            self.asked_without_an_answer.remove(&id);
            self.landings.push(moved.clone());
            self.asked.insert(id, (moved, true));
        }
    }

    fn inquire(&mut self, id: &str) -> Option<&'static str> {
        match self.inquiries {
            Inquiring::DoesNotAnswer => None,
            Inquiring::StillProcessing => Some("STILL_PROCESSING"),
            Inquiring::BeingSent => Some("BEING_SENT"),
            Inquiring::BankDidNotAnswer => Some("BANK_DID_NOT_ANSWER"),
            Inquiring::RefusedButMoved => match self.settled_answer(id) {
                "APPLIED" => Some("REFUSED_BUT_MOVED"),
                truthfully => Some(truthfully),
            },
            Inquiring::Truthfully => Some(self.settled_answer(id)),
        }
    }

    fn settled_answer(&mut self, id: &str) -> &'static str {
        match self.asked.get(id) {
            _ if self.voided.contains(id) => "VOIDED",
            Some((_, true)) => "APPLIED",
            Some((_, false)) => "REFUSED",
            None if self.asked_without_an_answer.remove(id) => {
                self.voided.insert(id.to_owned());
                "NEVER_RECEIVED"
            }
            None => "NO_TRANSFER",
        }
    }

    fn change(&mut self, call: Call, asked: Move) -> bool {
        if self.voided.contains(&asked.id) {
            return false;
        }
        if self.closed_by_hand.contains(&asked.id) && !self.asked.contains_key(&asked.id) {
            return false;
        }
        if let Some(applied) = self.first_answer(&asked) {
            return applied;
        }
        self.asked_without_an_answer.remove(&asked.id);
        let applied = self.answering(call) != Answering::Refuses
            && match (call, self.wallets.get_mut(&asked.to)) {
                (Call::Debit, Some(wallet)) if *wallet >= asked.amount => {
                    *wallet -= asked.amount;
                    self.debits.push(asked.clone());
                    true
                }
                (Call::Credit, Some(wallet)) => {
                    *wallet += asked.amount;
                    self.credits.push(asked.clone());
                    true
                }
                (Call::Transfer, _) => {
                    self.landings.push(asked.clone());
                    true
                }
                _ => false,
            };
        self.asked.insert(asked.id.clone(), (asked, applied));
        applied
    }

    fn refund(&mut self, id: &str, debit: &str) -> Option<i64> {
        let refunded = self.debits.iter().find(|moved| moved.id == debit)?.clone();
        let asked = Move {
            id: id.to_owned(),
            ..refunded
        };
        if self.first_answer(&asked).is_some() {
            return Some(asked.amount);
        }
        if self.answering(Call::Refund) == Answering::Refuses
            || self.refunded.get(debit).is_some_and(|by| by != id)
        {
            return None;
        }
        *self.wallets.get_mut(&asked.to)? += asked.amount;
        self.refunded.insert(debit.to_owned(), id.to_owned());
        self.refunds.push(asked.clone());
        let amount = asked.amount;
        self.asked.insert(id.to_owned(), (asked, true));
        Some(amount)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Gate {
    armed: Option<(Call, Held)>,
    parked: bool,
}

#[derive(Clone)]
struct Others {
    books: Arc<Mutex<Books>>,
    gate: watch::Sender<Gate>,
}

impl Default for Others {
    fn default() -> Self {
        Self {
            books: Arc::default(),
            gate: watch::Sender::new(Gate::default()),
        }
    }
}

impl Others {
    async fn start(&self) -> jaypay_common::http_client::Url {
        url(serve(
            Router::new()
                .route("/memberships/{member}", get(membership))
                .route("/banking/info", post(account))
                .route("/money/decrease", post(decrease))
                .route("/money/increase", post(increase))
                .route("/money/increase/void", post(void))
                .route("/banking/firmbanking/void", post(void))
                .route(
                    "/banking/firmbanking/close-as-not-paid",
                    post(close_as_not_paid),
                )
                .route("/money/refund", post(refund))
                .route("/ledger/transfers/confirm", post(confirm))
                .route("/ledger/staff-alone-actions", post(alone))
                .route("/ledger/bank-claims/answer", post(claim_answered))
                .route("/ledger/bank-claims/recover", post(claim_recovered))
                .route("/banking/firmbanking/request", post(transfer))
                .route("/banking/firmbanking/inquire", post(inquire))
                .with_state(self.clone()),
        )
        .await)
    }

    fn with<T>(&self, read: impl FnOnce(&mut Books) -> T) -> T {
        read(&mut self.books.lock().unwrap())
    }

    fn open_again(&self, opening: &[i64]) {
        self.with(|books| {
            *books = Books::default();
            for (index, balance) in opening.iter().enumerate() {
                books.wallets.insert(member(index), *balance);
            }
        });
        self.gate.send_replace(Gate::default());
    }

    fn answer_again(&self) {
        self.with(|books| {
            books.answering.clear();
            books.voids = Answering::Acts;
            books.cancels_unanswered = false;
            books.inquiries = Inquiring::Truthfully;
            books.checks_do_not_answer = false;
        });
    }

    fn answers(&self, call: Call, answering: Option<Answering>) -> Option<Answering> {
        self.with(|books| match answering {
            Some(answering) => books.answering.insert(call, answering),
            None => books.answering.remove(&call),
        })
    }

    fn denies_what_it_did(&self, call: Call) -> bool {
        self.with(|books| books.denies_once.take_if(|denied| *denied == call))
            .is_some()
    }

    fn holds_the_next(&self, call: Call, held: Held) {
        self.gate.send_replace(Gate {
            armed: Some((call, held)),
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

    async fn park(&self, call: Call, at: Held) {
        let parked = self.gate.send_if_modified(|gate| {
            let here = gate.armed == Some((call, at)) && !gate.parked;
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

    async fn acts<T>(&self, call: Call, act: impl FnOnce(&mut Books) -> T) -> Option<T> {
        self.park(call, Held::BeforeTheOtherSideActs).await;
        let answering = self.with(|books| books.answering(call));
        if answering == Answering::DoesNotAnswer {
            return None;
        }
        let acted = self.with(act);
        self.park(call, Held::AfterTheOtherSideActs).await;
        (answering != Answering::LosesTheAnswer).then_some(acted)
    }
}

fn unavailable() -> Response {
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

async fn membership(State(others): State<Others>, Path(member): Path<String>) -> Response {
    let (silent, known) = others.with(|books| {
        (
            books.checks_do_not_answer,
            books.wallets.contains_key(&member),
        )
    });
    if silent {
        return unavailable();
    }
    if !known {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(json!({ "membershipId": member, "valid": true })).into_response()
}

async fn account(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    if others.with(|books| books.checks_do_not_answer) {
        return unavailable();
    }
    Json(json!({
        "bankName": asked["bankName"],
        "bankAccountNumber": asked["bankAccountNumber"],
        "valid": true,
    }))
    .into_response()
}

async fn changes(others: &Others, call: Call, asked: &Value) -> Response {
    let moved = Move {
        id: text(&asked["requestId"]),
        to: text(&asked["targetMembershipId"]),
        amount: asked["amount"].as_i64().unwrap_or_default(),
    };
    let answer = json!({
        "moneyChangingRequestId": moved.id,
        "moneyChangingType": if call == Call::Credit { 1 } else { 2 },
        "amount": moved.amount,
    });
    let id = moved.id.clone();
    match others.acts(call, |books| books.change(call, moved)).await {
        None => unavailable(),
        Some(applied) => {
            let mut answer = answer;
            let applied = applied && !others.denies_what_it_did(call);
            let voided = others.with(|books| books.voided.contains(&id));
            answer["moneyChangingResultStatus"] = json!(match (applied, voided) {
                (true, _) => 1,
                (false, true) => 4,
                (false, false) => 2,
            });
            Json(answer).into_response()
        }
    }
}

async fn decrease(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    changes(&others, Call::Debit, &asked).await
}

async fn increase(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    changes(&others, Call::Credit, &asked).await
}

async fn alone() -> Response {
    Json(json!({"recorded": true, "totalBefore": 0})).into_response()
}

async fn claim_answered(Json(asked): Json<Value>) -> Response {
    let settled = if asked["bankPaid"] == json!(true) {
        "RECOVERABLE"
    } else {
        "SETTLED"
    };
    Json(json!({"requestId": asked["requestId"], "status": settled})).into_response()
}

async fn claim_recovered(Json(asked): Json<Value>) -> Response {
    Json(json!({"requestId": asked["requestId"], "status": "RECOVERED"})).into_response()
}

async fn refund(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    let id = text(&asked["requestId"]);
    let debit = text(&asked["refundedRequestId"]);
    match others
        .acts(Call::Refund, |books| books.refund(&id, &debit))
        .await
    {
        None => unavailable(),
        Some(None) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "NOT_REFUNDABLE" })),
        )
            .into_response(),
        Some(Some(amount)) => Json(json!({
            "moneyChangingRequestId": id,
            "moneyChangingType": 1,
            "moneyChangingResultStatus": 1,
            "amount": amount,
        }))
        .into_response(),
    }
}

async fn void(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    let id = text(&asked["requestId"]);
    let answered = others.with(|books| match books.voids {
        Answering::DoesNotAnswer | Answering::Refuses => None,
        Answering::Acts => Some(books.void(&id)),
        Answering::LosesTheAnswer => {
            books.void(&id);
            None
        }
    });
    match answered {
        None => unavailable(),
        Some(outcome) => Json(json!({ "requestId": id, "outcome": outcome })).into_response(),
    }
}

async fn close_as_not_paid(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    let id = text(&asked["requestId"]);
    let answered = others.with(|books| match books.voids {
        Answering::DoesNotAnswer | Answering::Refuses => None,
        Answering::Acts => Some(books.close_by_hand(&id)),
        Answering::LosesTheAnswer => {
            books.close_by_hand(&id);
            None
        }
    });
    match answered {
        None => unavailable(),
        Some(outcome) => Json(json!({ "requestId": id, "outcome": outcome })).into_response(),
    }
}

async fn inquire(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    let id = text(&asked["requestId"]);
    let mut answered = match others.with(|books| books.inquire(&id)) {
        None => return unavailable(),
        Some(outcome) => json!({ "requestId": id, "outcome": outcome }),
    };
    if ["REFUSED", "REFUSED_BUT_MOVED"].contains(&answered["outcome"].as_str().unwrap_or_default())
    {
        answered["bankDecision"] = json!("REFUSED");
        answered["refusalCode"] = json!("ACCOUNT_CLOSED");
        answered["refusalMessage"] = json!("The account is closed");
    }
    Json(answered).into_response()
}

async fn confirm(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    let debit = text(&asked["requestId"]);
    let confirmed = others
        .acts(Call::Confirmation, |books| {
            if !books.confirmed.contains(&debit) {
                books.confirmed.push(debit.clone());
            }
        })
        .await;
    match confirmed {
        None => unavailable(),
        Some(()) => Json(json!({ "requestId": debit })).into_response(),
    }
}

async fn transfer(State(others): State<Others>, Json(asked): Json<Value>) -> Response {
    let moved = Move {
        id: text(&asked["requestId"]),
        to: text(&asked["toBankAccountNumber"]),
        amount: asked["moneyAmount"].as_i64().unwrap_or_default(),
    };
    let (id, amount) = (moved.id.clone(), moved.amount);
    let unanswered = moved.clone();
    if others.with(|books| books.closed_by_hand.contains(&id) && !books.asked.contains_key(&id)) {
        return unavailable();
    }
    match others
        .acts(Call::Transfer, |books| books.change(Call::Transfer, moved))
        .await
    {
        None => {
            others.with(|books| {
                if !books.asked.contains_key(&id) && !books.voided.contains(&id) {
                    books.asked_without_an_answer.insert(id.clone());
                    books.unanswered.insert(id, unanswered);
                }
            });
            unavailable()
        }
        Some(landed) => {
            let landed = landed && !others.denies_what_it_did(Call::Transfer);
            Json(json!({
                "requestId": id,
                "moneyAmount": amount,
                "transferStatus": if landed { "SUCCEEDED" } else { "FAILED" },
            }))
            .into_response()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum To {
    Member { places_after_the_sender: usize },
    BankAccount,
}

#[derive(Clone, Copy, Debug)]
enum Request {
    New { sender: usize, to: To, amount: i64 },
    Again { remittance: usize },
}

#[derive(Clone, Debug)]
enum Event {
    Remit {
        sender: usize,
        to: To,
        amount: i64,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    RemitAgain {
        remittance: usize,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    RunStalls {
        remittance: Request,
        stall: Stall,
    },
    MoneyServiceAnswers {
        call: Call,
        answering: Answering,
    },
    BankAnswers(Answering),
    VoidsAnswer(Answering),
    CancelsAnswered(bool),
    BankPaysWhatAPersonClosed,
    InquiriesAnswer(Inquiring),
    ChecksAnswer(bool),
    SweepIsDue,
    Sweep {
        dies_at: Option<&'static str>,
    },
    SweepsRunOut,
    RetryInReview {
        remittance: usize,
        dies_at: Option<&'static str>,
    },
    RefundByHand {
        remittance: usize,
        dies_at: Option<&'static str>,
    },
    CloseByHand {
        remittance: usize,
        dies_at: Option<&'static str>,
    },
}

impl Event {
    fn runs_the_service(&self) -> bool {
        !matches!(
            self,
            Event::MoneyServiceAnswers { .. }
                | Event::BankAnswers(_)
                | Event::VoidsAnswer(_)
                | Event::CancelsAnswered(_)
                | Event::BankPaysWhatAPersonClosed
                | Event::InquiriesAnswer(_)
                | Event::ChecksAnswer(_)
        )
    }
}

#[derive(Clone, Debug)]
struct Drawn {
    opening: Vec<i64>,
    remittances: usize,
}

struct Orders;

fn points_of_the_steps() -> Vec<&'static str> {
    [
        OF_THE_DEBIT,
        OF_THE_CREDIT,
        OF_AN_INQUIRY,
        OF_THE_TRANSFER,
        OF_THE_REFUND,
    ]
    .concat()
}

fn points_of_a_request() -> Vec<&'static str> {
    all()
        .into_iter()
        .filter(|point| {
            !OF_THE_SWEEP.contains(point)
                && !OF_A_REVIEW.contains(point)
                && !OF_A_VOID.contains(point)
                && !OF_A_CLOSING_BY_HAND.contains(point)
        })
        .collect()
}

fn death_at(points: Vec<&'static str>) -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        2 => Just(None),
        1 => select(points).prop_map(Some),
    ]
}

fn receiver() -> impl Strategy<Value = To> + Clone {
    prop_oneof![
        (1..MEMBERS).prop_map(|places_after_the_sender| To::Member {
            places_after_the_sender
        }),
        Just(To::BankAccount),
    ]
}

fn as_the_service_answers(call: Call, answering: Answering) -> Answering {
    match (call, answering) {
        (Call::Confirmation, Answering::Refuses) => Answering::DoesNotAnswer,
        _ => answering,
    }
}

fn stall(remittance: BoxedStrategy<Request>, of: Vec<Runner>) -> BoxedStrategy<Event> {
    let runner = || {
        select(vec![
            Runner::TheRequest,
            Runner::TheSweep,
            Runner::ARetryInReview,
        ])
    };
    (
        remittance,
        select(of),
        select(vec![
            Call::Debit,
            Call::Credit,
            Call::Refund,
            Call::Transfer,
            Call::Confirmation,
        ]),
        select(vec![
            Held::BeforeTheOtherSideActs,
            Held::AfterTheOtherSideActs,
        ]),
        (answering(), runner(), answering()),
        death_at(points_of_the_steps()),
    )
        .prop_map(
            |(
                remittance,
                of,
                in_the,
                held,
                (answered, meanwhile, meanwhile_answered),
                then_dies_at,
            )| {
                let answered = as_the_service_answers(in_the, answered);
                Event::RunStalls {
                    remittance,
                    stall: Stall {
                        of,
                        in_the,
                        held: if answered == Answering::DoesNotAnswer {
                            Held::BeforeTheOtherSideActs
                        } else {
                            held
                        },
                        answered,
                        meanwhile,
                        meanwhile_answered: as_the_service_answers(in_the, meanwhile_answered),
                        then_dies_at,
                    },
                }
            },
        )
        .boxed()
}

fn answering() -> impl Strategy<Value = Answering> {
    select(vec![
        Answering::Acts,
        Answering::Refuses,
        Answering::DoesNotAnswer,
        Answering::LosesTheAnswer,
    ])
}

impl ReferenceStateMachine for Orders {
    type State = Drawn;
    type Transition = Event;

    fn init_state() -> BoxedStrategy<Drawn> {
        proptest::collection::vec(0..=3000_i64, MEMBERS)
            .prop_map(|opening| Drawn {
                opening,
                remittances: 0,
            })
            .boxed()
    }

    fn transitions(drawn: &Drawn) -> BoxedStrategy<Event> {
        let new = (0..MEMBERS, receiver(), 1..=600_i64);
        let mut events = vec![
            (
                6,
                (new.clone(), 1..=3_usize, death_at(points_of_a_request()))
                    .prop_map(|((sender, to, amount), copies, dies_at)| Event::Remit {
                        sender,
                        to,
                        amount,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ),
            (
                2,
                stall(
                    new.prop_map(|(sender, to, amount)| Request::New { sender, to, amount })
                        .boxed(),
                    vec![Runner::TheRequest],
                ),
            ),
            (
                5,
                (
                    select(vec![
                        Call::Debit,
                        Call::Credit,
                        Call::Refund,
                        Call::Confirmation,
                    ]),
                    answering(),
                )
                    .prop_map(|(call, answering)| Event::MoneyServiceAnswers {
                        call,
                        answering: as_the_service_answers(call, answering),
                    })
                    .boxed(),
            ),
            (2, answering().prop_map(Event::BankAnswers).boxed()),
            (2, answering().prop_map(Event::VoidsAnswer).boxed()),
            (2, any::<bool>().prop_map(Event::CancelsAnswered).boxed()),
            (2, Just(Event::BankPaysWhatAPersonClosed).boxed()),
            (
                2,
                select(vec![
                    Inquiring::Truthfully,
                    Inquiring::StillProcessing,
                    Inquiring::BeingSent,
                    Inquiring::BankDidNotAnswer,
                    Inquiring::DoesNotAnswer,
                    Inquiring::RefusedButMoved,
                ])
                .prop_map(Event::InquiriesAnswer)
                .boxed(),
            ),
            (1, any::<bool>().prop_map(Event::ChecksAnswer).boxed()),
            (3, Just(Event::SweepIsDue).boxed()),
            (
                4,
                death_at([OF_THE_SWEEP.to_vec(), points_of_the_steps()].concat())
                    .prop_map(|dies_at| Event::Sweep { dies_at })
                    .boxed(),
            ),
            (3, Just(Event::SweepsRunOut).boxed()),
        ];
        if drawn.remittances > 0 {
            let remittances = 0..drawn.remittances;
            events.push((
                4,
                (
                    remittances.clone(),
                    1..=3_usize,
                    death_at(points_of_a_request()),
                )
                    .prop_map(|(remittance, copies, dies_at)| Event::RemitAgain {
                        remittance,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ));
            events.push((
                4,
                stall(
                    remittances
                        .clone()
                        .prop_map(|remittance| Request::Again { remittance })
                        .boxed(),
                    vec![Runner::TheRequest, Runner::TheSweep, Runner::ARetryInReview],
                ),
            ));
            events.push((
                3,
                (
                    remittances.clone(),
                    death_at([OF_A_REVIEW.to_vec(), points_of_the_steps()].concat()),
                )
                    .prop_map(|(remittance, dies_at)| Event::RetryInReview {
                        remittance,
                        dies_at,
                    })
                    .boxed(),
            ));
            events.push((
                3,
                (
                    remittances.clone(),
                    death_at(
                        [
                            OF_A_VOID.to_vec(),
                            OF_A_CLOSING_BY_HAND.to_vec(),
                            OF_A_REVIEW.to_vec(),
                            points_of_the_steps(),
                        ]
                        .concat(),
                    ),
                )
                    .prop_map(|(remittance, dies_at)| Event::CloseByHand {
                        remittance,
                        dies_at,
                    })
                    .boxed(),
            ));
            events.push((
                4,
                (
                    remittances,
                    death_at(
                        [
                            OF_A_VOID.to_vec(),
                            OF_A_REVIEW.to_vec(),
                            points_of_the_steps(),
                        ]
                        .concat(),
                    ),
                )
                    .prop_map(|(remittance, dies_at)| Event::RefundByHand {
                        remittance,
                        dies_at,
                    })
                    .boxed(),
            ));
        }
        Union::new_weighted(events).boxed()
    }

    fn apply(mut drawn: Drawn, event: &Event) -> Drawn {
        if let Event::Remit { .. }
        | Event::RunStalls {
            remittance: Request::New { .. },
            ..
        } = event
        {
            drawn.remittances += 1;
        }
        drawn
    }

    fn preconditions(drawn: &Drawn, event: &Event) -> bool {
        match event {
            Event::RemitAgain { remittance, .. }
            | Event::RunStalls {
                remittance: Request::Again { remittance },
                ..
            }
            | Event::RetryInReview { remittance, .. }
            | Event::RefundByHand { remittance, .. }
            | Event::CloseByHand { remittance, .. } => *remittance < drawn.remittances,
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Ended(String),
    NotConfirmed,
    Lost,
    Other(String),
}

struct Asked {
    request_id: String,
    body: String,
    sender: String,
    receiver: String,
    to_a_member: bool,
    amount: i64,
    answers: Vec<Answer>,
}

#[derive(Debug, sqlx::FromRow)]
struct Stored {
    id: String,
    request_id: String,
    status: String,
    attempts: i32,
    bank_answer: Option<String>,
    closed_without_the_bank: bool,
    paid_after_refund: bool,
}

impl Stored {
    fn ended(&self) -> bool {
        ["COMPLETED", "FAILED", "REFUNDED"].contains(&self.status.as_str())
    }

    fn waits_for_the_bank(&self) -> bool {
        self.status == "TRANSFERRING"
            && self.bank_answer.as_deref().is_some_and(|answer| {
                [
                    "STILL_PROCESSING",
                    "BEING_SENT",
                    "BANK_DID_NOT_ANSWER",
                    "BANKING_DID_NOT_ANSWER",
                ]
                .contains(&answer)
            })
    }

    fn waits_for_no_sweep(&self) -> bool {
        self.ended() || (self.attempts >= SWEEP.attempts && !self.waits_for_the_bank())
    }

    fn has_no_sweep_left(&self) -> bool {
        !self.ended() && !self.waits_for_the_bank() && self.attempts >= SWEEP.attempts
    }
}

fn member(index: usize) -> String {
    (FIRST_MEMBER + u64::try_from(index).unwrap()).to_string()
}

struct Stack {
    remittance: Remittance,
    others: Others,
    rows: PgPool,
}

struct Run<'a> {
    stack: &'a Stack,
    opening: i64,
    asked: Vec<Asked>,
    reached: BTreeMap<String, String>,
    published: BTreeMap<(String, String), usize>,
}

impl<'a> Run<'a> {
    fn on(stack: &'a Stack, opening: &[i64]) -> Self {
        Self {
            stack,
            opening: opening.iter().sum(),
            asked: Vec::new(),
            reached: BTreeMap::new(),
            published: BTreeMap::new(),
        }
    }
}

fn follows(before: &str, after: &str) -> bool {
    before == after
        || match before {
            "REQUESTED" => true,
            "DEBITED" => ["TRANSFERRING", "COMPLETED", "REFUNDING", "REFUNDED"].contains(&after),
            "TRANSFERRING" => ["COMPLETED", "REFUNDING", "REFUNDED"].contains(&after),
            "REFUNDING" => after == "REFUNDED",
            _ => false,
        }
}

async fn answer_of(request: reqwest::RequestBuilder) -> Answer {
    let Ok(answer) = request.send().await else {
        return Answer::Lost;
    };
    let status = answer.status();
    let text = answer.text().await.unwrap_or_default();
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match (status, body["remittanceStatus"].as_str()) {
        (StatusCode::OK, Some(ended)) => Answer::Ended(ended.to_owned()),
        (StatusCode::SERVICE_UNAVAILABLE, _) => Answer::NotConfirmed,
        _ => Answer::Other(format!("{status} {text}")),
    }
}

fn no_panic<T>(joined: Result<T, JoinError>) -> Result<(), Broken> {
    match joined {
        Err(death) if death.is_panic() => broken(NO_PANIC_WITHOUT_A_FAIL_POINT, death.to_string()),
        _ => Ok(()),
    }
}

impl Stack {
    async fn start() -> Self {
        let others = Others::default();
        let neighbours = others.start().await;
        let remittance = Remittance::start_beside(
            Postgres::start().await,
            SWEEP,
            JayPay::default(),
            neighbours,
        )
        .await;
        let rows = PgPoolOptions::new()
            .max_connections(1)
            .test_before_acquire(false)
            .connect(&remittance.postgres.url)
            .await
            .unwrap();
        Self {
            remittance,
            others,
            rows,
        }
    }

    async fn execute(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(&self.rows).await.unwrap();
    }

    async fn starts_empty(&self, opening: &[i64]) {
        self.execute("TRUNCATE remittance, review_action").await;
        self.remittance.takes_flow_steps();
        self.others.open_again(opening);
    }

    async fn dying_at<T>(&self, point: Option<&'static str>, work: impl Future<Output = T>) -> T {
        let failpoints = &self.remittance.failpoints;
        if let Some(point) = point {
            fail_parallel::cfg(failpoints.clone(), point, "panic").unwrap();
        }
        let done = work.await;
        if let Some(point) = point {
            fail_parallel::remove(failpoints.clone(), point);
        }
        done
    }

    fn request(&self, asked: &Asked) -> reqwest::RequestBuilder {
        self.remittance
            .client()
            .post(format!("{}/remittance/request", self.remittance.service))
            .header("content-type", "application/json")
            .body(asked.body.clone())
    }

    async fn the_sweep_is_due(&self) {
        self.execute("UPDATE remittance SET requested_at = requested_at - interval '60 seconds'")
            .await;
    }

    async fn sweeps(&self, dies_at: Option<&'static str>) -> Result<(), Broken> {
        let service = self.remittance.remittances.clone();
        let swept = self
            .dying_at(
                dies_at,
                tokio::spawn(async move { service.sweep().await.map_err(|_| ()) }),
            )
            .await;
        if dies_at.is_none() {
            no_panic(swept)?;
        }
        Ok(())
    }

    async fn stored(&self) -> Vec<Stored> {
        sqlx::query_as(
            "SELECT remittance_id::text AS id, request_id, remittance_status AS status, \
             sweep_attempts AS attempts, bank_answer, paid_after_refund, \
             EXISTS (SELECT 1 FROM review_action WHERE review_action.remittance_id = remittance.remittance_id \
                     AND action = 'CLOSE_AS_NOT_PAID' AND outcome = 'CLOSED_WITHOUT_THE_BANK') \
             AS closed_without_the_bank FROM remittance ORDER BY requested_at, request_id",
        )
        .fetch_all(&self.rows)
        .await
        .unwrap()
    }

    async fn id_of(&self, asked: &Asked) -> Option<String> {
        sqlx::query_scalar("SELECT remittance_id::text FROM remittance WHERE request_id = $1")
            .bind(&asked.request_id)
            .fetch_optional(&self.rows)
            .await
            .unwrap()
    }

    async fn the_bank_waited_too_long(&self) {
        self.execute(
            "UPDATE remittance SET bank_processing_since = bank_processing_since - interval '2 hours', \
             bank_unreached_since = bank_unreached_since - interval '2 hours'",
        )
        .await;
    }

    async fn closes_by_hand(&self, asked: &Asked, dies_at: Option<&'static str>) {
        let Some(id) = self.id_of(asked).await else {
            return;
        };
        self.the_bank_waited_too_long().await;
        let transfer = of(&id, Call::Transfer);
        let landed = self
            .others
            .with(|books| books.landings.iter().any(|landing| landing.id == transfer));
        let action = if landed {
            "close-as-paid"
        } else {
            "close-as-not-paid"
        };
        if let Some(close) = self.review(asked, action).await {
            let _ = self.dying_at(dies_at, close.send()).await;
        }
    }

    async fn review(&self, asked: &Asked, action: &str) -> Option<reqwest::RequestBuilder> {
        let id = self.id_of(asked).await?;
        Some(
            self.remittance
                .client()
                .post(format!(
                    "{}/remittance/reviews/{id}/{action}",
                    self.remittance.service
                ))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", STAFF)
                .body(
                    json!({ "reasonCode": "SYSTEM_FAULT", "reason": "drawn", "reference": "STATEMENT-1" })
                        .to_string(),
                ),
        )
    }

    async fn acts_on_review(&self, asked: &Asked, action: &str, dies_at: Option<&'static str>) {
        if let Some(review) = self.review(asked, action).await {
            let _ = self.dying_at(dies_at, review.send()).await;
        }
    }

    async fn listed_for_review(&self) -> Vec<String> {
        let (status, listed) = self
            .remittance
            .send(
                self.remittance
                    .client()
                    .get(format!("{}/remittance/reviews", self.remittance.service)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        listed["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .map(|review| text(&review["remittanceId"]))
            .collect()
    }

    async fn conditions(&self) -> String {
        let mut said = String::new();
        let _ = writeln!(said, "remittances:");
        for stored in self.stored().await {
            let _ = writeln!(
                said,
                "  {} of {} is {} after {} sweeps",
                stored.id, stored.request_id, stored.status, stored.attempts
            );
        }
        let listed = self.listed_for_review().await;
        let _ = writeln!(said, "listed for review: {listed:?}");
        self.others.with(|books| {
            let _ = writeln!(said, "the other services:");
            let _ = writeln!(said, "  wallets {:?}", books.wallets);
            for (moved, moves) in [
                ("debits", &books.debits),
                ("credits", &books.credits),
                ("refunds", &books.refunds),
                ("transfers that landed", &books.landings),
            ] {
                let _ = writeln!(said, "  {moved}:");
                for one in moves {
                    let _ = writeln!(said, "    {} {} to {}", one.id, one.amount, one.to);
                }
            }
            let _ = writeln!(
                said,
                "  transfers confirmed in the ledger {:?}",
                books.confirmed
            );
            let _ = writeln!(said, "  complaints {:?}", books.complaints);
        });
        said
    }

    async fn runs(
        &self,
        drawn: &Drawn,
        events: &[Event],
        seen: Option<&AtomicUsize>,
    ) -> Result<(), Broken> {
        self.starts_empty(&drawn.opening).await;
        let mut run = Run::on(self, &drawn.opening);
        let checked = async {
            run.holds_after_every_event().await?;
            for event in events {
                if let Some(seen) = seen {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
                run.applies(event).await?;
                if event.runs_the_service() {
                    run.holds_after_every_event().await?;
                }
            }
            run.settles().await?;
            run.holds_after_every_event().await?;
            run.holds_once_settled().await
        };
        let outcome = timeout(A_CASE_ENDS_WITHIN, checked)
            .await
            .unwrap_or_else(|_| broken(A_CASE_ENDS, format!("not within {A_CASE_ENDS_WITHIN:?}")));
        for point in all() {
            fail_parallel::remove(self.remittance.failpoints.clone(), point);
        }
        self.others.lets_go();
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
    fn asks_new(&mut self, sender: usize, to: To, amount: i64) -> usize {
        let index = self.asked.len();
        let request_id = format!("request-{index}");
        let from = member(sender);
        let (receiver, body) = match to {
            To::Member {
                places_after_the_sender,
            } => {
                let receiver = member((sender + places_after_the_sender) % MEMBERS);
                let body = to_member(&request_id, &from, &receiver, &amount.to_string());
                (receiver, body)
            }
            To::BankAccount => {
                let account = format!("1002-{index}");
                let body = to_bank(&request_id, &from, BANK, &account, &amount.to_string());
                (account, body)
            }
        };
        self.asked.push(Asked {
            request_id,
            body,
            sender: from,
            receiver,
            to_a_member: matches!(to, To::Member { .. }),
            amount,
            answers: Vec::new(),
        });
        index
    }

    async fn asks(&mut self, remittance: usize, copies: usize, dies_at: Option<&'static str>) {
        let stack = self.stack;
        let copies = if dies_at.is_some() { 1 } else { copies };
        let asked = &self.asked[remittance];
        let answers = stack
            .dying_at(dies_at, async {
                let sent: Vec<_> = (0..copies)
                    .map(|_| tokio::spawn(answer_of(stack.request(asked))))
                    .collect();
                let mut answers = Vec::new();
                for answer in sent {
                    answers.push(answer.await.unwrap());
                }
                answers
            })
            .await;
        self.asked[remittance].answers.extend(answers);
    }

    async fn starts(&self, remittance: usize, runner: Runner) -> JoinHandle<Option<Answer>> {
        let stack = self.stack;
        let asked = &self.asked[remittance];
        match runner {
            Runner::TheRequest => {
                let request = stack.request(asked);
                tokio::spawn(async move { Some(answer_of(request).await) })
            }
            Runner::TheSweep => {
                stack.the_sweep_is_due().await;
                let service = stack.remittance.remittances.clone();
                tokio::spawn(async move {
                    let _ = service.sweep().await;
                    None
                })
            }
            Runner::ARetryInReview => {
                let retry = stack.review(asked, "retry").await;
                tokio::spawn(async move {
                    if let Some(retry) = retry {
                        let _ = retry.send().await;
                    }
                    None
                })
            }
        }
    }

    fn ended(
        &mut self,
        remittance: usize,
        run: Result<Option<Answer>, JoinError>,
    ) -> Result<(), Broken> {
        match run {
            Ok(answer) => {
                self.asked[remittance].answers.extend(answer);
                Ok(())
            }
            Err(death) => no_panic::<()>(Err(death)),
        }
    }

    async fn stalls(&mut self, remittance: usize, stall: Stall) -> Result<(), Broken> {
        let stack = self.stack;
        let others = &stack.others;
        let answered_before = others.answers(stall.in_the, Some(stall.answered));
        others.holds_the_next(stall.in_the, stall.held);
        let mut stalled = self.starts(remittance, stall.of).await;
        let ended_before_the_call = tokio::select! {
            ended = &mut stalled => Some(ended),
            () = others.holds_a_call() => None,
        };
        others.holds_no_call();
        let checked = match ended_before_the_call {
            Some(ended) => self.ended(remittance, ended),
            None => {
                others.answers(stall.in_the, Some(stall.meanwhile_answered));
                let meanwhile = self.starts(remittance, stall.meanwhile).await.await;
                others.answers(stall.in_the, Some(stall.answered));
                let ended = stack
                    .dying_at(stall.then_dies_at, async {
                        others.lets_go();
                        stalled.await
                    })
                    .await;
                let meanwhile = self.ended(remittance, meanwhile);
                match ended {
                    Err(_) if stall.then_dies_at.is_some() => meanwhile,
                    ended => meanwhile.and(self.ended(remittance, ended)),
                }
            }
        };
        others.lets_go();
        others.answers(stall.in_the, answered_before);
        checked
    }

    async fn applies(&mut self, event: &Event) -> Result<(), Broken> {
        let stack = self.stack;
        match *event {
            Event::Remit {
                sender,
                to,
                amount,
                copies,
                dies_at,
            } => {
                let remittance = self.asks_new(sender, to, amount);
                self.asks(remittance, copies, dies_at).await;
            }
            Event::RemitAgain {
                remittance,
                copies,
                dies_at,
            } => self.asks(remittance, copies, dies_at).await,
            Event::RunStalls { remittance, stall } => {
                let remittance = match remittance {
                    Request::New { sender, to, amount } => self.asks_new(sender, to, amount),
                    Request::Again { remittance } => remittance,
                };
                self.stalls(remittance, stall).await?;
            }
            Event::MoneyServiceAnswers { call, answering } => {
                stack
                    .others
                    .with(|books| books.answering.insert(call, answering));
            }
            Event::BankAnswers(answering) => {
                stack
                    .others
                    .with(|books| books.answering.insert(Call::Transfer, answering));
            }
            Event::VoidsAnswer(answering) => {
                stack.others.with(|books| books.voids = answering);
            }
            Event::CancelsAnswered(answered) => {
                stack
                    .others
                    .with(|books| books.cancels_unanswered = !answered);
            }
            Event::BankPaysWhatAPersonClosed => {
                stack.others.with(Books::pays_what_a_person_closed);
            }
            Event::InquiriesAnswer(inquiring) => {
                stack.others.with(|books| books.inquiries = inquiring);
            }
            Event::ChecksAnswer(answer) => {
                stack
                    .others
                    .with(|books| books.checks_do_not_answer = !answer);
            }
            Event::SweepIsDue => stack.the_sweep_is_due().await,
            Event::Sweep { dies_at } => stack.sweeps(dies_at).await?,
            Event::SweepsRunOut => {
                for _ in 0..SWEEP.attempts {
                    stack.the_sweep_is_due().await;
                    stack.sweeps(None).await?;
                }
            }
            Event::RetryInReview {
                remittance,
                dies_at,
            } => {
                stack
                    .acts_on_review(&self.asked[remittance], "retry", dies_at)
                    .await;
            }
            Event::RefundByHand {
                remittance,
                dies_at,
            } => {
                stack
                    .acts_on_review(&self.asked[remittance], "refund", dies_at)
                    .await;
            }
            Event::CloseByHand {
                remittance,
                dies_at,
            } => {
                stack.closes_by_hand(&self.asked[remittance], dies_at).await;
            }
        }
        Ok(())
    }

    async fn settles(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        stack.others.answer_again();
        for remittance in 0..self.asked.len() {
            self.asks(remittance, 1, None).await;
        }
        for _ in 0..SWEEP.attempts {
            stack.the_sweep_is_due().await;
            stack.sweeps(None).await?;
            if stack.stored().await.iter().all(Stored::waits_for_no_sweep) {
                break;
            }
        }
        Ok(())
    }

    async fn holds_after_every_event(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        let stored = stack.stored().await;
        for stored in &stored {
            let before = self
                .reached
                .insert(stored.request_id.clone(), stored.status.clone());
            holds(
                NO_STATUS_GOES_BACK,
                before
                    .as_deref()
                    .is_none_or(|before| follows(before, &stored.status)),
                || format!("{stored:?} was {before:?}"),
            )?;
        }
        for step in stack.remittance.takes_flow_steps() {
            let (request_id, step) = (text(&step["flowId"]), text(&step["step"]));
            *self.published.entry((request_id, step)).or_default() += 1;
        }
        for ((request_id, step), times) in &self.published {
            holds(A_STEP_IS_PUBLISHED_ONCE, *times == 1, || {
                format!("the flow of {request_id} holds {step} {times} times")
            })?;
        }
        let listed = if stored.iter().any(Stored::has_no_sweep_left) {
            stack.listed_for_review().await
        } else {
            Vec::new()
        };
        let (debits, credits, refunds, landings, confirmed, complaints, wallets) =
            stack.others.with(|books| {
                (
                    books.debits.clone(),
                    books.credits.clone(),
                    books.refunds.clone(),
                    books.landings.clone(),
                    books.confirmed.clone(),
                    books.complaints.clone(),
                    books.wallets.values().sum::<i64>(),
                )
            });
        holds(ONE_MOVE_PER_REQUEST_ID, complaints.is_empty(), || {
            complaints.join("\n")
        })?;
        for (invariant, call, moves) in [
            (DEBITED_AT_MOST_ONCE, Call::Debit, &debits),
            (CREDITED_AT_MOST_ONCE, Call::Credit, &credits),
            (REFUNDED_AT_MOST_ONCE_AFTER_A_DEBIT, Call::Refund, &refunds),
            (LANDS_AT_MOST_ONCE, Call::Transfer, &landings),
        ] {
            for moved in moves {
                holds(
                    invariant,
                    stored.iter().any(|stored| moved.id == of(&stored.id, call)),
                    || format!("{moved:?} belongs to no remittance"),
                )?;
            }
        }

        let mut in_transit = 0;
        let mut paid_twice = 0;
        for stored in &stored {
            let Some(asked) = self
                .asked
                .iter()
                .find(|asked| asked.request_id == stored.request_id)
            else {
                return broken(
                    ENDS_OR_IS_LISTED,
                    format!("{stored:?} is stored and nobody asked for it"),
                );
            };
            let moved = |moves: &[Move], call: Call, to: &str| -> (usize, bool) {
                let of_this: Vec<&Move> = moves
                    .iter()
                    .filter(|moved| moved.id == of(&stored.id, call))
                    .collect();
                (
                    of_this.len(),
                    of_this
                        .iter()
                        .all(|moved| moved.to == to && moved.amount == asked.amount),
                )
            };
            let (debited, as_asked) = moved(&debits, Call::Debit, &asked.sender);
            let said = |moves: String| {
                format!(
                    "{} of {}, {} from {} to {}, is {}: {moves}",
                    stored.id,
                    stored.request_id,
                    asked.amount,
                    asked.sender,
                    asked.receiver,
                    stored.status
                )
            };
            holds(DEBITED_AT_MOST_ONCE, debited <= 1 && as_asked, || {
                said(format!("debited {debited} times"))
            })?;
            let (credited, as_asked) = moved(&credits, Call::Credit, &asked.receiver);
            holds(
                CREDITED_AT_MOST_ONCE,
                credited <= usize::from(asked.to_a_member) && as_asked,
                || said(format!("credited {credited} times")),
            )?;
            let (landed, as_asked) = moved(&landings, Call::Transfer, &asked.receiver);
            holds(
                LANDS_AT_MOST_ONCE,
                landed <= usize::from(!asked.to_a_member) && as_asked,
                || said(format!("landed {landed} times")),
            )?;
            let (refunded, as_asked) = moved(&refunds, Call::Refund, &asked.sender);
            holds(
                REFUNDED_AT_MOST_ONCE_AFTER_A_DEBIT,
                refunded <= debited.min(1) && as_asked,
                || said(format!("refunded {refunded} times after {debited} debits")),
            )?;
            let arrived = credited + landed;
            let moves = || {
                said(format!(
                    "debited {debited}, credited {credited}, landed {landed}, refunded {refunded}"
                ))
            };
            let twice = arrived > 0 && refunded > 0;
            holds(
                NEVER_PAID_TWICE,
                !twice || stored.closed_without_the_bank,
                moves,
            )?;
            holds(
                PAID_TWICE_IS_NAMED,
                !stored.paid_after_refund
                    || (stored.closed_without_the_bank
                        && arrived > 0
                        && ["REFUNDING", "REFUNDED"].contains(&stored.status.as_str())),
                || {
                    said(format!(
                        "named as refunded but paid after credited {credited}, landed {landed}, refunded {refunded}"
                    ))
                },
            )?;
            if twice {
                paid_twice += asked.amount;
            }
            let confirmed = confirmed.contains(&of(&stored.id, Call::Confirmation));
            match stored.status.as_str() {
                "COMPLETED" => holds(
                    STATUS_MATCHES_THE_MONEY,
                    (debited, arrived, refunded) == (1, 1, 0) && (asked.to_a_member || confirmed),
                    || format!("{}, confirmed in the ledger {confirmed}", moves()),
                )?,
                "REFUNDED" => holds(
                    STATUS_MATCHES_THE_MONEY,
                    (debited, arrived, refunded) == (1, 0, 1)
                        || ((debited, arrived, refunded) == (1, 1, 1)
                            && stored.closed_without_the_bank),
                    moves,
                )?,
                "FAILED" => holds(
                    STATUS_MATCHES_THE_MONEY,
                    (debited, arrived, refunded) == (0, 0, 0),
                    moves,
                )?,
                _ => holds(
                    ENDS_OR_IS_LISTED,
                    !stored.has_no_sweep_left() || listed.contains(&stored.id),
                    || said(format!("{} sweeps and not listed", stored.attempts)),
                )?,
            }
            if debited == 1 && arrived + refunded == 0 {
                in_transit += asked.amount;
            }
            for answer in &asked.answers {
                let stays = match answer {
                    Answer::Ended(ended) => *ended == stored.status,
                    Answer::NotConfirmed | Answer::Lost => true,
                    Answer::Other(_) => false,
                };
                holds(AN_ANSWER_STAYS, stays, || {
                    said(format!("answered {:?}", asked.answers))
                })?;
            }
        }

        let total = |moves: &[Move]| moves.iter().map(|moved| moved.amount).sum::<i64>();
        let (debited, credited, landed, refunded) = (
            total(&debits),
            total(&credits),
            total(&landings),
            total(&refunds),
        );
        holds(
            MONEY_IS_CONSERVED,
            debited + paid_twice == credited + landed + refunded + in_transit
                && self.opening - wallets + paid_twice == landed + in_transit,
            || {
                format!(
                    "{debited} left the senders, {credited} reached receivers, {landed} landed at \
                     the bank, {refunded} was refunded, {paid_twice} went out twice and \
                     {in_transit} is in transit, while the wallets opened with {} and hold {wallets}",
                    self.opening
                )
            },
        )
    }

    async fn holds_once_settled(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let stored = stack.stored().await;
        let listed = stack.listed_for_review().await;
        let (landings, refunds) = stack
            .others
            .with(|books| (books.landings.clone(), books.refunds.clone()));
        for stored in &stored {
            let paid = landings
                .iter()
                .any(|moved| moved.id == of(&stored.id, Call::Transfer));
            let refunded = refunds
                .iter()
                .any(|moved| moved.id == of(&stored.id, Call::Refund));
            holds(
                PAID_TWICE_IS_NAMED,
                (paid && refunded) == stored.paid_after_refund,
                || format!("{stored:?} landed {paid} and refunded {refunded}"),
            )?;
        }
        for asked in &self.asked {
            let reached = stored
                .iter()
                .find(|stored| stored.request_id == asked.request_id);
            holds(
                ENDS_OR_IS_LISTED,
                reached.is_some_and(|stored| stored.ended() || listed.contains(&stored.id)),
                || format!("{} reached {reached:?}", asked.request_id),
            )?;
            holds(
                AN_ANSWER_STAYS,
                asked
                    .answers
                    .iter()
                    .any(|answer| matches!(answer, Answer::Ended(_)))
                    || reached.is_some_and(|stored| listed.contains(&stored.id)),
                || {
                    format!(
                        "{} was repeated while every service answered and was answered {:?}",
                        asked.request_id, asked.answers
                    )
                },
            )?;
        }
        Ok(())
    }
}

fn of(remittance_id: &str, call: Call) -> String {
    format!("remittance-{remittance_id}{}", call.request_id_ends_with())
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
fn any_order_of_requests_repeats_crashes_sweeps_and_lost_or_refused_answers_keeps_the_money_right()
{
    let config = config();
    let again = format!(
        "PROPTEST_RNG_SEED={} PROPTEST_CASES={} cargo test -p remittance-service --test orders_of_events any_order",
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

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_by_hand_of_a_remittance_whose_money_arrived_is_refused_and_the_remittance_completes()
 {
    let stack = Stack::start().await;
    let drawn = Drawn {
        opening: vec![1000, 0, 0],
        remittances: 1,
    };
    let gives_up_and_is_refunded_by_hand = |to: To, lost: Event| {
        [
            lost,
            Event::Remit {
                sender: 0,
                to,
                amount: 400,
                copies: 1,
                dies_at: None,
            },
            Event::SweepsRunOut,
            Event::RefundByHand {
                remittance: 0,
                dies_at: None,
            },
        ]
    };
    for (to, lost, answers_again) in [
        (
            To::BankAccount,
            Event::BankAnswers(Answering::LosesTheAnswer),
            Event::BankAnswers(Answering::Acts),
        ),
        (
            To::Member {
                places_after_the_sender: 1,
            },
            Event::MoneyServiceAnswers {
                call: Call::Credit,
                answering: Answering::LosesTheAnswer,
            },
            Event::MoneyServiceAnswers {
                call: Call::Credit,
                answering: Answering::Acts,
            },
        ),
    ] {
        let mut events = gives_up_and_is_refunded_by_hand(to, lost).to_vec();
        if let Err(paid_twice) = stack.runs(&drawn, &events, None).await {
            panic!("{paid_twice}");
        }
        let (sender, refunds) = stack
            .others
            .with(|books| (books.wallets[&member(0)], books.refunds.len()));
        assert_eq!((sender, refunds), (600, 0));

        events.insert(3, answers_again);
        if let Err(paid_twice) = stack.runs(&drawn, &events, None).await {
            panic!("{paid_twice}");
        }
        let completed_by_the_refusal: Vec<String> = stack
            .stored()
            .await
            .into_iter()
            .map(|stored| stored.status)
            .collect();
        assert_eq!(completed_by_the_refusal, ["COMPLETED"]);
        assert_eq!(stack.others.with(|books| books.refunds.len()), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_that_comes_after_the_remittance_completed_does_not_refund_it() {
    let stack = Stack::start().await;
    for (to, call) in [
        (
            To::Member {
                places_after_the_sender: 1,
            },
            Call::Credit,
        ),
        (To::BankAccount, Call::Transfer),
    ] {
        stack.starts_empty(&[1000, 0, 0]).await;
        let mut run = Run::on(&stack, &[1000, 0, 0]);
        let remittance = run.asks_new(0, to, 400);
        stack
            .others
            .holds_the_next(call, Held::AfterTheOtherSideActs);
        let late = run.starts(remittance, Runner::TheRequest).await;
        timeout(A_CASE_ENDS_WITHIN, stack.others.holds_a_call())
            .await
            .unwrap();

        run.asks(remittance, 1, None).await;
        stack.others.with(|books| books.denies_once = Some(call));
        stack.others.lets_go();
        let late = late.await.unwrap();

        let completed = Answer::Ended("COMPLETED".to_owned());
        assert_eq!(
            run.asked[remittance].answers,
            std::slice::from_ref(&completed)
        );
        assert_eq!(late, Some(completed), "{call:?}");
        assert_eq!(stack.others.with(|books| books.denies_once), None);
        if let Err(moved) = run.holds_after_every_event().await {
            panic!("{moved}\n{}", stack.conditions().await);
        }
        assert_eq!(stack.others.with(|books| books.refunds.len()), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_a_person_closed_without_the_bank_that_the_bank_then_pays_is_the_only_money_that_goes_out_twice()
 {
    let stack = Stack::start().await;
    let drawn = Drawn {
        opening: vec![1000, 0, 0],
        remittances: 2,
    };
    let remit = |amount| Event::Remit {
        sender: 0,
        to: To::BankAccount,
        amount,
        copies: 1,
        dies_at: None,
    };
    let close = |remittance| Event::CloseByHand {
        remittance,
        dies_at: None,
    };
    for the_bank_pays in [false, true] {
        let mut events = vec![
            Event::BankAnswers(Answering::DoesNotAnswer),
            Event::InquiriesAnswer(Inquiring::StillProcessing),
            remit(400),
            remit(250),
            Event::Sweep { dies_at: None },
            Event::CancelsAnswered(false),
            close(0),
            Event::CancelsAnswered(true),
            close(1),
        ];
        if the_bank_pays {
            events.push(Event::BankPaysWhatAPersonClosed);
        }

        if let Err(broken) = stack.runs(&drawn, &events, None).await {
            panic!("{broken}");
        }

        let named: Vec<(String, bool, bool)> = stack
            .stored()
            .await
            .into_iter()
            .map(|stored| {
                (
                    stored.status,
                    stored.closed_without_the_bank,
                    stored.paid_after_refund,
                )
            })
            .collect();
        let (sender, landed) = stack.others.with(|books| {
            (
                books.wallets[&member(0)],
                books.landings.iter().map(|moved| moved.amount).sum::<i64>(),
            )
        });
        assert_eq!(
            named,
            [
                ("REFUNDED".to_owned(), true, the_bank_pays),
                ("REFUNDED".to_owned(), false, false),
            ]
        );
        assert_eq!(sender, 1000);
        assert_eq!(landed, if the_bank_pays { 400 } else { 0 });
        assert_eq!(
            stack.listed_for_review().await.len(),
            usize::from(the_bank_pays)
        );
    }
}
