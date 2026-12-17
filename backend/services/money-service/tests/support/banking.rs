use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::http_client::Url;
use serde_json::{Value, json};
use tokio::{sync::watch, time::sleep};

use super::{serve, url};

pub const LONGER_THAN_A_REQUEST: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Charge {
    #[default]
    Confirmed,
    Refused,
    Unconfirmed,
    Rejected,
    Unanswered,
    Silent,
    RefusedButMoved,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Inquiry {
    #[default]
    StillProcessing,
    Applied,
    Refused,
    RefusedButMoved,
    Unanswered,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Refund {
    #[default]
    Finished,
    Unconfirmed,
    Refused,
    Unanswered,
    Silent,
}

#[derive(Default)]
struct World {
    without_account: HashSet<String>,
    lookup_failing: HashSet<String>,
    lookup_silent: HashSet<String>,
    account_refused: bool,
    account_check_unanswered: bool,
    account_check_silent: bool,
    charge: Charge,
    inquiry: Inquiry,
    inquiries: Vec<String>,
    refunds: VecDeque<Refund>,
    refund: Refund,
    account_lookups: usize,
    account_checks: usize,
    charges: Vec<String>,
    amounts: HashMap<String, Value>,
    rollbacks: Vec<String>,
    unanswered_rollbacks: usize,
}

#[derive(Clone)]
pub struct Banking {
    world: Arc<Mutex<World>>,
    held: watch::Sender<bool>,
    lookups_held: watch::Sender<bool>,
    lookups_waiting: watch::Sender<usize>,
    rollbacks_held: watch::Sender<bool>,
    rollbacks_waiting: watch::Sender<usize>,
}

impl Default for Banking {
    fn default() -> Self {
        Self {
            world: Arc::default(),
            held: watch::Sender::new(false),
            lookups_held: watch::Sender::new(false),
            lookups_waiting: watch::Sender::new(0),
            rollbacks_held: watch::Sender::new(false),
            rollbacks_waiting: watch::Sender::new(0),
        }
    }
}

pub fn account_of(member: &str) -> String {
    format!("1002-{member}")
}

impl Banking {
    pub async fn start(&self) -> Url {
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

    fn with<T>(&self, change: impl FnOnce(&mut World) -> T) -> T {
        change(&mut self.world.lock().unwrap())
    }

    pub fn without_account(&self, member: &str) {
        self.with(|world| world.without_account.insert(member.to_owned()));
    }

    pub fn lookup_failing(&self, member: &str, failing: bool) {
        self.with(|world| toggle(&mut world.lookup_failing, member, failing));
    }

    pub fn lookup_silent(&self, member: &str, silent: bool) {
        self.with(|world| toggle(&mut world.lookup_silent, member, silent));
    }

    pub fn refuse_accounts(&self, refused: bool) {
        self.with(|world| world.account_refused = refused);
    }

    pub fn account_check_unanswered(&self) {
        self.with(|world| world.account_check_unanswered = true);
    }

    pub fn account_check_silent(&self) {
        self.with(|world| world.account_check_silent = true);
    }

    pub fn charge(&self, charge: Charge) {
        self.with(|world| world.charge = charge);
    }

    pub fn inquiry(&self, inquiry: Inquiry) {
        self.with(|world| world.inquiry = inquiry);
    }

    pub fn inquiries_of(&self, id: &str) -> usize {
        let asked = format!("recharge-{id}");
        self.with(|world| {
            world
                .inquiries
                .iter()
                .filter(|inquired| **inquired == asked)
                .count()
        })
    }

    pub fn hold_charges(&self) {
        self.held.send_replace(true);
    }

    pub fn release_charges(&self) {
        self.held.send_replace(false);
    }

    pub fn charged_amount(&self, id: &str, amount: i64) {
        self.with(|world| {
            world
                .amounts
                .insert(format!("recharge-{id}"), amount.into())
        });
    }

    pub fn hold_rollbacks(&self) {
        self.rollbacks_held.send_replace(true);
    }

    pub fn release_rollbacks(&self) {
        self.rollbacks_held.send_replace(false);
    }

    pub async fn rollbacks_waiting(&self, waiting: usize) {
        let mut arrived = self.rollbacks_waiting.subscribe();
        arrived
            .wait_for(|arrived| *arrived >= waiting)
            .await
            .unwrap();
    }

    pub fn hold_account_lookups(&self) {
        self.lookups_held.send_replace(true);
    }

    pub fn release_account_lookups(&self) {
        self.lookups_held.send_replace(false);
    }

    pub async fn account_lookups_wait(&self, lookups: usize) {
        let _ = self
            .lookups_waiting
            .subscribe()
            .wait_for(|waiting| *waiting >= lookups)
            .await;
    }

    pub fn refunds(&self, first: &[Refund], then: Refund) {
        self.with(|world| {
            world.refunds = first.iter().copied().collect();
            world.refund = then;
        });
    }

    pub fn account_lookups(&self) -> usize {
        self.with(|world| world.account_lookups)
    }

    pub fn account_checks(&self) -> usize {
        self.with(|world| world.account_checks)
    }

    pub fn charges(&self) -> usize {
        self.with(|world| world.charges.len())
    }

    pub fn charges_of(&self, id: &str) -> usize {
        self.with(|world| {
            world
                .charges
                .iter()
                .filter(|charged| *charged == id)
                .count()
        })
    }

    pub fn rollbacks_of(&self, id: &str) -> usize {
        self.with(|world| world.rollbacks.iter().filter(|sent| *sent == id).count())
    }

    pub fn rollbacks(&self) -> usize {
        self.with(|world| world.rollbacks.len())
    }

    pub fn unanswered_rollbacks(&self) -> usize {
        self.with(|world| world.unanswered_rollbacks)
    }
}

fn toggle(members: &mut HashSet<String>, member: &str, on: bool) {
    if on {
        members.insert(member.to_owned());
    } else {
        members.remove(member);
    }
}

fn unavailable() -> Response {
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

async fn account(State(banking): State<Banking>, Path(member): Path<String>) -> Response {
    let (missing, failing, silent) = banking.with(|world| {
        world.account_lookups += 1;
        (
            world.without_account.contains(&member),
            world.lookup_failing.contains(&member),
            world.lookup_silent.contains(&member),
        )
    });
    if silent {
        sleep(LONGER_THAN_A_REQUEST).await;
    }
    let mut held = banking.lookups_held.subscribe();
    if *held.borrow() {
        banking.lookups_waiting.send_modify(|waiting| *waiting += 1);
        let _ = held.wait_for(|held| !*held).await;
    }
    if failing {
        return unavailable();
    }
    if missing {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(json!({
        "registeredBankAccountId": "1",
        "membershipId": member,
        "bankName": "jay-bank",
        "bankAccountNumber": account_of(&member),
        "linkedStatusIsValid": true,
        "aggregateIdentifier": "account-aggregate",
    }))
    .into_response()
}

async fn info(State(banking): State<Banking>, Json(request): Json<Value>) -> Response {
    let (unanswered, silent, refused) = banking.with(|world| {
        (
            world.account_check_unanswered,
            world.account_check_silent,
            world.account_refused,
        )
    });
    if unanswered {
        return unavailable();
    }
    banking.with(|world| world.account_checks += 1);
    if silent {
        sleep(LONGER_THAN_A_REQUEST).await;
    }
    Json(json!({
        "bankName": request["bankName"],
        "bankAccountNumber": request["bankAccountNumber"],
        "valid": !refused,
    }))
    .into_response()
}

async fn charge(State(banking): State<Banking>, Json(request): Json<Value>) -> Response {
    let id = request["rechargeRequestId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut held = banking.held.subscribe();
    let charge = banking.with(|world| world.charge);
    if charge == Charge::Unanswered {
        return unavailable();
    }
    banking.with(|world| {
        world.charges.push(id.clone());
        world
            .amounts
            .insert(format!("recharge-{id}"), request["moneyAmount"].clone());
    });
    let _ = held.wait_for(|held| !*held).await;
    let status = match banking.with(|world| world.charge) {
        Charge::Confirmed => 0,
        Charge::Refused => 1,
        Charge::Unconfirmed => 2,
        Charge::Rejected => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "REQUEST_ID_REUSED", "message": "reused" })),
            )
                .into_response();
        }
        Charge::Unanswered => return unavailable(),
        Charge::Silent => {
            sleep(LONGER_THAN_A_REQUEST).await;
            0
        }
        Charge::RefusedButMoved => {
            return Json(json!({
                "rechargeRequestId": id,
                "toBankName": "jaypay",
                "toBankAccountNumber": "0000",
                "moneyAmount": request["moneyAmount"],
                "status": 0,
                "bankDecision": "REFUSED",
                "moneyMoved": true,
                "refusalCode": "BANK_ERROR",
                "refusalMessage": "refused",
            }))
            .into_response();
        }
    };
    Json(json!({
        "rechargeRequestId": id,
        "toBankName": "jaypay",
        "toBankAccountNumber": "0000",
        "moneyAmount": request["moneyAmount"],
        "status": status,
    }))
    .into_response()
}

async fn inquire(State(banking): State<Banking>, Json(request): Json<Value>) -> Response {
    let id = request["requestId"].as_str().unwrap_or_default().to_owned();
    let (inquiry, amount) = banking.with(|world| {
        world.inquiries.push(id.clone());
        (world.inquiry, world.amounts.get(&id).cloned())
    });
    let (outcome, decision, moved) = match inquiry {
        Inquiry::Unanswered => return unavailable(),
        Inquiry::StillProcessing => ("STILL_PROCESSING", Value::Null, Value::Null),
        Inquiry::Applied => ("APPLIED", json!("ACCEPTED"), json!(true)),
        Inquiry::Refused => ("REFUSED", json!("REFUSED"), json!(false)),
        Inquiry::RefusedButMoved => ("REFUSED_BUT_MOVED", json!("REFUSED"), json!(true)),
    };
    Json(json!({
        "requestId": id,
        "outcome": outcome,
        "moneyAmount": amount,
        "bankDecision": decision,
        "moneyMoved": moved,
    }))
    .into_response()
}

async fn roll_back(State(banking): State<Banking>, Json(request): Json<Value>) -> Response {
    let id = request["rechargeRequestId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let refund = banking.with(|world| world.refunds.pop_front().unwrap_or(world.refund));
    if refund == Refund::Unanswered {
        banking.with(|world| world.unanswered_rollbacks += 1);
        return unavailable();
    }
    banking.with(|world| world.rollbacks.push(id.clone()));
    let mut held = banking.rollbacks_held.subscribe();
    if *held.borrow() {
        banking
            .rollbacks_waiting
            .send_modify(|waiting| *waiting += 1);
        let _ = held.wait_for(|held| !*held).await;
    }
    let outcome = match refund {
        Refund::Finished => "FINISHED",
        Refund::Unconfirmed => "UNCONFIRMED",
        Refund::Refused => "REFUSED",
        Refund::Unanswered => unreachable!("answered above"),
        Refund::Silent => {
            sleep(LONGER_THAN_A_REQUEST).await;
            "FINISHED"
        }
    };
    Json(json!({ "rechargeRequestId": id, "outcome": outcome })).into_response()
}
