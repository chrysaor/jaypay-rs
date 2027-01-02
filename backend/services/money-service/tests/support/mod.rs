#![allow(dead_code)]

pub mod as_0_22_0;
pub mod bank_statement;
#[path = "../../../banking-service/tests/support/clock.rs"]
pub mod clock;
pub mod ended_process;
pub mod identity;
pub mod kafka;
pub mod ledger;
pub mod old_top_ups;
pub mod payouts;
#[path = "../../../banking-service/tests/support/remittance.rs"]
pub mod remittance;
pub mod request_ids;

use clock::Clock;
use sqlx::migrate::Migrator;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::Write,
    net::SocketAddr,
    ops::RangeInclusive,
    sync::{Arc, Mutex, Once},
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    approval::Tiers,
    approval_book::Approvals,
    database::{Database, Pool, START_WAIT},
    flow::FlowEvents,
    http_client::Url,
    metrics::Metrics,
    server::App,
};
use money_service::application::{AskedReads, ReconciliationTiming};
use money_service::{
    Reconciliations, Settings,
    adapter::{
        approvals::MoneyCarry,
        persistence::migrations,
        schema::{bootstrap, migrate},
    },
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{AccessMode, ExecCommand, IntoContainerPort, Mount, WaitFor},
    runners::AsyncRunner,
};
use time::{Date, Time};
use tokio::{net::TcpListener, sync::Barrier, time::sleep};
use uuid::Uuid;

const ATTEMPT: Duration = Duration::from_secs(2);
pub const POSTGRES: &str = "postgres";
pub const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:35e905948140421ac0f2eb620a4c387d3d9de12d20e6654f14917dbd2851e0df";
const SERVER_LISTENS: &str = "listening on IPv4 address";
pub const TEST_TIMEOUT: Duration = Duration::from_secs(1);
const LONGER_THAN_A_REQUEST: Duration = Duration::from_millis(2500);
pub const TEST_PORTS: RangeInclusive<u16> = 61000..=65535;
pub const RECONCILE_EVERY: Duration = Duration::from_millis(200);
pub const RECONCILIATION_TIMING: ReconciliationTiming = ReconciliationTiming {
    every: RECONCILE_EVERY,
    scheduled_budget: Duration::from_secs(5),
    on_demand_budget: Duration::from_secs(5),
    abandoned_after: Duration::from_secs(1),
    asked: ASKED_AT_ONCE,
};
pub const ASKED_AT_ONCE: AskedReads = AskedReads {
    spacing: Duration::ZERO,
    ..money_service::ASKED_RECONCILIATIONS
};
pub const NOWHERE: &str = "http://127.0.0.1:9";
pub const APPROVAL_WAITS_AT_MOST: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub fn business_zone() -> BusinessZone {
    BusinessZone::named("Asia/Tokyo").unwrap()
}

pub fn owner_tiers() -> Tiers {
    Tiers::new(100_000, 1_000_000, 1_000_000).unwrap()
}

#[derive(Clone)]
pub struct Postgres {
    pub container: Arc<ContainerAsync<GenericImage>>,
    pub url: String,
    pub owner_url: String,
    port: u16,
}

impl Postgres {
    pub async fn start() -> Self {
        Self::start_with_settings(&[]).await
    }

    pub async fn start_with_prepared_transactions() -> Self {
        Self::start_with_settings(&["-c", "max_prepared_transactions=4"]).await
    }

    pub async fn start_with_statements_timed() -> Self {
        let postgres = Self::start_with_settings(&[
            "-c",
            "shared_preload_libraries=pg_stat_statements",
            "-c",
            "pg_stat_statements.track=all",
        ])
        .await;
        sqlx::raw_sql("CREATE EXTENSION pg_stat_statements")
            .execute(postgres.owner().await.pool())
            .await
            .unwrap();
        postgres
    }

    pub async fn start_unmigrated() -> Self {
        let postgres = Self::bare(&[]).await;
        postgres.roles_made().await;
        postgres
    }

