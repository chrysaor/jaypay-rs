#![allow(dead_code)]

pub mod batches;
pub mod beside;
pub mod faults;
pub mod jaypay;
pub mod money;
pub mod old_payouts;
pub mod passes;
pub mod refunds;

use sqlx::migrate::Migrator;
use std::{
    cell::RefCell,
    io::Write,
    net::SocketAddr,
    ops::RangeInclusive,
    sync::{Arc, Mutex, Once},
    thread::LocalKey,
    time::Duration,
};

use axum::{
    Router,
    extract::{Request, State},
    middleware::{Next, from_fn_with_state},
    response::Response,
};
use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    approval::Tiers,
    database::Database,
    flow::{FlowEvents, WaitingSteps},
    http_client::Url,
    metrics::Metrics,
    server::App,
};
use payment_service::{
    AMOUNT_MAX, Neighbours, PaymentApprovals, Payments, PayoutNeighbours, PayoutsRunIn, Policy,
    Settlement,
    adapter::{
        batch_payouts::{BatchPayouts, Pace},
        encryption::Aes,
        ledger_pass::PassTiming,
        metrics::SettlementRuns,
        persistence::migrations,
        reports::ReadModel,
    },
    application::{HeldRun, SettlementRun, StoreFailed},
    application::{PayoutPolicy, SweepPolicy},
    domain::{FeeRate, ReconcileEvery, RefundPolicy, webhook::WebhookPolicy},
};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{net::TcpListener, time::sleep};
use tracing_subscriber::{
    Layer,
    filter::{LevelFilter, Targets},
    layer::SubscriberExt,
};
use uuid::Uuid;

pub use jaypay::JayPay;
use money::Money;

pub struct Unleased;

impl HeldRun for Unleased {
    async fn goes_on(&self) -> Result<bool, StoreFailed> {
        Ok(true)
    }

    fn recorded_payouts(&self, _: usize) {}
}

const ATTEMPT: Duration = Duration::from_secs(2);
pub const POSTGRES: &str = "postgres";
const SERVER_LISTENS: &str = "listening on IPv4 address";
pub const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:35e905948140421ac0f2eb620a4c387d3d9de12d20e6654f14917dbd2851e0df";
pub const CONCURRENT_REQUESTS: usize = 16;
pub const TEST_SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::ZERO,
    attempts: 3,
};

pub fn test_policy() -> Policy {
    Policy {
        fee_rate: FeeRate::new(250).unwrap(),
        sweep: TEST_SWEEP,
        refund: RefundPolicy::default(),
        negative_balance_overdue_after: payment_service::domain::NEGATIVE_BALANCE_OVERDUE_AFTER,
        zone: batches::tokyo(),
        payouts: PayoutPolicy {
            account_lookups: Duration::from_secs(3),
            ..PayoutPolicy::default()
        },
        request_timeout: Duration::from_secs(2),
        webhook: TEST_WEBHOOKS,
        merchant_reconcile_every: ReconcileEvery::of_seconds(3600).unwrap(),
    }
}

pub const TEST_WEBHOOKS: WebhookPolicy = WebhookPolicy {
    attempts: 3,
    first_retry: Duration::from_secs(30),
    longest_retry: Duration::from_secs(3600),
    timeout: Duration::from_secs(1),
    lease: Duration::from_secs(60),
    previous_secret_lasts: Duration::from_secs(3600),
    senders: 4,
    private_addresses_allowed: true,
};

pub fn test_encryption() -> Aes {
    Aes::new(&Uuid::new_v4().simple().to_string()).unwrap()
}

pub const MERCHANT_STAFF: &str = "operator-lee";
pub const TEST_SERVICE: &str = "payment-service-tests";
pub const SETTLEMENT_ROLES: &str = "settlement-manager";
pub const SETTLEMENT_GROUPS: &str = "finance,merchant-operations,risk";

