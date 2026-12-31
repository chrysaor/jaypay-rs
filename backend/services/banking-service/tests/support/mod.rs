#![allow(dead_code)]

pub mod backup;
pub mod clock;
pub mod identity;
pub mod payout_sender;

use sqlx::migrate::Migrator;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::Write,
    net::SocketAddr,
    ops::RangeInclusive,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use banking_service::{
    adapter::{bank::PretendBank, persistence::migrations, web},
    application::{Bank, BankAnswer, SendTiming},
    domain::{
        AccountCheck, BankDecision, BankLookup, BankTransfer, BusinessNumber, Refusal, RefusalCode,
    },
    failpoints::FailPointRegistry,
};
use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    database::{Database, Pool},
    http_client::Url,
    metrics::Metrics,
    server::App,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{
    net::TcpListener,
    sync::watch,
    time::{Instant, sleep},
};
use uuid::Uuid;

const ATTEMPT: Duration = Duration::from_secs(2);
pub const POSTGRES: &str = "postgres";
pub const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:35e905948140421ac0f2eb620a4c387d3d9de12d20e6654f14917dbd2851e0df";
const SERVER_LISTENS: &str = "listening on IPv4 address";
pub const TEST_TIMEOUT: Duration = Duration::from_secs(1);
pub const TEST_PORTS: RangeInclusive<u16> = 61000..=65535;
pub const COMPANY_BANK_NAME: &str = "jaypay-company";
pub const COMPANY_BANK_ACCOUNT_NUMBER: &str = "123-333-9999";

pub const CALLER: &str = "money-service";

pub fn business_zone() -> BusinessZone {
    BusinessZone::named("Asia/Tokyo").unwrap()
}

pub fn named_client() -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "x-jaypay-service",
        reqwest::header::HeaderValue::from_static(CALLER),
    );
    reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .unwrap()
}

pub struct Postgres {
    pub container: ContainerAsync<GenericImage>,
    pub url: String,
}

impl Postgres {
    pub async fn start() -> Self {
        let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
            .with_wait_for(WaitFor::message_on_stderr(SERVER_LISTENS))
            .with_mapped_port(free_port(), 5432.tcp())
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_env_var("POSTGRES_USER", "jaypay")
            .with_env_var("POSTGRES_DB", "banking")
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let url = format!("postgres://jaypay@127.0.0.1:{port}/banking");
        answers(&url).await;
        Self { container, url }
    }

    pub async fn database(&self) -> Database {
        Database::connect(&self.url, None, &Metrics::default())
            .await
            .unwrap()
    }

    pub async fn database_that_waits_for_locks(&self) -> Database {
        Database::connect_sized(
            &self.url,
            None,
            &Metrics::default(),
            Duration::from_secs(30),
            Pool {
                lock_wait: Duration::from_secs(9),
                ..Pool::default()
            },
        )
        .await
        .unwrap()
    }

    pub fn migrations(&self) -> Migrator {
        migrations()
    }
}