    pub async fn start_without_roles() -> Self {
        Self::bare(&[]).await
    }

    pub async fn start_used_before_the_handover() -> Self {
        Self::start_used_before_the_handover_with(&[]).await
    }

    pub async fn start_used_before_the_handover_with(settings: &[&str]) -> Self {
        let postgres = Self::bare(settings).await;
        postgres.roles_made().await;
        bootstrap(&postgres.owner().await).await.unwrap();
        let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
        sqlx::raw_sql(AS_THE_OWNER_OF_MONEY)
            .execute(&mut owner)
            .await
            .unwrap();
        migrations()
            .run_to(THE_RELEASE_BEFORE, &mut owner)
            .await
            .unwrap();
        sqlx::raw_sql(USED_BY_THE_RELEASE_BEFORE)
            .execute(&mut owner)
            .await
            .unwrap();
        owner.close().await.unwrap();
        migrate(&postgres.signed_in_as(MIGRATOR).await)
            .await
            .unwrap();
        postgres
    }

    async fn start_with_settings(settings: &[&str]) -> Self {
        let postgres = Self::bare(settings).await;
        postgres.roles_made().await;
        bootstrap(&postgres.owner().await).await.unwrap();
        migrate(&postgres.signed_in_as(MIGRATOR).await)
            .await
            .unwrap();
        postgres
    }

    async fn bare(settings: &[&str]) -> Self {
        let mut command = vec!["postgres"];
        command.extend_from_slice(settings);
        let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
            .with_wait_for(WaitFor::message_on_stderr(SERVER_LISTENS))
            .with_cmd(command)
            .with_mapped_port(free_port(), 5432.tcp())
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_env_var("POSTGRES_USER", ADMINISTRATOR)
            .with_mount(
                Mount::bind_mount(of_the_stack("initdb.d"), "/docker-entrypoint-initdb.d")
                    .with_access_mode(AccessMode::ReadOnly),
            )
            .with_mount(
                Mount::bind_mount(
                    of_the_stack("create-databases.sh"),
                    "/usr/local/bin/create-databases.sh",
                )
                .with_access_mode(AccessMode::ReadOnly),
            )
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let postgres = Self {
            container: Arc::new(container),
            url: role_url(port, SERVICE),
            owner_url: role_url(port, ADMINISTRATOR),
            port,
        };
        answers(&postgres.owner_url).await;
        postgres
    }

    async fn roles_made(&self) {
        let mut run = self
            .container
            .exec(
                ExecCommand::new(["sh", "/usr/local/bin/create-databases.sh"]).with_env_vars([
                    ("SETTLEMENT_COPY_PASSWORD", generated(24)),
                    ("WALLET_DATABASE_PASSWORD", generated(24)),
                    ("MONEY_DATABASE_PASSWORD", generated(24)),
                    ("MONEY_MIGRATOR_PASSWORD", generated(24)),
                ]),
            )
            .await
            .unwrap();
        let said = String::from_utf8(run.stderr_to_vec().await.unwrap()).unwrap();
        assert_eq!(run.exit_code().await.unwrap(), Some(0), "{said}");
    }

    pub async fn copied_by_a_dump_into(&self, name: &str) -> String {
        let copy = format!(
            "createdb -U {ADMINISTRATOR} {name} && pg_dump -U {ADMINISTRATOR} money \
             | psql -q -v ON_ERROR_STOP=1 -U {ADMINISTRATOR} -d {name}"
        );
        let mut run = self
            .container
            .exec(ExecCommand::new(["sh", "-c", copy.as_str()]))
            .await
            .unwrap();
        let said = String::from_utf8(run.stderr_to_vec().await.unwrap()).unwrap();
        assert_eq!(run.exit_code().await.unwrap(), Some(0), "{said}");
        format!("postgres://{ADMINISTRATOR}@127.0.0.1:{}/{name}", self.port)
    }