pub fn settlement_manager_client() -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "x-jaypay-staff-roles",
        reqwest::header::HeaderValue::from_static(SETTLEMENT_ROLES),
    );
    headers.insert(
        "x-jaypay-staff-groups",
        reqwest::header::HeaderValue::from_static(SETTLEMENT_GROUPS),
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
        Self::start_in(None).await
    }

    pub async fn start_in(network: Option<(&str, &str)>) -> Self {
        let mut request = GenericImage::new(POSTGRES, POSTGRES_TAG)
            .with_wait_for(WaitFor::message_on_stderr(SERVER_LISTENS))
            .with_mapped_port(free_port(), 5432.tcp())
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_env_var("POSTGRES_USER", "jaypay")
            .with_env_var("POSTGRES_DB", "payment")
            .with_startup_timeout(Duration::from_secs(120));
        if let Some((network, name)) = network {
            request = request.with_network(network).with_container_name(name);
        }
        let container = request.start().await.unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let url = format!("postgres://jaypay@127.0.0.1:{port}/payment");
        answers(&url).await;
        Self { container, url }
    }

    pub async fn database(&self) -> Database {
        Database::connect(&self.url, None, &Metrics::default())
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

pub const TEST_PORTS: RangeInclusive<u16> = 61000..=65535;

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

pub fn owner_tiers() -> Tiers {
    Tiers::new(100_000, 1_000_000, 1_000_000).unwrap()
}

pub const NO_READ_MODEL: &str = "http://127.0.0.1:9";

pub fn staffed_router(
    payments: Arc<Payments>,
    settlement: Arc<Settlement>,
    pool: sqlx::PgPool,
    money: Url,
    metrics: &Metrics,
) -> (Router, Arc<PaymentApprovals>) {
    let read_model = payment_service::read_model(
        metrics,
        Url::parse(NO_READ_MODEL).unwrap(),
        &Uuid::new_v4().simple().to_string(),
    )
    .unwrap();
    staffed_router_reading(payments, settlement, pool, money, metrics, read_model)
}

pub fn staffed_router_reading(
    payments: Arc<Payments>,
    settlement: Arc<Settlement>,
    pool: sqlx::PgPool,
    money: Url,
    metrics: &Metrics,
    read_model: ReadModel,
) -> (Router, Arc<PaymentApprovals>) {
    let approvals =
        payment_service::approvals(pool.clone(), metrics, Duration::from_secs(7 * 24 * 60 * 60));
    let checked = payment_service::ledger_pass(
        pool.clone(),
        money.clone(),
        metrics,
        "payment-service-under-test".to_owned(),
        PassTiming::default(),
    )
    .unwrap();
    let payouts = BatchPayouts::new(
        settlement.clone(),
        pool.clone(),
        BusinessZone::named("Asia/Tokyo").unwrap(),
        "payment-service-under-test".to_owned(),
        Pace::default(),
        SettlementRuns::default(),
    );
    (
        payment_service::router(
            payments,
            settlement,
            AMOUNT_MAX,
            approvals.clone(),
            read_model,
            pool,
            vec![checked.into(), payouts.into()],
        ),
        approvals,
    )
}

const A_PAYOUT_OF_BEFORE_THE_HANDOVER: &str = "\
INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor, closed_at, closed_as) \
VALUES ('BANK_SEND', 0, 'settlement-of-before-the-handover', 'of-before-the-handover', now(), 'RETURNED')";

enum Begins {
    WithTheFirstControlAdopted,
    AfterPayoutsOfBeforeTheHandover,
    AsItsDatabaseIs,
}

pub async fn decided_payouts_before_the_handover(database: &Database) {
    sqlx::raw_sql(A_PAYOUT_OF_BEFORE_THE_HANDOVER)
        .execute(database.pool())
        .await
        .unwrap();
}

pub struct Payment {
    pub service: String,
    pub management: String,
    pub payments: Arc<Payments>,
    pub settlement: Arc<Settlement>,
    pub approvals: Arc<PaymentApprovals>,
    pub gauges: payment_service::SettlementGauges,
    pub payout_runs: SettlementRuns,
    pub database: Database,
    pub jaypay: JayPay,
    pub postgres: Postgres,
    pub money: Option<Arc<Money>>,
    neighbours: Neighbours,
    client: reqwest::Client,
    steps: Mutex<(WaitingSteps, Vec<Value>)>,
}

impl Payment {
    pub async fn dispatch_webhooks(&self) {
        let dispatcher = payment_service::webhook_dispatcher(&self.database);
        loop {
            sqlx::query(
                "UPDATE outlast_outbox SET available_at = now() - interval '1 minute' \
                 WHERE attempts = 0 AND available_at > now() - interval '1 minute'",
            )
            .execute(self.database.pool())
            .await
            .unwrap();
            if dispatcher.run_once().await.unwrap().is_none() {
                return;
            }
        }
    }

    pub async fn start() -> Self {
        Self::start_on(Postgres::start().await).await
    }

    pub async fn start_on(postgres: Postgres) -> Self {
        Self::start_with(postgres, test_policy()).await
    }

    pub async fn start_with(postgres: Postgres, policy: Policy) -> Self {
        let money = Arc::new(Money::beside(&postgres, money::BALANCED).await);
        let jaypay = JayPay::default();
        let routes = money.routes().layer(from_fn_with_state(
            jaypay.clone(),
            payout_control_follows_the_ledger,
        ));
        let url = jaypay.start_beside(routes).await;
        Self::start_among(postgres, policy, jaypay, all_at(url), Some(money)).await
    }

    pub async fn before_the_handover() -> Self {
        let postgres = Postgres::start().await;
        let jaypay = JayPay::default();
        let url = jaypay.start_beside(Router::new()).await;
        Self::start_among(postgres, test_policy(), jaypay, all_at(url), None).await
    }

    pub async fn as_its_database_is_beside(
        postgres: Postgres,
        money: Arc<Money>,
        control_answers: bool,
    ) -> Self {
        let jaypay = JayPay::default();
        let routes = if control_answers {
            money.routes()
        } else {
            Router::new()
        };
        let url = jaypay.start_beside(routes).await;
        Self::started(
            postgres,
            test_policy(),
            jaypay,
            all_at(url),
            Some(money),
            Begins::AsItsDatabaseIs,
        )
        .await
    }

    pub async fn start_among(
        postgres: Postgres,
        policy: Policy,
        jaypay: JayPay,
        neighbours: Neighbours,
        money: Option<Arc<Money>>,
    ) -> Self {
        let begins = match money {
            Some(_) => Begins::WithTheFirstControlAdopted,
            None => Begins::AfterPayoutsOfBeforeTheHandover,
        };
        Self::started(postgres, policy, jaypay, neighbours, money, begins).await
    }

    async fn started(
        postgres: Postgres,
        policy: Policy,
        jaypay: JayPay,
        neighbours: Neighbours,
        money: Option<Arc<Money>>,
        begins: Begins,
    ) -> Self {
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        batches::clock_moves(database.pool()).await;
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        jaypay.settles_through(database.pool().clone());
        if let Some(money) = &money {
            jaypay.keeps_the_payout_control_in(money.clone());
        }
        let (flow, steps) = FlowEvents::waiting_on(&metrics);
        let store = payment_service::store(
            database.clone(),
            &metrics,
            policy.zone.clone(),
            PayoutsRunIn::Service,
        );
        let settlement = Arc::new(
            payment_service::settlement(
                store.clone(),
                neighbours.of_the_payouts(),
                flow.clone(),
                metrics.clone(),
                &policy,
            )
            .unwrap(),
        );
        let payments = Arc::new(
            payment_service::payments(
                store,
                neighbours.clone(),
                flow,
                metrics.clone(),
                policy,
                test_encryption(),
            )
            .unwrap(),
        );
        match begins {
            Begins::WithTheFirstControlAdopted => {
                Self::money_of(&money).is_adopted_by(&settlement).await
            }
            Begins::AfterPayoutsOfBeforeTheHandover => {
                decided_payouts_before_the_handover(&database).await
            }
            Begins::AsItsDatabaseIs => {}
        }
        let gauges = payment_service::SettlementGauges::new(&metrics);
        let payout_runs = SettlementRuns::new(&metrics);
        let (router, approvals) = staffed_router(
            payments.clone(),
            settlement.clone(),
            database.pool().clone(),
            neighbours.money.clone(),
            &metrics,
        );
        let previewed = payment_service::payout_account_preview(
            database.pool().clone(),
            neighbours.banking.clone(),
            &metrics,
        )
        .unwrap();
        let app = App::with_database(
            router
                .merge(previewed)
                .merge(
                    payment_service::payout_account_seed(
                        database.pool().clone(),
                        neighbours.banking.clone(),
                        &metrics,
                    )
                    .unwrap(),
                )
                .merge(
                    payment_service::first_payout_account_named(
                        database.pool().clone(),
                        neighbours.banking.clone(),
                        &metrics,
                    )
                    .unwrap(),
                ),
            metrics,
            database.clone(),
        );
        Self {
            service: format!("http://{}", serve(app.service).await),
            management: format!("http://{}", serve(app.management).await),
            payments,
            settlement,
            approvals,
            gauges,
            payout_runs,
            database,
            jaypay,
            postgres,
            money,
            neighbours,
            client: settlement_manager_client(),
            steps: Mutex::new((steps, Vec::new())),
        }
    }

    pub fn payout_neighbours(&self) -> PayoutNeighbours {
        self.neighbours.of_the_payouts()
    }

    pub fn settlement_of_another_instance(&self, policy: Policy) -> Settlement {
        let metrics = Metrics::default();
        payment_service::settlement(
            payment_service::store(
                self.database.clone(),
                &metrics,
                policy.zone.clone(),
                PayoutsRunIn::Service,
            ),
            self.neighbours.of_the_payouts(),
            FlowEvents::waiting().0,
            metrics,
            &policy,
        )
        .unwrap()
    }

    pub fn instance(&self, policy: Policy) -> Payments {
        let metrics = Metrics::default();
        payment_service::payments(
            payment_service::store(
                self.database.clone(),
                &metrics,
                policy.zone.clone(),
                PayoutsRunIn::Service,
            ),
            self.neighbours.clone(),
            FlowEvents::waiting().0,
            metrics,
            policy,
            test_encryption(),
        )
        .unwrap()
    }

    pub fn first_payout_accounts(
        &self,
        instance: &str,
    ) -> payment_service::adapter::first_payout_accounts::FirstPayoutAccounts {
        payment_service::first_payout_accounts(
            self.database.pool().clone(),
            self.neighbours.banking.clone(),
            &Metrics::default(),
            instance.to_owned(),
        )
        .unwrap()
    }

    pub async fn merchant_left_by_a_candidate(&self) -> String {
        let merchant = self.merchant().await;
        self.as_left_by_a_candidate(&merchant).await;
        merchant
    }

    pub async fn as_left_by_a_candidate(&self, merchant: &str) {
        sqlx::query("DELETE FROM first_payout_account WHERE merchant_id = $1")
            .bind(merchant.parse::<i64>().unwrap())
            .execute(self.database.pool())
            .await
            .unwrap();
    }

    pub async fn refused_by_the_old_sender(&self, merchant: &str, account: (&str, &str)) -> i64 {
        let payment = self.paid(merchant, 9700).await;
        let kept = sqlx::query(
            "INSERT INTO old_payout (payout_id, public_id, request_id, payment_id, attempt, merchant_id, \
                 amount, bank_name, bank_account_number, payout_status, requested_at, answered_at, \
                 refusal_code, refusal_message, closed_without_the_bank) \
             SELECT (SELECT coalesce(max(payout_id), 0) + 1 FROM old_payout), $4, \
                 'settlement-' || payment_id, payment_id, 1, franchise_id, payout, $2, $3, 'REFUSED', \
                 clock_timestamp(), clock_timestamp(), 'ACCOUNT_CLOSED', 'The account is closed', false \
             FROM payment WHERE payment_id = $1",
        )
        .bind(payment)
        .bind(account.0)
        .bind(account.1)
        .bind(Uuid::now_v7())
        .execute(self.database.pool())
        .await
        .unwrap();
        assert_eq!(kept.rows_affected(), 1);
        payment
    }

    pub async fn another_instance_that_seeds(&self) -> String {
        let router = payment_service::payout_account_seed(
            self.database.pool().clone(),
            self.neighbours.banking.clone(),
            &Metrics::default(),
        )
        .unwrap();
        format!("http://{}", serve(router).await)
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
        let (client, request) = request.build_split();
        let mut request = request.unwrap();
        if request.url().path().starts_with("/settlement/")
            && !request.headers().contains_key("x-jaypay-staff")
            && !request.headers().contains_key("x-jaypay-service")
        {
            request.headers_mut().insert(
                "x-jaypay-service",
                reqwest::header::HeaderValue::from_static(TEST_SERVICE),
            );
        }
        let response = client.execute(request).await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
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

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.client.get(format!("{}{path}", self.service)))
            .await
    }

    pub async fn change_merchant(&self, path: &str, body: &str) -> (StatusCode, Value) {
        let body = match serde_json::from_str::<Value>(body) {
            Ok(Value::Object(mut fields)) => {
                fields
                    .entry("reasonCode")
                    .or_insert_with(|| "CUSTOMER_REQUEST".into());
                fields
                    .entry("reason")
                    .or_insert_with(|| "The merchant asked for it".into());
                Value::Object(fields).to_string()
            }
            _ => body.to_owned(),
        };
        self.send(
            self.client
                .put(format!("{}{path}", self.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", MERCHANT_STAFF)
                .body(body),
        )
        .await
    }

    pub fn by_staff(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        request
            .header("content-type", "application/json")
            .header("x-jaypay-staff", MERCHANT_STAFF)
            .body(r#"{"reasonCode":"CUSTOMER_REQUEST","reason":"The merchant asked for it"}"#)
    }

    pub async fn post(&self, body: &str) -> (StatusCode, Value) {
        self.post_json("/payment/request", body).await
    }

    pub async fn merchant(&self) -> String {
        let member = self.jaypay.corporate_member();
        self.jaypay
            .registers_account(&member, "Shinhan", &format!("110-{member}"));
        self.admitted(member).await
    }

    pub async fn merchant_with_account(&self, bank: &str, number: &str) -> String {
        let member = self.jaypay.corporate_member();
        self.jaypay.registers_account(&member, bank, number);
        self.admitted(member).await
    }

    pub async fn merchant_whose_account_banking_lost(&self) -> String {
        let merchant = self.merchant().await;
        self.jaypay.with(|ledger| ledger.accounts.remove(&merchant));
        merchant
    }

    async fn admitted(&self, member: String) -> String {
        let (status, answer) = self.admit(&member, admission_of(&member)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        self.jaypay.with(|ledger| {
            ledger.membership_calls.retain(|asked| asked != &member);
            ledger.account_lookups.retain(|asked| asked != &member);
            ledger.account_checks.clear();
        });
        member
    }

    pub async fn admit(&self, member: &str, body: Value) -> (StatusCode, Value) {
        self.send(
            self.client
                .put(format!("{}/merchants/{member}/admission", self.service))
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", member)
                .json(&body),
        )
        .await
    }

    pub async fn pay(&self, body: &str) -> Value {
        let (status, answer) = self.post(body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    pub async fn payable_ids(&self) -> Vec<i64> {
        let (status, answer) = self.get("/payment/normal-status").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["payments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|payment| payment["paymentId"].as_i64().unwrap())
            .collect()
    }

    pub async fn payout_stop(&self) -> Value {
        let (status, answer) = self.get("/settlement/payout-stop").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    pub fn money(&self) -> &Money {
        self.money.as_deref().unwrap()
    }

    fn money_of(money: &Option<Arc<Money>>) -> &Money {
        money.as_deref().unwrap()
    }

    pub async fn naming_the_block(&self, body: Value) -> Value {
        if !body.is_object() {
            return body;
        }
        self.money().naming_the_block(body).await
    }

    pub fn naming_the_stop(&self, mut body: Value) -> Value {
        if body.is_object() {
            body["commandKey"] = Value::from(format!("stop-{}", Uuid::new_v4()));
        }
        body
    }

    pub async fn lift(&self, staff: Option<&str>, body: &str) -> (StatusCode, Value) {
        let body = self
            .naming_the_block(serde_json::from_str(body).unwrap())
            .await
            .to_string();
        let mut request = self
            .client
            .post(format!("{}/settlement/payout-stop/lift", self.service))
            .header("content-type", "application/json")
            .body(body);
        if let Some(staff) = staff {
            request = request.header("X-JayPay-Staff", staff);
        }
        self.send(request).await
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

    pub async fn payouts_stopped_gauge(&self) -> String {
        self.metrics()
            .await
            .lines()
            .find(|line| line.starts_with("jaypay_settlement_payouts_stopped "))
            .unwrap_or_default()
            .to_owned()
    }

    pub async fn sweep(&self) {
        self.requests_grow_half_a_minute_older().await;
        self.payments.sweep().await.unwrap();
    }

    pub async fn the_store_fails_the_next_status_change(&self) {
        for statement in [
            "CREATE SEQUENCE status_changes",
            "CREATE FUNCTION fail_the_first_status_change() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN \
                 IF nextval('status_changes') = 1 THEN RAISE EXCEPTION 'the store fails'; END IF; \
                 RETURN NEW; \
             END $$",
            "CREATE TRIGGER fails_the_first_status_change BEFORE UPDATE OF payment_status \
             ON payment FOR EACH ROW EXECUTE FUNCTION fail_the_first_status_change()",
        ] {
            sqlx::query(statement)
                .execute(self.database.pool())
                .await
                .unwrap();
        }
    }

    pub async fn refund_tries_grow_a_minute_older(&self) {
        sqlx::query(
            "UPDATE refund SET last_tried_at = last_tried_at - interval '1 minute' \
             WHERE last_tried_at IS NOT NULL",
        )
        .execute(self.database.pool())
        .await
        .unwrap();
    }

    pub async fn sweep_refunds(&self) {
        self.refund_tries_grow_a_minute_older().await;
        self.payments.sweep_refunds().await.unwrap();
    }

    pub async fn requests_grow_half_a_minute_older(&self) {
        self.requested("- interval '30 seconds'").await;
    }

    pub async fn clock_steps_back(&self) {
        self.requested("+ interval '2 seconds'").await;
    }

    async fn requested(&self, shift: &'static str) {
        let mut waiting = self.database.begin().await.unwrap();
        sqlx::query("SET LOCAL lock_timeout = 0")
            .execute(&mut *waiting)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE payment SET requested_at = requested_at {shift}"
        )))
        .execute(&mut *waiting)
        .await
        .unwrap();
        waiting.commit().await.unwrap();
    }

    pub async fn follow_batches(&self) -> SettlementRun {
        self.run_the_batches().await
    }

    pub async fn in_a_batch(&self, payment: i64, transaction: Option<i64>) -> Uuid {
        let batch = Uuid::now_v7();
        let mut together = self.database.begin().await.unwrap();
        for sql in [
            "UPDATE payment SET payout_started_at = coalesce(payout_started_at, now()), \
                 payout_owed = coalesce(payout_owed, payout), payout_offset = coalesce(payout_offset, 0), \
                 payout_fee = coalesce(payout_fee, fee), payout_quote = greatest(payout_quote, 1), \
                 payout_posted_at = coalesce(payout_posted_at, now()), \
                 payment_status = CASE WHEN $3::bigint IS NULL THEN 'PAID' ELSE 'SETTLED' END, \
                 settled_at = CASE WHEN $3::bigint IS NOT NULL THEN now() END \
             WHERE payment_id = $1 AND $2::uuid IS NOT NULL",
            "INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, made_at, \
                 linked_to, linked_payments, linked_amount, linked_at, outcome, concluded_at, \
                 transaction_number, settled_to, settled_payments, settled_at) \
             SELECT $2, franchise_id, current_date, payout_owed - payout_offset, 1, '2027-01-15T00:00:00Z', \
                 $1, 1, payout_owed - payout_offset, now(), CASE WHEN $3 IS NOT NULL THEN 'MOVED' END, \
                 CASE WHEN $3 IS NOT NULL THEN now() END, $3, CASE WHEN $3 IS NOT NULL THEN $1 END, \
                 CASE WHEN $3 IS NULL THEN 0 ELSE 1 END, CASE WHEN $3 IS NOT NULL THEN now() END \
             FROM payment WHERE payment_id = $1",
            "INSERT INTO payout_batch_payment (batch_id, payment_id) \
             SELECT $2, $1 WHERE $3::bigint IS NULL OR $3 IS NOT NULL",
        ] {
            let changed = sqlx::query(sql)
                .bind(payment)
                .bind(batch)
                .bind(transaction)
                .execute(&mut *together)
                .await
                .unwrap();
            assert_eq!(changed.rows_affected(), 1, "{sql}");
        }
        sqlx::query(
            "INSERT INTO payout_preparation (payment_id, batch_source) VALUES ($1, 'QUOTE') \
             ON CONFLICT DO NOTHING",
        )
        .bind(payment)
        .execute(&mut *together)
        .await
        .unwrap();
        together.commit().await.unwrap();
        batch
    }

    pub async fn paid(&self, merchant: &str, payout: i64) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
             fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
             VALUES ($1, 7, $2, $3, 300, 300, $4, 'PAID', now(), now()) RETURNING payment_id",
        )
        .bind(request_id())
        .bind(merchant.parse::<i64>().unwrap())
        .bind(payout + 300)
        .bind(payout)
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }

    pub async fn status_of(&self, payment_id: i64) -> String {
        sqlx::query_scalar("SELECT payment_status FROM payment WHERE payment_id = $1")
            .bind(payment_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn batches(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT merchant_id || ' ' || amount || ' ' || coalesce(outcome, 'OPEN') \
             FROM payout_batch ORDER BY made_at, batch_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    fn seen(&self) -> Vec<Value> {
        let mut steps = self.steps.lock().unwrap();
        let (waiting, seen) = &mut *steps;
        while let Ok((step, _)) = waiting.try_recv() {
            seen.push(serde_json::to_value(step).unwrap());
        }
        seen.clone()
    }

    pub fn flow_steps(&self, flow_id: &str) -> Vec<Value> {
        self.seen()
            .into_iter()
            .filter(|step| step["flowId"] == flow_id)
            .collect()
    }

    pub fn all_flow_steps(&self) -> Vec<Value> {
        self.seen()
    }

    pub fn steps_and_outcomes(&self, flow_id: &str) -> Vec<String> {
        self.flow_steps(flow_id)
            .iter()
            .map(|step| {
                format!(
                    "{} {}",
                    step["step"].as_str().unwrap(),
                    step["outcome"].as_str().unwrap()
                )
            })
            .collect()
    }
}

fn all_at(url: Url) -> Neighbours {
    Neighbours {
        membership: url.clone(),
        banking: url.clone(),
        money: url,
    }
}

async fn payout_control_follows_the_ledger(
    State(jaypay): State<JayPay>,
    request: Request,
    next: Next,
) -> Response {
    if request.method() == axum::http::Method::GET
        && jaypay.with(|ledger| ledger.payout_control_unread)
    {
        return axum::response::IntoResponse::into_response(StatusCode::SERVICE_UNAVAILABLE);
    }
    jaypay.payout_control_follows_the_ledger().await;
    next.run(request).await
}

pub fn business_number(serial: u32) -> String {
    let digits: Vec<u32> = format!("{serial:09}")
        .chars()
        .map(|digit| digit.to_digit(10).unwrap())
        .collect();
    let weighted: u32 = digits
        .iter()
        .zip([1, 3, 7, 1, 3, 7, 1, 3, 5])
        .map(|(digit, weight)| digit * weight)
        .sum();
    let check = (10 - (weighted + digits[8] * 5 / 10) % 10) % 10;
    format!("{serial:09}{check}")
}

pub fn admission_of(member: &str) -> Value {
    serde_json::json!({
        "businessNumber": business_number(member.parse().unwrap()),
        "representativeName": "Kim Representative",
        "termsAccepted": true
    })
}

pub fn request_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn payment(request_id: &str, payer: &str, merchant: &str, price: &str) -> String {
    format!(
        r#"{{"requestId":"{request_id}","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":{price}}}"#
    )
}

pub fn error(answer: &Value) -> &str {
    answer["error"].as_str().unwrap_or_default()
}

pub fn status(answer: &Value) -> &str {
    answer["paymentStatus"].as_str().unwrap()
}

pub fn id(answer: &Value) -> i64 {
    answer["paymentId"].as_i64().unwrap()
}

pub fn assert_default_error(body: &Value, status: u16, error: &str, path: &str) {
    assert_eq!(body["status"], status, "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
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
    pub fn lines(&self) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

type Capturing = LocalKey<RefCell<Option<Captured>>>;

thread_local! {
    static CAPTURING: RefCell<Option<Captured>> = const { RefCell::new(None) };
    static CAPTURING_STATEMENTS: RefCell<Option<Captured>> = const { RefCell::new(None) };
}

static ONE_SUBSCRIBER: Once = Once::new();

struct WriterOfThisThread(&'static Capturing);

impl Write for WriterOfThisThread {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.with(|capturing| {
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

async fn captured<F: Future>(capturing: &'static Capturing, work: F) -> (F::Output, Captured) {
    ONE_SUBSCRIBER.call_once(|| {
        let told = tracing_subscriber::fmt::layer()
            .with_writer(|| WriterOfThisThread(&CAPTURING))
            .with_filter(LevelFilter::INFO);
        let statements = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(|| WriterOfThisThread(&CAPTURING_STATEMENTS))
            .with_filter(Targets::new().with_target("sqlx::query", LevelFilter::DEBUG));
        tracing::subscriber::set_global_default(
            tracing_subscriber::registry().with(told).with(statements),
        )
        .unwrap();
    });
    let output = Captured::default();
    capturing.with(|capturing| capturing.replace(Some(output.clone())));
    let result = work.await;
    capturing.with(|capturing| capturing.take());
    (result, output)
}

pub async fn logged<F: Future>(work: F) -> (F::Output, Captured) {
    captured(&CAPTURING, work).await
}

pub async fn rows_read<F: Future>(work: F) -> (F::Output, Vec<u64>) {
    let (result, statements) = captured(&CAPTURING_STATEMENTS, work).await;
    let rows = statements
        .lines()
        .iter()
        .filter_map(|line| line.split_once("rows_returned="))
        .map(|(_, rows)| rows.split(' ').next().unwrap().parse().unwrap())
        .collect();
    (result, rows)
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