async fn answers(url: &str) {
    let mut last = None;
    for _ in 0..120 {
        match tokio::time::timeout(ATTEMPT, PgConnection::connect(url))
            .await
            .unwrap_or_else(|_| Err(sqlx::Error::Io(std::io::ErrorKind::TimedOut.into())))
        {
            Ok(connection) => {
                connection.close().await.unwrap();
                return;
            }
            Err(failure) => last = Some(failure),
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("PostgreSQL at {url} did not answer: {last:?}");
}

pub async fn listener() -> TcpListener {
    for _ in 0..1000 {
        let offset =
            Uuid::new_v4().as_u128() % u128::from(TEST_PORTS.end() - TEST_PORTS.start() + 1);
        let port = TEST_PORTS.start() + u16::try_from(offset).unwrap();
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            return listener;
        }
    }
    panic!("no free port in {TEST_PORTS:?}");
}

pub async fn serve(router: Router) -> SocketAddr {
    let listener = listener().await;
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

pub fn url(address: SocketAddr) -> Url {
    Url::parse(&format!("http://{address}")).unwrap()
}

pub fn generated(length: usize) -> String {
    let mut text = String::new();
    while text.len() < length {
        text.push_str(&Uuid::new_v4().simple().to_string());
    }
    text.truncate(length);
    text
}

pub fn new_request_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn new_transfer_id() -> String {
    format!("remittance-{}-transfer", Uuid::new_v4())
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub body: String,
    pub delay: Duration,
}

impl Reply {
    pub fn with(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            delay: Duration::ZERO,
        }
    }

    pub fn member(valid: bool) -> Self {
        Self::with(
            200,
            json!({ "membershipId": "1", "valid": valid }).to_string(),
        )
    }

    pub fn late(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Notices {
    #[default]
    Taken,
    TakenWithoutAnAnswer,
    TakenThenUnreadable,
    Slow,
    Late,
    Refused,
    UnknownAsIn0_22_0,
}

#[derive(Clone)]
pub struct Members {
    replies: Arc<Mutex<HashMap<String, Reply>>>,
    asked: Arc<Mutex<Vec<String>>>,
    notices: Arc<Mutex<Notices>>,
    told: Arc<Mutex<Vec<String>>>,
}

impl Members {
    pub fn new() -> Self {
        Self {
            replies: Arc::default(),
            asked: Arc::default(),
            notices: Arc::default(),
            told: Arc::default(),
        }
    }

    pub async fn start(&self) -> Url {
        url(serve(
            Router::new()
                .route("/memberships/{id}", get(member))
                .route(
                    "/memberships/{id}/confirmed-bank-account",
                    put(confirmed_bank_account),
                )
                .with_state(self.clone()),
        )
        .await)
    }

    pub fn notices(&self, notices: Notices) {
        *self.notices.lock().unwrap() = notices;
    }

    pub fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }

    pub fn is_valid(&self, membership_id: &str) -> bool {
        self.replies
            .lock()
            .unwrap()
            .get(membership_id)
            .is_some_and(|reply| reply.body == Reply::member(true).body)
    }

    pub fn answer(&self, membership_id: &str, reply: Reply) {
        self.replies
            .lock()
            .unwrap()
            .insert(membership_id.to_owned(), reply);
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

async fn member(State(members): State<Members>, Path(id): Path<String>) -> Response {
    members.asked.lock().unwrap().push(id.clone());
    let reply = members
        .replies
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .unwrap_or_else(|| Reply::with(404, ""));
    sleep(reply.delay).await;
    (
        StatusCode::from_u16(reply.status).unwrap(),
        [("content-type", "application/json")],
        reply.body,
    )
        .into_response()
}

async fn confirmed_bank_account(
    State(members): State<Members>,
    Path(id): Path<String>,
) -> Response {
    let notices = *members.notices.lock().unwrap();
    if notices == Notices::UnknownAsIn0_22_0 {
        return StatusCode::NOT_FOUND.into_response();
    }
    members.told.lock().unwrap().push(id.clone());
    if notices == Notices::Refused {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if notices == Notices::Slow {
        sleep(TEST_TIMEOUT / 2).await;
    }
    if notices == Notices::Late {
        sleep(TEST_TIMEOUT * 3).await;
    }
    let known = {
        let mut replies = members.replies.lock().unwrap();
        let known = replies.get(&id).is_some_and(|reply| reply.status == 200);
        if known && notices == Notices::TakenThenUnreadable {
            replies.insert(id.clone(), Reply::with(500, "{}"));
        } else if known {
            replies.insert(id.clone(), Reply::member(true));
        }
        known
    };
    match (known, notices) {
        (false, _) => StatusCode::NOT_FOUND.into_response(),
        (true, Notices::TakenWithoutAnAnswer) => StatusCode::BAD_GATEWAY.into_response(),
        (true, _) => axum::Json(json!({ "membershipId": id, "valid": true })).into_response(),
    }
}

#[derive(Default)]
struct BankScript {
    silenced: HashSet<String>,
    unchecked: HashSet<String>,
    refused: HashMap<String, RefusalCode>,
    lost: HashSet<String>,
    kept: HashMap<String, BankLookup>,
    inquiries: HashMap<String, Option<BankLookup>>,
    inquired: HashMap<String, usize>,
    asked: HashMap<String, usize>,
    reached: HashMap<String, usize>,
    left: HashMap<String, usize>,
    delivered: Vec<BankTransfer>,
    cancels: HashMap<String, usize>,
    ignores_cancels: bool,
    after_the_inquiry: HashMap<String, BankTransfer>,
    delay: Duration,
}

#[derive(Clone, Default)]
pub struct RecordingBank(Arc<Mutex<BankScript>>, Arc<watch::Sender<bool>>);

struct Visit {
    script: Arc<Mutex<BankScript>>,
    request_id: String,
    answered: bool,
}

impl Visit {
    fn of(script: &Arc<Mutex<BankScript>>, request_id: &str) -> Self {
        *script
            .lock()
            .unwrap()
            .reached
            .entry(request_id.to_owned())
            .or_default() += 1;
        Self {
            script: script.clone(),
            request_id: request_id.to_owned(),
            answered: false,
        }
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        if !self.answered {
            *self
                .script
                .lock()
                .unwrap()
                .left
                .entry(self.request_id.clone())
                .or_default() += 1;
        }
    }
}

impl RecordingBank {
    pub fn silence(&self, bank_account_number: &str) {
        self.0
            .lock()
            .unwrap()
            .silenced
            .insert(bank_account_number.to_owned());
    }

    pub fn leave_checks_unanswered(&self, bank_account_number: &str) {
        self.0
            .lock()
            .unwrap()
            .unchecked
            .insert(bank_account_number.to_owned());
    }

    pub fn refuse(&self, bank_account_number: &str) {
        self.refuse_as(bank_account_number, RefusalCode::Other);
    }

    pub fn refuse_as(&self, bank_account_number: &str, code: RefusalCode) {
        self.0
            .lock()
            .unwrap()
            .refused
            .insert(bank_account_number.to_owned(), code);
    }

    pub fn lose_answers(&self, bank_account_number: &str) {
        self.0
            .lock()
            .unwrap()
            .lost
            .insert(bank_account_number.to_owned());
    }

    pub fn answers_inquiry(&self, request_id: &str, lookup: Option<BankLookup>) {
        self.0
            .lock()
            .unwrap()
            .inquiries
            .insert(request_id.to_owned(), lookup);
    }

    pub fn inquired(&self, request_id: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .inquired
            .get(request_id)
            .copied()
            .unwrap_or_default()
    }

    pub fn reset(&self) {
        let mut script = self.0.lock().unwrap();
        script.silenced.clear();
        script.unchecked.clear();
        script.refused.clear();
        script.lost.clear();
        script.ignores_cancels = false;
    }

    pub fn lands_after_the_inquiry(&self, transfer: BankTransfer) {
        self.0
            .lock()
            .unwrap()
            .after_the_inquiry
            .insert(transfer.request_id.clone(), transfer);
    }

    pub fn ignore_cancels(&self) {
        self.0.lock().unwrap().ignores_cancels = true;
    }

    pub fn cancels(&self, request_id: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .cancels
            .get(request_id)
            .copied()
            .unwrap_or_default()
    }

    async fn cancel_if_it_can(&self, request_id: &str) -> Option<BankLookup> {
        *self
            .0
            .lock()
            .unwrap()
            .cancels
            .entry(request_id.to_owned())
            .or_default() += 1;
        let mut held = self.1.subscribe();
        held.wait_for(|held| !*held).await.unwrap();
        let mut script = self.0.lock().unwrap();
        if script.ignores_cancels {
            return None;
        }
        let now = script
            .inquiries
            .get(request_id)
            .cloned()
            .flatten()
            .or_else(|| script.kept.get(request_id).cloned());
        match now {
            Some(
                settled @ (BankLookup::Received {
                    money_moved: true, ..
                }
                | BankLookup::Received {
                    decision: BankDecision::Refused(_),
                    ..
                }),
            ) => Some(settled),
            _ => {
                script.inquiries.remove(request_id);
                script
                    .kept
                    .insert(request_id.to_owned(), BankLookup::Cancelled);
                Some(BankLookup::Cancelled)
            }
        }
    }

    pub fn slow_down(&self, delay: Duration) {
        self.0.lock().unwrap().delay = delay;
    }

    pub fn hold(&self) {
        self.1.send_replace(true);
    }

    pub fn let_go(&self) {
        self.1.send_replace(false);
    }

    pub fn asked(&self, request_id: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .asked
            .get(request_id)
            .copied()
            .unwrap_or_default()
    }

    pub fn reached(&self, request_id: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .reached
            .get(request_id)
            .copied()
            .unwrap_or_default()
    }

    pub fn left(&self, request_id: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .left
            .get(request_id)
            .copied()
            .unwrap_or_default()
    }

    async fn answer(&self, transfer: &BankTransfer) -> BankAnswer {
        let mut held = self.1.subscribe();
        held.wait_for(|held| !*held).await.unwrap();
        let delay = self.0.lock().unwrap().delay;
        sleep(delay).await;
        let pretended = PretendBank::decides(transfer);
        let mut script = self.0.lock().unwrap();
        *script.asked.entry(transfer.request_id.clone()).or_default() += 1;
        if script.kept.get(&transfer.request_id) == Some(&BankLookup::Cancelled) {
            return BankAnswer::Refused(refused_as(RefusalCode::Other));
        }
        let accounts = [
            &transfer.from_bank_account_number,
            &transfer.to_bank_account_number,
        ];
        let names = |listed: &HashSet<String>| {
            accounts
                .into_iter()
                .flatten()
                .any(|number| listed.contains(number))
        };
        if names(&script.silenced) {
            return BankAnswer::NoAnswer;
        }
        let refusal = accounts
            .into_iter()
            .flatten()
            .find_map(|number| script.refused.get(number))
            .map(|code| refused_as(*code))
            .or(match pretended {
                BankAnswer::Refused(refusal) => Some(refusal),
                _ => None,
            });
        let (answer, kept) = match refusal {
            Some(refusal) => (
                BankAnswer::Refused(refusal.clone()),
                BankLookup::Received {
                    decision: BankDecision::Refused(refusal),
                    money_moved: false,
                },
            ),
            None => {
                script.delivered.push(transfer.clone());
                (
                    BankAnswer::Accepted,
                    BankLookup::Received {
                        decision: BankDecision::Accepted,
                        money_moved: true,
                    },
                )
            }
        };
        script.kept.insert(transfer.request_id.clone(), kept);
        if names(&script.lost) {
            return BankAnswer::NoAnswer;
        }
        answer
    }

    async fn look_up(&self, request_id: &str) -> Option<BankLookup> {
        *self
            .0
            .lock()
            .unwrap()
            .inquired
            .entry(request_id.to_owned())
            .or_default() += 1;
        let mut held = self.1.subscribe();
        held.wait_for(|held| !*held).await.unwrap();
        let delay = self.0.lock().unwrap().delay;
        sleep(delay).await;
        let mut script = self.0.lock().unwrap();
        if let Some(scripted) = script.inquiries.get(request_id) {
            return scripted.clone();
        }
        let found = script
            .kept
            .get(request_id)
            .cloned()
            .unwrap_or(BankLookup::NeverReceived);
        if let Some(late) = script.after_the_inquiry.remove(request_id) {
            script.delivered.push(late);
            script.kept.insert(
                request_id.to_owned(),
                BankLookup::Received {
                    decision: BankDecision::Accepted,
                    money_moved: true,
                },
            );
        }
        Some(found)
    }

    pub fn sent(&self, request_id: &str) -> usize {
        self.delivered()
            .iter()
            .filter(|transfer| transfer.request_id == request_id)
            .count()
    }

    pub fn delivered(&self) -> Vec<BankTransfer> {
        self.0.lock().unwrap().delivered.clone()
    }
}

impl Bank for RecordingBank {
    fn check_account(
        &self,
        _bank_name: &str,
        bank_account_number: &str,
        holder: Option<&BusinessNumber>,
    ) -> AccountCheck {
        if self
            .0
            .lock()
            .unwrap()
            .unchecked
            .contains(bank_account_number)
        {
            AccountCheck::NoAnswer
        } else {
            PretendBank::checks(bank_account_number, holder)
        }
    }

    async fn send(&self, transfer: &BankTransfer) -> BankAnswer {
        let mut visit = Visit::of(&self.0, &transfer.request_id);
        let answer = self.answer(transfer).await;
        visit.answered = true;
        answer
    }

    async fn inquire(&self, request_id: &str) -> Option<BankLookup> {
        self.look_up(request_id).await
    }

    async fn cancel(&self, request_id: &str) -> Option<BankLookup> {
        self.cancel_if_it_can(request_id).await
    }
}

pub fn refused_as(code: RefusalCode) -> Refusal {
    Refusal {
        code,
        message: format!("The test bank refused it as {}", code.name()),
    }
}

pub fn refused_but_moved(code: RefusalCode) -> BankLookup {
    BankLookup::Received {
        decision: BankDecision::Refused(refused_as(code)),
        money_moved: true,
    }
}

pub fn landed() -> BankLookup {
    BankLookup::Received {
        decision: BankDecision::Accepted,
        money_moved: true,
    }
}

pub fn still_processing() -> BankLookup {
    BankLookup::Received {
        decision: BankDecision::Accepted,
        money_moved: false,
    }
}

struct Caller {
    left: Arc<AtomicUsize>,
    answered: bool,
}

impl Drop for Caller {
    fn drop(&mut self) {
        if !self.answered {
            self.left.fetch_add(1, Ordering::SeqCst);
        }
    }
}

async fn counting_the_callers_that_left(
    State(left): State<Arc<AtomicUsize>>,
    request: Request,
    next: Next,
) -> Response {
    let mut caller = Caller {
        left,
        answered: false,
    };
    let response = next.run(request).await;
    caller.answered = true;
    response
}

pub const TRANSFER: &str = "/banking/firmbanking/request";
const PROOF: &str = "/remittance/transfer-proof";

#[derive(Clone)]
pub struct Remittance {
    pub proofs: Url,
    approved: Arc<Mutex<HashMap<String, Value>>>,
    approves_what_is_sent: Arc<AtomicBool>,
}

#[derive(Clone)]
struct Sender {
    remittance: Remittance,
    transfers: String,
    token: axum::http::HeaderValue,
    client: reqwest::Client,
}

impl Remittance {
    pub async fn start() -> Self {
        let approved = Arc::<Mutex<HashMap<String, Value>>>::default();
        let kept = approved.clone();
        let proves = move |axum::Json(asked): axum::Json<Value>| async move {
            let proof = asked["remittanceId"]
                .as_str()
                .and_then(|id| kept.lock().unwrap().get(id).cloned());
            match proof {
                Some(proof) => axum::Json(proof).into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        };
        Self {
            proofs: url(serve(Router::new().route(PROOF, axum::routing::post(proves))).await),
            approved,
            approves_what_is_sent: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn approved(&self) -> usize {
        self.approved.lock().unwrap().len()
    }

    pub fn approve(&self, request_id: &str, bank: &str, account: &str, amount: i64) {
        let id = remittance_of(request_id).unwrap();
        self.approved.lock().unwrap().insert(
            id.to_owned(),
            json!({
                "remittanceId": id, "requestId": request_id, "destinationBank": bank,
                "destinationAccount": account, "amount": amount
            }),
        );
    }

    pub fn approve_nothing_more(&self) {
        self.approves_what_is_sent.store(false, Ordering::SeqCst);
    }

    fn approves(&self, transfer: &Value) {
        if !self.approves_what_is_sent.load(Ordering::SeqCst) {
            return;
        }
        let terms = (
            transfer["requestId"].as_str(),
            transfer["toBankName"].as_str(),
            transfer["toBankAccountNumber"].as_str(),
            transfer["moneyAmount"].as_i64(),
        );
        let (Some(request_id), Some(bank), Some(account), Some(amount)) = terms else {
            return;
        };
        let Some(id) = remittance_of(request_id) else {
            return;
        };
        self.approved
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_insert_with(|| {
                json!({
                    "remittanceId": id, "requestId": request_id, "destinationBank": bank,
                    "destinationAccount": account, "amount": amount
                })
            });
    }

    pub async fn routes<B: Bank + 'static>(
        &self,
        banking: Arc<web::Banking<B>>,
        database: &Database,
    ) -> Router {
        let (verifier, token, _) = identity::callers().await;
        let metrics = Metrics::default();
        let proven = Guard::proven(banking_service::NAME, &metrics, verifier);
        let app = App::with_database(web::routes(banking.clone()), metrics, database.clone());
        let transfers = serve(guard(app.service, proven)).await;
        let sender = Sender {
            remittance: self.clone(),
            transfers: format!("http://{transfers}{TRANSFER}"),
            token,
            client: reqwest::Client::new(),
        };
        web::routes(banking).layer(middleware::from_fn_with_state(sender, sent_by_remittance))
    }
}

fn remittance_of(request_id: &str) -> Option<&str> {
    request_id
        .strip_prefix("remittance-")
        .and_then(|id| id.strip_suffix("-transfer"))
}

pub async fn admit(database: &Database, request_id: &str, bank: &str, account: &str, amount: &str) {
    sqlx::query(
        "WITH approved AS (INSERT INTO approved_remittance (remittance_id, source_bank, \
         source_account, destination_bank, destination_account, amount) \
         VALUES ($1::text::uuid, $2, $3, $4, $5, $6::text::bigint) RETURNING request_id) \
         INSERT INTO admitted_remittance (request_id) SELECT request_id FROM approved",
    )
    .bind(remittance_of(request_id).unwrap())
    .bind(COMPANY_BANK_NAME)
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(bank)
    .bind(account)
    .bind(amount)
    .execute(database.pool())
    .await
    .unwrap();
}

async fn sent_by_remittance(
    State(sender): State<Sender>,
    request: Request,
    next: Next,
) -> Response {
    if request.uri().path() != TRANSFER {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    if let Ok(transfer) = serde_json::from_slice::<Value>(&body) {
        sender.remittance.approves(&transfer);
    }
    let mut headers = parts.headers;
    for hop in ["host", "content-length", "x-jaypay-service"] {
        headers.remove(hop);
    }
    headers.insert("x-jaypay-service", identity::REMITTANCE.parse().unwrap());
    headers.insert(TOKEN_HEADER, sender.token.clone());
    let answer = sender
        .client
        .post(&sender.transfers)
        .headers(headers)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = answer.status();
    let kind = answer.headers().get("content-type").cloned();
    let body = answer.bytes().await.unwrap();
    let mut response = (status, body).into_response();
    match kind {
        Some(kind) => response.headers_mut().insert("content-type", kind),
        None => response.headers_mut().remove("content-type"),
    };
    response
}

pub struct Banking {
    pub service: String,
    pub unproven: String,
    pub remittance: Remittance,
    pub inside: Arc<web::Banking<RecordingBank>>,
    pub management: String,
    pub database: Database,
    pub members: Members,
    pub membership: Url,
    pub bank: RecordingBank,
    pub postgres: Postgres,
    pub failpoints: Arc<FailPointRegistry>,
    pub statements: Arc<web::Reconciliation<PretendBank>>,
    callers_left: Arc<AtomicUsize>,
    client: reqwest::Client,
}

impl Banking {
    pub async fn start() -> Self {
        Self::start_on(Postgres::start().await).await
    }

    pub async fn start_on(postgres: Postgres) -> Self {
        let members = Members::new();
        let membership = members.start().await;
        Self::start_with(postgres, members, membership).await
    }

    pub async fn start_with(postgres: Postgres, members: Members, membership: Url) -> Self {
        Self::start_sending(postgres, members, membership, SendTiming::default()).await
    }

    pub async fn start_timed(timing: SendTiming) -> Self {
        let members = Members::new();
        let membership = members.start().await;
        Self::start_sending(Postgres::start().await, members, membership, timing).await
    }

    async fn start_sending(
        postgres: Postgres,
        members: Members,
        membership: Url,
        timing: SendTiming,
    ) -> Self {
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        let bank = RecordingBank::default();
        let failpoints = Arc::<FailPointRegistry>::default();
        let remittance = Remittance::start().await;
        let banking = Arc::new(
            banking_service::banking(
                database.clone(),
                membership.clone(),
                bank.clone(),
                metrics.clone(),
                TEST_TIMEOUT,
                remittance.proofs.clone(),
            )
            .unwrap()
            .with_timing(timing)
            .with_failpoints(failpoints.clone()),
        );
        let inside = banking.clone();
        let unproven = format!(
            "http://{}",
            serve(guard(
                web::routes(banking.clone()),
                Guard::declared(banking_service::NAME, &metrics)
            ))
            .await
        );
        let statements = Arc::new(banking_service::reconciliation(
            database.clone(),
            PretendBank::new(database.clone(), crate::support::business_zone()),
            business_zone(),
            time::Time::MIDNIGHT,
            banking_service::STATEMENT_RECHECK_DAYS_UNSET,
            &metrics,
        ));
        let callers_left = Arc::<AtomicUsize>::default();
        let notices = banking_service::account_notices(
            &database,
            membership.clone(),
            metrics.clone(),
            TEST_TIMEOUT,
            banking_service::ACCOUNT_NOTICES,
        )
        .unwrap();
        let app = App::with_database(
            remittance
                .routes(banking, &database)
                .await
                .merge(web::statement_routes(statements.clone()))
                .merge(banking_service::job_routes(&database, notices))
                .layer(middleware::from_fn_with_state(
                    callers_left.clone(),
                    counting_the_callers_that_left,
                )),
            metrics,
            database.clone(),
        );
        Self {
            service: format!("http://{}", serve(app.service).await),
            unproven,
            remittance,
            inside,
            management: format!("http://{}", serve(app.management).await),
            database,
            members,
            membership,
            bank,
            postgres,
            failpoints,
            statements,
            callers_left,
            client: named_client(),
        }
    }

    pub fn callers_left(&self) -> usize {
        self.callers_left.load(Ordering::SeqCst)
    }

    pub async fn gives_up_on(&self, path: &str, body: String, patience: Duration) {
        let failure = reqwest::Client::new()
            .post(format!("{}{path}", self.service))
            .header("content-type", "application/json")
            .timeout(patience)
            .body(body)
            .send()
            .await
            .expect_err("the caller got an answer before it gave up");
        assert!(failure.is_timeout(), "{failure}");
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub async fn send(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let mut copy = request.try_clone();
        let mut answer = self.send_once(request).await;
        for _ in 0..SENT_AGAIN_WHILE_BUSY {
            if !told_to_send_again(&answer) {
                break;
            }
            let Some(request) = copy else { break };
            copy = request.try_clone();
            answer = self.send_once(request).await;
        }
        answer
    }

    pub async fn send_once(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.client.get(format!("{}{path}", self.service)))
            .await
    }

    pub async fn get_as(&self, path: &str, member: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .get(format!("{}{path}", self.service))
                .header("x-jaypay-customer-site", "true")
                .header("x-jaypay-member-id", member),
        )
        .await
    }

    pub async fn seen_change(&self, member: &str) -> Value {
        self.get(&format!("/banking/account/{member}")).await.1["changeId"].clone()
    }

    pub async fn replace(&self, member: &str, bank_account_number: &str) -> (StatusCode, Value) {
        let seen = self.seen_change(member).await;
        self.post_json(
            "/banking/account/register",
            &replacement(member, bank_account_number, &seen),
        )
        .await
    }

    pub async fn post_json(&self, path: &str, body: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .post(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn post_as(&self, path: &str, body: &str, member: &str) -> (StatusCode, Value) {
        self.send(
            self.client
                .post(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .header("x-jaypay-customer-site", "true")
                .header("x-jaypay-member-id", member)
                .body(body.to_owned()),
        )
        .await
    }

    pub async fn transfer(
        &self,
        request_id: &str,
        to_account: &str,
        amount: &str,
    ) -> (StatusCode, Value) {
        self.post_json(TRANSFER, &transfer_body(request_id, to_account, amount))
            .await
    }

    pub async fn charge(
        &self,
        recharge_request_id: &str,
        from_account: &str,
        amount: i64,
    ) -> (StatusCode, Value) {
        self.post_json(
            "/banking/firmbanking/recharge",
            &json!({
                "rechargeRequestId": recharge_request_id,
                "fromBankName": "Woori bank",
                "fromBankAccountNumber": from_account,
                "moneyAmount": amount,
            })
            .to_string(),
        )
        .await
    }

    pub async fn inquire(&self, request_id: &str) -> (StatusCode, Value) {
        self.post_json(
            "/banking/firmbanking/inquire",
            &json!({ "requestId": request_id }).to_string(),
        )
        .await
    }

    pub async fn answer_of_the_bank(&self, request_id: &str) -> Option<String> {
        sqlx::query_scalar(
            "SELECT concat_ws(' ', status, coalesce(bank_decision, '-'), coalesce(money_moved::text, '-'), \
             coalesce(failure_reason, '-'), coalesce(refusal_code, '-'), coalesce(inquiry_answer, '-'), \
             (inquired_at IS NOT NULL)::text) FROM bank_transfer WHERE request_id = $1",
        )
        .bind(request_id)
        .fetch_optional(self.database.pool())
        .await
        .unwrap()
    }

    pub async fn refusal_message_of(&self, request_id: &str) -> Option<String> {
        sqlx::query_scalar("SELECT refusal_message FROM bank_transfer WHERE request_id = $1")
            .bind(request_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn metrics(&self) -> String {
        self.client
            .get(format!("{}/metrics", self.management))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    }

    pub async fn roll_back(&self, recharge_request_id: &str) -> (StatusCode, Value) {
        self.post_json(
            "/banking/firmbanking/recharge/rollback",
            &json!({ "rechargeRequestId": recharge_request_id }).to_string(),
        )
        .await
    }

    pub async fn rows(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar(sql)
            .fetch_all(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn leases_end(&self) {
        sqlx::query("UPDATE bank_transfer SET sending_until = now() - interval '1 minute' WHERE sending_until IS NOT NULL")
            .execute(self.database.pool())
            .await
            .unwrap();
    }

    pub async fn sending(&self, request_id: &str) -> Option<bool> {
        sqlx::query_scalar("SELECT sending_until > now() FROM bank_transfer WHERE request_id = $1")
            .bind(request_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn asks_of(&self, request_id: &str) -> Option<(i32, bool)> {
        sqlx::query_as("SELECT asks, asked_at IS NOT NULL FROM bank_transfer WHERE request_id = $1")
            .bind(request_id)
            .fetch_optional(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn status_of(&self, request_id: &str) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM bank_transfer WHERE request_id = $1")
            .bind(request_id)
            .fetch_optional(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn stores(&self, request_id: &str, status: &str) {
        let gives_up_at = Instant::now() + Duration::from_secs(20);
        while self.status_of(request_id).await.as_deref() != Some(status) {
            assert!(
                Instant::now() < gives_up_at,
                "{request_id} never became {status}"
            );
            sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn transfer_past_the_route(
        &self,
        request_id: &str,
        account: &str,
        amount: i64,
    ) -> bool {
        let transfer = banking_service::company_account().send(
            request_id,
            Some("KB bank".to_owned()),
            Some(account.to_owned()),
            amount,
        );
        self.inside.transfer(&transfer).await.is_ok()
    }

    pub async fn transfer_row(&self, request_id: &str) -> Option<String> {
        sqlx::query_scalar(
            "SELECT concat_ws(' ', status, coalesce(from_bank_name, '-'), coalesce(from_bank_account_number, '-'), \
             coalesce(to_bank_name, '-'), coalesce(to_bank_account_number, '-'), amount::text) \
             FROM bank_transfer WHERE request_id = $1",
        )
        .bind(request_id)
        .fetch_optional(self.database.pool())
        .await
        .unwrap()
    }
}

pub async fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let gives_up_at = Instant::now() + Duration::from_secs(20);
    while !holds() {
        assert!(Instant::now() < gives_up_at, "never happened: {what}");
        sleep(Duration::from_millis(10)).await;
    }
}

pub fn transfer_body(request_id: &str, to_account: &str, amount: &str) -> String {
    format!(
        r#"{{"requestId": "{request_id}", "toBankName": "KB bank", "toBankAccountNumber": "{to_account}", "moneyAmount": {amount}}}"#
    )
}

pub fn registration(membership_id: &str, bank_account_number: &str) -> String {
    json!({
        "membershipId": membership_id,
        "bankName": "KB bank",
        "bankAccountNumber": bank_account_number,
    })
    .to_string()
}

pub fn replacement(membership_id: &str, bank_account_number: &str, seen: &Value) -> String {
    json!({
        "membershipId": membership_id,
        "bankName": "KB bank",
        "bankAccountNumber": bank_account_number,
        "expectedChangeId": seen,
    })
    .to_string()
}

pub fn company_sends(
    request_id: &str,
    to_bank_name: &str,
    to_account: &str,
    amount: i64,
) -> BankTransfer {
    BankTransfer {
        request_id: request_id.to_owned(),
        from_bank_name: Some(COMPANY_BANK_NAME.to_owned()),
        from_bank_account_number: Some(COMPANY_BANK_ACCOUNT_NUMBER.to_owned()),
        to_bank_name: Some(to_bank_name.to_owned()),
        to_bank_account_number: Some(to_account.to_owned()),
        amount,
    }
}

pub fn company_receives(
    request_id: &str,
    from_bank_name: &str,
    from_account: &str,
    amount: i64,
) -> BankTransfer {
    BankTransfer {
        request_id: request_id.to_owned(),
        from_bank_name: Some(from_bank_name.to_owned()),
        from_bank_account_number: Some(from_account.to_owned()),
        to_bank_name: Some(COMPANY_BANK_NAME.to_owned()),
        to_bank_account_number: Some(COMPANY_BANK_ACCOUNT_NUMBER.to_owned()),
        amount,
    }
}

pub fn assert_default_error(body: &Value, status: u16, error: &str, path: &str) {
    assert_eq!(body["status"], status, "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
}

pub fn assert_refused(body: &Value, error: &str, message: &str) {
    assert_eq!(body, &json!({ "error": error, "message": message }));
}

#[derive(Clone, Default)]
pub struct Captured(pub Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

thread_local! {
    static CAPTURING: RefCell<Option<Captured>> = const { RefCell::new(None) };
}

static ONE_SUBSCRIBER: Once = Once::new();

struct WriterOfThisThread;

impl Write for WriterOfThisThread {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        CAPTURING.with(|capturing| {
            if let Some(output) = capturing.borrow_mut().as_mut() {
                output.write_all(bytes)?;
            }
            Ok(bytes.len())
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub async fn logged<F: Future>(work: F) -> (F::Output, Captured) {
    ONE_SUBSCRIBER.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_writer(|| WriterOfThisThread)
                .finish(),
        )
        .unwrap();
    });
    let output = Captured::default();
    CAPTURING.with(|capturing| capturing.replace(Some(output.clone())));
    let result = work.await;
    CAPTURING.with(|capturing| capturing.take());
    (result, output)
}

pub fn free_port() -> u16 {
    static PICKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let turn = PICKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let offset = std::process::id().wrapping_mul(7919).wrapping_add(turn) % PORTS;
        let port = FIRST_PORT + u16::try_from(offset).unwrap();
        if ["127.0.0.1", "0.0.0.0"]
            .iter()
            .all(|host| std::net::TcpListener::bind((*host, port)).is_ok())
        {
            return port;
        }
    }
}

const FIRST_PORT: u16 = 20000;
const PORTS: u32 = 12768;

const SENT_AGAIN_WHILE_BUSY: usize = 200;

fn told_to_send_again(answer: &(StatusCode, Value)) -> bool {
    answer.0 == StatusCode::SERVICE_UNAVAILABLE && answer.1["error"] == "RECORD_BUSY"
}