    pub fn url_of(&self, role: &str) -> String {
        role_url(self.port, role)
    }

    pub async fn signed_in_as(&self, role: &str) -> Database {
        Database::connect(&self.url_of(role), None, &Metrics::default())
            .await
            .unwrap()
    }

    pub async fn banking_database(&self) -> Database {
        self.banking_database_with(Pool::default()).await
    }

    pub async fn banking_database_with(&self, pool: Pool) -> Database {
        let (server, _) = self.owner_url.rsplit_once('/').unwrap();
        let database = Database::connect_sized(
            &format!("{server}/banking"),
            None,
            &Metrics::default(),
            START_WAIT,
            pool,
        )
        .await
        .unwrap();
        database
            .migrate(banking_service::adapter::persistence::migrations())
            .await
            .unwrap();
        database
    }

    pub async fn database(&self) -> Database {
        self.signed_in_as(SERVICE).await
    }

    pub async fn owner(&self) -> Database {
        self.signed_in_as(ADMINISTRATOR).await
    }

    pub async fn handed_to_the_owner(&self) {
        bootstrap(&self.owner().await).await.unwrap();
    }

    pub async fn migrator(&self) -> Database {
        self.signed_in_as(MIGRATOR).await
    }

    pub fn migrations(&self) -> Migrator {
        migrations()
    }
}

const AS_THE_OWNER_OF_MONEY: &str = "SET ROLE money_owner";
const THE_RELEASE_BEFORE: i64 = 69;
const USED_BY_THE_RELEASE_BEFORE: &str = "\
INSERT INTO ledger_reconciliation_run \
  (reason, algorithm_version, instance, outcome, result, started_at, deadline_at, ended_at, failure) \
VALUES ('ON_DEMAND', 3, 'of the release before', 'FAILED', 'INCOMPLETE', \
  now() - interval '2 hours', now() - interval '1 hour', now() - interval '1 hour', \
  'The release before ran it')";
pub const ADMINISTRATOR: &str = "jaypay";
pub const SERVICE: &str = "money_service";
pub const MIGRATOR: &str = "money_migrator";

fn role_url(port: u16, role: &str) -> String {
    format!("postgres://{role}@127.0.0.1:{port}/money")
}

pub fn of_the_stack(path: &str) -> String {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../infra/docker/postgres")
        .join(path)
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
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

async fn settings_of_a_ledger_alone() -> Settings {
    Settings {
        business_zone: business_zone(),
        membership: Members::default().start().await,
        banking: Url::parse(NOWHERE).unwrap(),
        request_timeout: TEST_TIMEOUT,
        tiers: owner_tiers(),
        approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
        holds_open: true,
        compares_bank_balances: true,
        failpoints: Arc::default(),
    }
}

pub async fn ledger_on(database: Database) -> Arc<money_service::Money> {
    let (flow, _) = FlowEvents::waiting_on(&Metrics::default());
    let settings = settings_of_a_ledger_alone().await;
    Arc::new(money_service::money(database, &settings, flow, Metrics::default()).unwrap())
}

pub async fn ledger_service_on(database: Database) -> Router {
    let metrics = Metrics::default();
    let settings = settings_of_a_ledger_alone().await;
    let (flow, _) = FlowEvents::waiting_on(&metrics);
    let money =
        Arc::new(money_service::money(database.clone(), &settings, flow, metrics.clone()).unwrap());
    let approvals = money_service::approvals(money.clone(), &settings, &metrics);
    App::with_database(
        money_service::router(money, approvals, &settings),
        metrics,
        database,
    )
    .service
}

pub const THE_OLD_PAYOUT_TABLES_ARE_DROPPED: &str = "DROP TABLE payout_evidence_hold, payout_cancellation, \
     payout_return, payout_movement, payout_reservation, payout_budget_limit";

pub fn sealed_draft(batch: &str, merchant: i64, day: &str, amount: i64, payments: i64) -> String {
    format!(
        "INSERT INTO payout_batch_draft (batch_id, merchant_id, currency, payout_day, day_ends_at, account_id, \
           incarnation, through_order, of_payments, of_amount, passed_order, payments, amount, sealed_at) \
         SELECT '{batch}', {merchant}, 'KRW', '{day}', '{day}'::date + 1, 9, incarnation, 1, {payments}, {amount}, \
           1, {payments}, {amount}, now() FROM payout_control"
    )
}

pub fn asked<T: std::str::FromStr>(name: &str, otherwise: T) -> T {
    std::env::var(name).map_or(otherwise, |asked| {
        asked
            .parse()
            .unwrap_or_else(|_| panic!("{name} is {asked}"))
    })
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

pub fn new_member() -> String {
    (Uuid::new_v4().as_u128() % 900_000_000_000 + 100_000_000_000).to_string()
}

#[derive(Clone, Default)]
pub struct Members {
    invalid: Arc<Mutex<HashSet<String>>>,
    unanswered: Arc<Mutex<HashSet<String>>>,
    silent: Arc<Mutex<HashSet<String>>>,
    asked: Arc<Mutex<HashMap<String, usize>>>,
    traceparents: Arc<Mutex<Vec<String>>>,
}

impl Members {
    pub async fn start(&self) -> Url {
        url(serve(
            Router::new()
                .route("/memberships/{id}", get(member))
                .with_state(self.clone()),
        )
        .await)
    }

    pub fn invalid(&self, membership_id: &str) {
        self.invalid
            .lock()
            .unwrap()
            .insert(membership_id.to_owned());
    }

    pub fn unanswered(&self, membership_id: &str) {
        self.unanswered
            .lock()
            .unwrap()
            .insert(membership_id.to_owned());
    }

    pub fn silent(&self, membership_id: &str) {
        self.silent.lock().unwrap().insert(membership_id.to_owned());
    }

    pub fn recover(&self, membership_id: &str) {
        self.invalid.lock().unwrap().remove(membership_id);
        self.unanswered.lock().unwrap().remove(membership_id);
        self.silent.lock().unwrap().remove(membership_id);
    }

    pub fn traceparents(&self) -> Vec<String> {
        self.traceparents.lock().unwrap().clone()
    }

    pub fn asked(&self, membership_id: &str) -> usize {
        self.asked
            .lock()
            .unwrap()
            .get(membership_id)
            .copied()
            .unwrap_or_default()
    }
}

async fn member(
    State(members): State<Members>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    *members.asked.lock().unwrap().entry(id.clone()).or_default() += 1;
    if let Some(traceparent) = headers
        .get("traceparent")
        .and_then(|value| value.to_str().ok())
    {
        members
            .traceparents
            .lock()
            .unwrap()
            .push(traceparent.to_owned());
    }
    if members.unanswered.lock().unwrap().contains(&id) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if members.silent.lock().unwrap().contains(&id) {
        sleep(LONGER_THAN_A_REQUEST).await;
    }
    let valid = !members.invalid.lock().unwrap().contains(&id);
    (
        StatusCode::OK,
        [("content-type", "application/json")],
        json!({
            "membershipId": id,
            "name": "Member",
            "address": "Seocho",
            "valid": valid,
            "corp": false,
        })
        .to_string(),
    )
        .into_response()
}

const HELD_THROUGH_SAMPLES: usize = 20;

pub struct Money {
    pub service: String,
    pub management: String,
    pub database: Database,
    pub owner: Database,
    pub members: Members,
    pub postgres: Postgres,
    pub settings: Settings,
    pub approvals: Arc<Approvals<MoneyCarry>>,
    pub reconciliations: Arc<Reconciliations>,
    pub reconciling: tokio::task::AbortHandle,
    pub(super) ledger: Arc<money_service::Money>,
    client: reqwest::Client,
    payment_service: tokio::sync::OnceCell<payouts::Proven>,
    _warnings: WarningsOnFailure,
}

pub struct WarningsOnFailure(usize);

impl Default for WarningsOnFailure {
    fn default() -> Self {
        Self(warnings_so_far())
    }
}

impl Drop for WarningsOnFailure {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let warned = WARNINGS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let since = warned.get(self.0..).unwrap_or_default();
            eprintln!(
                "--- {} warnings and errors logged since this test started, with those of tests running beside it ---",
                since.len()
            );
            for line in since {
                eprint!("{line}");
            }
        }
    }
}

impl Money {
    pub async fn start() -> Self {
        Self::start_on(Postgres::start().await).await
    }

    pub async fn start_used_before_the_handover() -> Self {
        Self::start_on(Postgres::start_used_before_the_handover().await).await
    }

    pub async fn start_at_noon() -> Self {
        let postgres = Postgres::start().await;
        Clock::at_noon(&postgres.owner().await).await;
        Self::start_on(postgres).await
    }

    pub async fn start_in(zone: BusinessZone, day: Date, at: Time) -> (Self, Clock) {
        let postgres = Postgres::start().await;
        let clock = Clock::showing(&postgres.owner().await, zone.clone(), day, at).await;
        let members = Members::default();
        let settings = Settings {
            business_zone: zone,
            membership: members.start().await,
            banking: Url::parse(NOWHERE).unwrap(),
            request_timeout: TEST_TIMEOUT,
            tiers: owner_tiers(),
            approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        (Self::start_wired(postgres, members, settings).await, clock)
    }

    pub async fn start_on(postgres: Postgres) -> Self {
        let members = Members::default();
        let membership = members.start().await;
        Self::start_with(postgres, members, membership).await
    }

    pub async fn start_without_holds() -> Self {
        let members = Members::default();
        let settings = Settings {
            business_zone: crate::support::business_zone(),
            membership: members.start().await,
            banking: Url::parse(NOWHERE).unwrap(),
            request_timeout: TEST_TIMEOUT,
            tiers: owner_tiers(),
            approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
            holds_open: false,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        Self::start_wired(Postgres::start().await, members, settings).await
    }

    pub async fn start_with(postgres: Postgres, members: Members, membership: Url) -> Self {
        let settings = Settings {
            business_zone: crate::support::business_zone(),
            membership,
            banking: Url::parse(NOWHERE).unwrap(),
            request_timeout: TEST_TIMEOUT,
            tiers: owner_tiers(),
            approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        Self::start_wired(postgres, members, settings).await
    }

    pub async fn start_wired(postgres: Postgres, members: Members, settings: Settings) -> Self {
        Self::start_sized(postgres, members, settings, Pool::default(), true).await
    }

    pub async fn start_with_rounds_left_to_the_test(postgres: Postgres) -> Self {
        let members = Members::default();
        let settings = Settings {
            business_zone: crate::support::business_zone(),
            membership: members.start().await,
            banking: Url::parse(NOWHERE).unwrap(),
            request_timeout: TEST_TIMEOUT,
            tiers: owner_tiers(),
            approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        Self::start_sized(postgres, members, settings, Pool::default(), false).await
    }

    pub async fn start_waiting_for_locks_on(postgres: Postgres, lock_wait: Duration) -> Self {
        let members = Members::default();
        let settings = Settings {
            business_zone: crate::support::business_zone(),
            membership: members.start().await,
            banking: Url::parse(NOWHERE).unwrap(),
            request_timeout: TEST_TIMEOUT,
            tiers: owner_tiers(),
            approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let pool = Pool {
            lock_wait,
            ..Pool::default()
        };
        Self::start_sized(postgres, members, settings, pool, true).await
    }

    async fn start_sized(
        postgres: Postgres,
        members: Members,
        settings: Settings,
        pool: Pool,
        reconciles_every_slot: bool,
    ) -> Self {
        let warnings = WarningsOnFailure::default();
        let metrics = Metrics::default();
        let database = Database::connect_sized(&postgres.url, None, &metrics, START_WAIT, pool)
            .await
            .unwrap();
        let owner = postgres.owner().await;
        let (flow, _) = FlowEvents::waiting_on(&metrics);
        let money = Arc::new(
            money_service::money(database.clone(), &settings, flow, metrics.clone()).unwrap(),
        );
        let reconciliations = Arc::new(money_service::reconciliations(
            &database,
            &settings,
            &metrics,
            &format!("test-{}", Uuid::new_v4().simple()),
            money_service::adapter::reconciliation::RECONCILIATION_POOL,
            RECONCILIATION_TIMING,
        ));
        let every_slot = reconciliations.clone();
        let reconciling = tokio::spawn(async move {
            if reconciles_every_slot {
                tokio::join!(
                    money_service::reconcile_every(every_slot.clone()),
                    money_service::recount_reconciliations_every(every_slot, RECONCILE_EVERY),
                );
            }
        })
        .abort_handle();
        let approvals = money_service::approvals(money.clone(), &settings, &metrics);
        let app = App::with_database(
            money_service::router(money.clone(), approvals.clone(), &settings).merge(
                money_service::adapter::web::reconciliation_routes(reconciliations.clone()),
            ),
            metrics,
            database.clone(),
        );
        let money = Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            database,
            owner,
            members,
            postgres,
            settings,
            approvals,
            reconciliations,
            reconciling,
            ledger: money,
            client: reqwest::Client::new(),
            payment_service: tokio::sync::OnceCell::new(),
            _warnings: warnings,
        };
        money.past_its_first_reconciliation().await;
        money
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

    pub async fn change(&self, path: &str, request_id: &str, member: &str, amount: i64) -> Value {
        let (status, body) = self
            .post_json(path, &change_body(request_id, member, &amount.to_string()))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    pub async fn applied(&self, path: &str, request_id: &str, member: &str, amount: i64) {
        let body = self.change(path, request_id, member, amount).await;
        assert_eq!(body["moneyChangingResultStatus"], 1, "{body}");
    }

    pub async fn refund(&self, request_id: &str, refunded_request_id: &str) -> (StatusCode, Value) {
        self.post_json(
            "/money/refund",
            &refund_body(request_id, refunded_request_id),
        )
        .await
    }

    pub async fn pay(
        &self,
        request_id: &str,
        payer: &str,
        merchant: &str,
        price: i64,
        fee: &str,
    ) -> Value {
        let (status, body) = self
            .post_json(
                "/money/decrease",
                &payment_body(request_id, payer, merchant, price, fee),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    pub async fn member_with_balance(&self, balance: i64) -> String {
        let member = new_member();
        let (status, _) = self
            .post_json(
                "/money/create-member-money",
                &json!({ "membershipId": member }).to_string(),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        if balance > 0 {
            self.applied("/money/increase", &new_request_id(), &member, balance)
                .await;
        }
        assert_eq!(self.balance_of(&member).await, balance);
        member
    }

    pub async fn balance_of(&self, member: &str) -> i64 {
        let (status, wallets) = self
            .post_json(
                "/money/member-money",
                &json!({ "targetMembershipIds": [member] }).to_string(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{wallets}");
        wallets[0]["balance"].as_i64().unwrap_or_default()
    }

    async fn past_its_first_reconciliation(&self) {
        let asked = Instant::now();
        while sqlx::query_scalar::<_, bool>(
            "SELECT enforced_since IS NOT NULL AND NOT EXISTS \
               (SELECT 1 FROM ledger_reconciliation_run WHERE outcome <> 'RUNNING') \
             FROM payout_control",
        )
        .fetch_optional(self.owner.pool())
        .await
        .unwrap()
        .unwrap_or(false)
        {
            assert!(
                asked.elapsed() < START_WAIT,
                "money-service enforces its payout control and ended no reconciliation"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub async fn reconciliation(&self) -> Value {
        let (status, body) = self.get("/ledger/reconciliation?freshness=strict").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    pub async fn count(&self, sql: &'static str, bound: &str) -> i64 {
        sqlx::query_scalar(sql)
            .bind(bound)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn transactions_held_while_membership_service_answers<F: Future>(
        &self,
        member: &str,
        request: F,
    ) -> (F::Output, Vec<String>) {
        let asked_before = self.members.asked(member);
        self.members.silent(member);
        let held = async {
            while self.members.asked(member) == asked_before {
                sleep(Duration::from_millis(10)).await;
            }
            let mut held = self.open_transactions().await;
            for _ in 0..HELD_THROUGH_SAMPLES {
                if held.is_empty() {
                    break;
                }
                sleep(Duration::from_millis(100)).await;
                let still = self.open_transactions().await;
                held.retain(|transaction| still.contains(transaction));
            }
            held.into_iter().map(|(_, _, query)| query).collect()
        };
        let answered = tokio::join!(request, held);
        self.members.recover(member);
        answered
    }

    async fn open_transactions(&self) -> Vec<(i32, String, String)> {
        sqlx::query_as(
            "SELECT pid, xact_start::text, query FROM pg_stat_activity \
             WHERE datname = current_database() AND state = 'idle in transaction'",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    pub async fn execute(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self.owner.pool())
            .await
            .unwrap();
    }

    pub async fn execute_with(&self, sql: &'static str, id: uuid::Uuid, seconds_ago: f64) {
        sqlx::query(sql)
            .bind(id)
            .bind(seconds_ago)
            .execute(self.owner.pool())
            .await
            .unwrap();
    }
}

pub fn change_body(request_id: &str, member: &str, amount: &str) -> String {
    format!(r#"{{"requestId":"{request_id}","targetMembershipId":"{member}","amount":{amount}}}"#)
}

pub fn refund_body(request_id: &str, refunded_request_id: &str) -> String {
    json!({ "requestId": request_id, "refundedRequestId": refunded_request_id }).to_string()
}

pub fn payment_body(
    request_id: &str,
    payer: &str,
    merchant: &str,
    price: i64,
    fee: &str,
) -> String {
    format!(
        r#"{{"requestId":"{request_id}","targetMembershipId":"{payer}","amount":{price},"merchantId":"{merchant}","fee":{fee}}}"#
    )
}

pub async fn concurrently<T, F, Fut>(copies: usize, request: F) -> Vec<T>
where
    T: Send + 'static,
    F: Fn() -> Fut,
    Fut: Future<Output = T> + Send + 'static,
{
    let start = Arc::new(Barrier::new(copies));
    let tasks: Vec<_> = (0..copies)
        .map(|_| {
            let (start, request) = (start.clone(), request());
            tokio::spawn(async move {
                start.wait().await;
                request.await
            })
        })
        .collect();
    let mut finished = Vec::with_capacity(copies);
    for task in tasks {
        finished.push(task.await);
    }
    finished
        .into_iter()
        .map(|result| {
            result.unwrap_or_else(|failed| std::panic::resume_unwind(failed.into_panic()))
        })
        .collect()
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

static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Warnings;

impl Write for Warnings {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        WARNINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(String::from_utf8_lossy(bytes).into_owned());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn one_subscriber() {
    use tracing_subscriber::{Layer, filter::LevelFilter, layer::SubscriberExt};
    ONE_SUBSCRIBER.call_once(|| {
        let _ = tracing::subscriber::set_global_default(
            tracing_subscriber::registry()
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_writer(|| WriterOfThisThread)
                        .with_filter(LevelFilter::INFO),
                )
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_ansi(false)
                        .with_writer(|| Warnings)
                        .with_filter(LevelFilter::WARN),
                ),
        );
    });
}

fn warnings_so_far() -> usize {
    one_subscriber();
    WARNINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .len()
}

pub async fn logged<F: Future>(work: F) -> (F::Output, Captured) {
    one_subscriber();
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
