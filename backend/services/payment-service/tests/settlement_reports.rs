mod support;

use std::{collections::BTreeSet, path::PathBuf, time::Duration};

use jaypay_common::{http_client::Url, metrics::Metrics};
use payment_service::adapter::{
    persistence::migrations,
    reports::{self, CopyGauges, REPORTS, ReadModel},
    settlement_site,
};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};
use support::{NO_READ_MODEL, Postgres, serve};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{AccessMode, IntoContainerPort, Mount},
    runners::AsyncRunner,
};
use tokio::time::sleep;
use uuid::Uuid;

const CLICKHOUSE: &str = "settlement-clickhouse";
const MANAGER: (&str, &str) = ("settlement-manager", "finance");
const VIEWER: (&str, &str) = ("settlement-viewer", "risk");
const EVERY_DAY: &str = "from=2026-06-01&to=2027-05-31";
const COPIES: [&str; 4] = ["ledger_entry", "ledger_line", "payment", "payout"];

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn configuration(file: &str) -> PathBuf {
    repository()
        .join("infra/docker/settlement-clickhouse")
        .join(file)
        .canonicalize()
        .unwrap()
}

fn image_of_the_stack() -> (String, String) {
    let compose = std::fs::read_to_string(repository().join("infra/docker/compose.yaml")).unwrap();
    let service = compose
        .split(&format!("\n  {CLICKHOUSE}:\n"))
        .nth(1)
        .expect("compose.yaml runs settlement-clickhouse");
    let image = service
        .lines()
        .find_map(|line| line.trim().strip_prefix("image: "))
        .unwrap();
    let (name, tag) = image.split_once(':').unwrap();
    (name.to_owned(), tag.to_owned())
}

fn generated() -> String {
    Uuid::new_v4().simple().to_string()
}

struct Stack {
    postgres: Postgres,
    _clickhouse: ContainerAsync<GenericImage>,
    payment: PgPool,
    money: PgPool,
    clickhouse_url: String,
    service: String,
    read_model: ReadModel,
    copy_password: String,
    site_password: String,
}

async fn pool(url: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .connect(url)
        .await
        .unwrap()
}

async fn databases() -> (Postgres, String, String, PgPool, PgPool) {
    let network = format!("settlement-{}", Uuid::new_v4());
    let name = format!("postgres-{}", Uuid::new_v4());
    let postgres = Postgres::start_in(Some((&network, &name))).await;
    let payment = pool(&postgres.url).await;
    sqlx::query("CREATE DATABASE money")
        .execute(&payment)
        .await
        .unwrap();
    let money = pool(&postgres.url.replace("/payment", "/money")).await;
    migrations().run(&payment).await.unwrap();
    Migrator::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../money-service/migrations"))
        .await
        .unwrap()
        .run(&money)
        .await
        .unwrap();
    (postgres, network, name, payment, money)
}

async fn may_log_in(payment: &PgPool, may: bool) {
    let login = if may { "LOGIN" } else { "NOLOGIN" };
    for role in ["clickhouse_payment", "clickhouse_money"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("ALTER ROLE {role} {login}")))
            .execute(payment)
            .await
            .unwrap();
    }
}

fn copied_every_two_seconds() -> PathBuf {
    let stack = std::fs::read_to_string(configuration("config.d/settlement.xml")).unwrap();
    assert!(stack.contains("REFRESH EVERY 1 MINUTE"));
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join(format!("settlement-{}.xml", Uuid::new_v4()));
    std::fs::write(
        &file,
        stack.replace("REFRESH EVERY 1 MINUTE", "REFRESH EVERY 2 SECOND"),
    )
    .unwrap();
    file
}

async fn clickhouse(
    databases: (Postgres, String, String, PgPool, PgPool),
    configuration_file: PathBuf,
) -> Stack {
    let (postgres, network, name, payment, money) = databases;
    let (image, tag) = image_of_the_stack();
    let copy_password = generated();
    let site_password = generated();
    let container = GenericImage::new(image, tag)
        .with_mapped_port(support::free_port(), 8123.tcp())
        .with_network(&network)
        .with_env_var("CLICKHOUSE_SKIP_USER_SETUP", "1")
        .with_env_var("SETTLEMENT_POSTGRES_ADDRESS", format!("{name}:5432"))
        .with_env_var("SETTLEMENT_COPY_PASSWORD", &copy_password)
        .with_env_var("SETTLEMENT_READ_MODEL_PASSWORD", &site_password)
        .with_mount(
            Mount::bind_mount(
                configuration_file.to_str().unwrap(),
                "/etc/clickhouse-server/config.d/settlement.xml",
            )
            .with_access_mode(AccessMode::ReadOnly),
        )
        .with_mount(
            Mount::bind_mount(
                configuration("users.d/settlement.xml").to_str().unwrap(),
                "/etc/clickhouse-server/users.d/settlement.xml",
            )
            .with_access_mode(AccessMode::ReadOnly),
        )
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(8123).await.unwrap();
    let clickhouse_url = format!("http://127.0.0.1:{port}");
    let metrics = Metrics::default();
    let read_model = payment_service::read_model(
        &metrics,
        Url::parse(&clickhouse_url).unwrap(),
        &site_password,
    )
    .unwrap();
    let router = reports::routes(read_model.clone())
        .route_layer(axum::middleware::from_fn(settlement_site::admit));
    let stack = Stack {
        postgres,
        _clickhouse: container,
        payment,
        money,
        clickhouse_url,
        service: format!("http://{}", serve(router).await),
        read_model,
        copy_password,
        site_password,
    };
    stack.answers().await;
    stack
}

impl Stack {
    async fn answers(&self) {
        for _ in 0..240 {
            let pinged = reqwest::Client::new()
                .get(format!("{}/ping", self.clickhouse_url))
                .timeout(Duration::from_secs(2))
                .send()
                .await;
            if pinged.is_ok_and(|answer| answer.status().is_success()) {
                return;
            }
            sleep(Duration::from_millis(500)).await;
        }
        panic!("ClickHouse did not answer /ping");
    }

    async fn get_as(&self, who: (&str, &str), path: &str) -> (StatusCode, Value) {
        let answer = reqwest::Client::new()
            .get(format!("{}{path}", self.service))
            .header("x-jaypay-staff", "kim")
            .header("x-jaypay-staff-roles", who.0)
            .header("x-jaypay-staff-groups", who.1)
            .send()
            .await
            .unwrap();
        let status = answer.status();
        let text = answer.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.get_as(MANAGER, path).await
    }

    async fn copies(&self) -> Vec<Value> {
        let (status, answer) = self.get(reports::COPIES_PATH).await;
        if status != StatusCode::OK {
            let said = self
                .read_model
                .copies()
                .await
                .err()
                .map(|error| error.to_string());
            panic!("{status} {answer}: {said:?}");
        }
        answer["copies"].as_array().unwrap().clone()
    }

    async fn every_copy_is(&self, state: &str) -> Vec<Value> {
        let mut last = Vec::new();
        for _ in 0..360 {
            last = self.copies().await;
            if last.len() == COPIES.len() && last.iter().all(|copy| copy["state"] == state) {
                return last;
            }
            sleep(Duration::from_millis(500)).await;
        }
        panic!("the copies did not become {state}: {last:?}");
    }

    async fn as_user(&self, user: &str, password: &str, sql: &str) -> (StatusCode, String) {
        let answer = reqwest::Client::new()
            .post(&self.clickhouse_url)
            .header("X-ClickHouse-User", user)
            .header("X-ClickHouse-Key", password)
            .body(sql.to_owned())
            .send()
            .await
            .unwrap();
        (answer.status(), answer.text().await.unwrap())
    }

    async fn as_the_site(&self, sql: &str) -> (StatusCode, String) {
        self.as_user(reports::USER, &self.site_password, sql).await
    }
}

async fn rows_of(pool: &PgPool, question: &str) -> Vec<Value> {
    sqlx::query_scalar::<_, Value>(sqlx::AssertSqlSafe(format!(
        "SELECT row_to_json(answer) FROM ({question}) answer"
    )))
    .fetch_all(pool)
    .await
    .unwrap()
}

fn same(found: &Value, expected: &Value) -> bool {
    match (found, expected) {
        (Value::Number(found), Value::Number(expected)) => {
            (found.as_f64().unwrap() - expected.as_f64().unwrap()).abs() < 0.000_001
        }
        (Value::Object(found), Value::Object(expected)) => {
            found.len() == expected.len()
                && found
                    .iter()
                    .all(|(name, value)| expected.get(name).is_some_and(|other| same(value, other)))
        }
        (Value::Array(found), Value::Array(expected)) => {
            found.len() == expected.len()
                && found
                    .iter()
                    .zip(expected)
                    .all(|(found, expected)| same(found, expected))
        }
        _ => found == expected,
    }
}

fn assert_same(report: &str, found: &Value, expected: &[Value]) {
    assert!(
        !expected.is_empty(),
        "{report}: PostgreSQL gives no rows, so the test compares nothing"
    );
    let expected = Value::Array(expected.to_vec());
    assert!(
        same(found, &expected),
        "{report}\nClickHouse: {found}\nPostgreSQL: {expected}"
    );
}

const PAYMENTS: &str = "INSERT INTO payment (fee_rate_basis_points, approved_at, fee, franchise_id, payout, \
     request_membership_id, request_price, requested_at, settled_at, request_id, payment_status, \
     refunded_amount, refunded_fee) \
     SELECT 300, requested + interval '1.7 seconds', price * 3 / 100, 1000040 + n % 5, \
            price - price * 3 / 100, 7000 + n, price, requested, \
            CASE WHEN n % 6 < 3 THEN requested + (n * 613 % 90000) * interval '1 second' + interval '2.4 seconds' END, \
            'report-' || n, \
            CASE WHEN n % 6 < 3 THEN 'SETTLED' WHEN n % 6 = 3 THEN 'PAID' WHEN n % 6 = 4 THEN 'FAILED' ELSE 'REQUESTED' END, \
            CASE WHEN n % 7 = 0 AND n % 6 < 4 THEN price / 2 ELSE 0 END, \
            CASE WHEN n % 7 = 0 AND n % 6 < 4 THEN price * 3 / 200 ELSE 0 END \
     FROM (SELECT n, 1000 + n * 37 % 9000 AS price, \
                  timestamptz '2026-11-20 23:59:58.5+00' + n * interval '3 hours 7 minutes 1.25 seconds' AS requested \
           FROM generate_series(1, 400) n) numbered";

const PAYOUTS: &str = "INSERT INTO payout (amount, merchant_id, answered_at, requested_at, request_id, \
     bank_account_number, bank_name, payout_status) \
     SELECT payout, franchise_id, CASE WHEN payment_id % 9 <> 0 THEN settled_at END, \
            settled_at - interval '7 hours', 'settlement-' || payment_id, 'account', 'bank', \
            (ARRAY['PAID', 'PAID_DESPITE_REFUSAL', 'CLOSED_AS_PAID', 'CLOSED_BUT_PAID', 'REFUSED', \
                   'NOT_SENT', 'PROCESSING'])[1 + payment_id % 7] \
     FROM payment WHERE settled_at IS NOT NULL";

const ENTRIES: &str = "INSERT INTO ledger_entry (entry_key, recorded_at) \
     SELECT 'entry-' || n, timestamptz '2026-11-20 23:59:58.5+00' + n * interval '5 hours 11 minutes' \
     FROM generate_series(1, 300) n";

const LINES: &str = "INSERT INTO ledger_line (amount, account_owner, account_type, entry_key) \
     SELECT amount, owner, kind, 'entry-' || n FROM generate_series(1, 300) n, \
     LATERAL (VALUES (-(900 + n % 70), (1000040 + n % 5)::text, 'MERCHANT_PAYABLES'), \
                     (-(30 + n % 3), 'jaypay', 'FEE_REVENUE'), \
                     (930 + n % 70 + n % 3, (7000 + n)::text, 'WALLET'), \
                     (CASE WHEN n % 4 = 0 THEN 500 ELSE NULL END, (1000040 + n % 5)::text, 'MERCHANT_PAYABLES'), \
                     (CASE WHEN n % 4 = 0 THEN -500 ELSE NULL END, 'payout:' || n, 'BANK_TRANSFER_CLEARING')) \
              AS line (amount, owner, kind) \
     WHERE amount IS NOT NULL";

async fn filled(databases: &(Postgres, String, String, PgPool, PgPool)) {
    for statement in [PAYMENTS, PAYOUTS] {
        sqlx::query(statement).execute(&databases.3).await.unwrap();
    }
    for statement in [ENTRIES, LINES] {
        sqlx::query(statement).execute(&databases.4).await.unwrap();
    }
}

const SALES_OF_POSTGRESQL: &str = "SELECT merchant_id::text AS \"merchantId\", to_char(day, 'YYYY-MM-DD') AS day, \
     sum(payments)::bigint AS payments, sum(sales)::bigint AS sales, sum(fees)::bigint AS fees, \
     sum(refunded)::bigint AS refunded, sum(fees_given_back)::bigint AS \"feesGivenBack\", \
     sum(payouts)::bigint AS payouts, sum(paid_out)::bigint AS \"paidOut\" FROM ( \
       SELECT franchise_id AS merchant_id, (requested_at AT TIME ZONE 'UTC')::date AS day, count(*) AS payments, \
              sum(request_price) AS sales, sum(fee) AS fees, sum(refunded_amount) AS refunded, \
              sum(refunded_fee) AS fees_given_back, 0 AS payouts, 0 AS paid_out \
       FROM payment WHERE payment_status IN ('PAID', 'SETTLED') GROUP BY 1, 2 \
       UNION ALL \
       SELECT merchant_id, (coalesce(answered_at, requested_at) AT TIME ZONE 'UTC')::date, 0, 0, 0, 0, 0, \
              count(*), sum(amount) \
       FROM payout WHERE payout_status IN ('PAID', 'PAID_DESPITE_REFUSAL', 'CLOSED_AS_PAID', 'CLOSED_BUT_PAID') \
       GROUP BY 1, 2) both_sides \
     GROUP BY merchant_id, day ORDER BY day DESC, merchant_id";

const SETTLEMENT_TIMES_OF_POSTGRESQL: &str = "SELECT to_char(day, 'YYYY-MM-DD') AS day, count(*) AS payments, sum(seconds)::bigint AS \"totalSeconds\", \
     percentile_cont(0.5) WITHIN GROUP (ORDER BY seconds) AS \"medianSeconds\", \
     percentile_cont(0.95) WITHIN GROUP (ORDER BY seconds) AS \"p95Seconds\", \
     max(seconds)::bigint AS \"longestSeconds\" FROM ( \
       SELECT (settled_at AT TIME ZONE 'UTC')::date AS day, \
              floor(extract(epoch FROM settled_at - approved_at))::bigint AS seconds \
       FROM payment WHERE payment_status = 'SETTLED' AND settled_at IS NOT NULL \
         AND approved_at IS NOT NULL AND settled_at >= approved_at) timed \
     GROUP BY day ORDER BY day DESC";

const FAILED_PAYMENTS_OF_POSTGRESQL: &str = "SELECT franchise_id::text AS \"merchantId\", to_char((requested_at AT TIME ZONE 'UTC')::date, 'YYYY-MM-DD') AS day, \
     count(*) AS payments, count(*) FILTER (WHERE payment_status = 'FAILED') AS failed, \
     coalesce(sum(request_price) FILTER (WHERE payment_status = 'FAILED'), 0)::bigint AS \"failedAmount\" \
     FROM payment GROUP BY franchise_id, (requested_at AT TIME ZONE 'UTC')::date \
     HAVING count(*) FILTER (WHERE payment_status = 'FAILED') > 0 \
     ORDER BY (requested_at AT TIME ZONE 'UTC')::date DESC, franchise_id";

fn payables_of_postgresql(merchant: Option<&str>, days: &str) -> String {
    let of_merchant = merchant
        .map(|id| format!("AND account_owner = '{id}'"))
        .unwrap_or_default();
    format!(
        "SELECT to_char(day, 'YYYY-MM-DD') AS day, change::bigint AS change, balance::bigint AS balance FROM ( \
           SELECT day, change, sum(change) OVER (ORDER BY day) AS balance FROM ( \
             SELECT (recorded_at AT TIME ZONE 'UTC')::date AS day, -sum(amount) AS change \
             FROM ledger_line JOIN ledger_entry USING (entry_key) \
             WHERE account_type = 'MERCHANT_PAYABLES' {of_merchant} GROUP BY 1) by_day) running \
         WHERE {days} ORDER BY day DESC"
    )
}

#[tokio::test]
async fn every_view_answers_with_the_numbers_postgresql_gives_on_the_schema_the_migrations_leave() {
    let databases = databases().await;
    may_log_in(&databases.3, true).await;
    filled(&databases).await;
    let stack = clickhouse(databases, configuration("config.d/settlement.xml")).await;
    let copies = stack.every_copy_is("CURRENT").await;
    let names: Vec<&str> = copies
        .iter()
        .map(|copy| copy["copy"].as_str().unwrap())
        .collect();
    assert_eq!(names, COPIES);

    let (status, sales) = stack
        .get(&format!("/settlement/reports/sales?{EVERY_DAY}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{sales}");
    assert_same(
        "sales",
        &sales["rows"],
        &rows_of(&stack.payment, SALES_OF_POSTGRESQL).await,
    );
    assert_eq!(sales["truncated"], false);
    assert_eq!(sales["state"], "CURRENT");
    assert_eq!(sales["from"], "2026-06-01");
    assert_eq!(sales["to"], "2027-05-31");
    let read: Vec<&str> = sales["copies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|copy| copy["copy"].as_str().unwrap())
        .collect();
    assert_eq!(read, ["payment", "payout"]);
    let copied_at = jaypay_common::instant::parse(sales["copiedAt"].as_str().unwrap()).unwrap();
    let age = (time::OffsetDateTime::now_utc() - copied_at).whole_seconds();
    assert!((0..180).contains(&age), "{sales}");
    assert!(sales["ageSeconds"].as_i64().unwrap() <= age + 5, "{sales}");

    let (status, of_one) = stack
        .get(&format!(
            "/settlement/reports/sales?{EVERY_DAY}&merchantId=1000042"
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{of_one}");
    let expected: Vec<Value> = rows_of(&stack.payment, SALES_OF_POSTGRESQL)
        .await
        .into_iter()
        .filter(|row| row["merchantId"] == "1000042")
        .collect();
    assert_same("sales of one merchant", &of_one["rows"], &expected);

    let (status, times) = stack
        .get(&format!("/settlement/reports/settlement-times?{EVERY_DAY}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{times}");
    assert_same(
        "settlement times",
        &times["rows"],
        &rows_of(&stack.payment, SETTLEMENT_TIMES_OF_POSTGRESQL).await,
    );

    let (status, failed) = stack
        .get(&format!("/settlement/reports/failed-payments?{EVERY_DAY}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_same(
        "failed payments",
        &failed["rows"],
        &rows_of(&stack.payment, FAILED_PAYMENTS_OF_POSTGRESQL).await,
    );

    let (status, payables) = stack
        .get(&format!("/settlement/reports/payables?{EVERY_DAY}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{payables}");
    assert_same(
        "payables",
        &payables["rows"],
        &rows_of(&stack.money, &payables_of_postgresql(None, "true")).await,
    );
    let (status, later) = stack
        .get("/settlement/reports/payables?from=2026-12-10&to=2026-12-20&merchantId=1000041")
        .await;
    assert_eq!(status, StatusCode::OK, "{later}");
    assert_same(
        "payables of one merchant in ten days",
        &later["rows"],
        &rows_of(
            &stack.money,
            &payables_of_postgresql(
                Some("1000041"),
                "day BETWEEN date '2026-12-10' AND date '2026-12-20'",
            ),
        )
        .await,
    );

    let (status, masked) = stack
        .get_as(VIEWER, &format!("/settlement/reports/sales?{EVERY_DAY}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{masked}");
    assert!(
        masked["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["merchantId"].as_str().unwrap().starts_with("10••••4")),
        "{masked}"
    );

    let (status, listed) = stack
        .as_the_site(
            "SELECT name FROM system.tables WHERE database = 'settlement' AND engine = 'View' FORMAT TSV",
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let views: BTreeSet<&str> = listed.lines().collect();
    let answered: BTreeSet<&str> = REPORTS
        .iter()
        .flat_map(|report| report.views.iter().copied())
        .chain(["copies"])
        .collect();
    assert_eq!(
        views, answered,
        "a view of settlement.xml that no report of this test reads"
    );
}

#[tokio::test]
async fn the_account_of_the_site_only_reads_the_copies_and_no_account_of_grafana_exists() {
    let databases = databases().await;
    may_log_in(&databases.3, true).await;
    let stack = clickhouse(databases, configuration("config.d/settlement.xml")).await;
    stack.every_copy_is("CURRENT").await;

    let (status, counted) = stack
        .as_the_site("SELECT count() FROM settlement.payment")
        .await;
    assert_eq!((status, counted.trim()), (StatusCode::OK, "0"));
    for refused in [
        "SELECT count() FROM settlement_source.payment",
        "INSERT INTO settlement.payment (payment_id) VALUES (1)",
        "ALTER TABLE settlement.payment DELETE WHERE 1",
        "TRUNCATE TABLE settlement.payment",
        "DROP VIEW settlement.copies",
        "CREATE TABLE settlement.mine (id Int64) ENGINE = Memory",
        "SYSTEM REFRESH VIEW settlement.copy_of_payment",
        "SELECT * FROM postgresql(settlement_payment, table = 'payment')",
        "SELECT * FROM system.named_collections",
        "SELECT 1 SETTINGS max_execution_time = 3600",
    ] {
        let (status, said) = stack.as_the_site(refused).await;
        assert!(!status.is_success(), "{refused}: {said}");
        assert!(
            said.contains("ACCESS_DENIED") || said.contains("READONLY"),
            "{refused}: {said}"
        );
    }
    for (user, password) in [
        ("grafana", generated()),
        ("grafana", stack.site_password.clone()),
        ("otel", stack.site_password.clone()),
    ] {
        let (status, said) = stack
            .as_user(user, &password, "SELECT count() FROM settlement.payment")
            .await;
        assert!(!status.is_success(), "{user}: {said}");
        assert!(said.contains("AUTHENTICATION_FAILED"), "{user}: {said}");
    }
}

fn series(metrics: &Metrics, name: &str) -> Vec<String> {
    metrics
        .encode()
        .lines()
        .filter(|line| line.starts_with(name))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn a_copy_that_does_not_succeed_shows_its_failure_and_its_age_and_follows_again_afterwards() {
    let databases = databases().await;
    filled(&databases).await;
    let stack = clickhouse(databases, copied_every_two_seconds()).await;
    let metrics = Metrics::default();
    let gauges = CopyGauges::new(&metrics);

    let mut never = stack.every_copy_is("NEVER_COPIED").await;
    for _ in 0..120 {
        if never.iter().all(|copy| copy["failure"] != Value::Null) {
            break;
        }
        sleep(Duration::from_millis(500)).await;
        never = stack.every_copy_is("NEVER_COPIED").await;
    }
    for copy in &never {
        assert_eq!(copy["copiedAt"], Value::Null, "{copy}");
        let failure = copy["failure"].as_str().unwrap_or_else(|| panic!("{copy}"));
        assert!(failure.contains("clickhouse_"), "{failure}");
        assert!(!failure.contains(&stack.copy_password), "{failure}");
        assert!(failure.lines().count() == 1 && failure.chars().count() <= 300);
    }
    for report in &REPORTS {
        let (status, answer) = stack.get(report.path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{}", report.path);
        assert_eq!(answer["error"], "COPY_NOT_READY");
    }
    reports::watch_copies_once(&stack.read_model, &gauges).await;
    assert_eq!(
        series(&metrics, reports::READ_MODEL_ANSWERS),
        [format!("{} 1", reports::READ_MODEL_ANSWERS)]
    );
    assert_eq!(series(&metrics, reports::COPY_AGE).len(), COPIES.len());
    assert!(series(&metrics, reports::COPY_DURATION).is_empty());
    assert!(
        never
            .iter()
            .all(|copy| copy["tookMilliseconds"] == Value::Null)
    );

    may_log_in(&stack.payment, true).await;
    let current = stack.every_copy_is("CURRENT").await;
    assert!(
        current
            .iter()
            .all(|copy| copy["tookMilliseconds"].as_u64().is_some()),
        "{current:?}"
    );
    reports::watch_copies_once(&stack.read_model, &gauges).await;
    let durations = series(&metrics, reports::COPY_DURATION);
    assert_eq!(durations.len(), COPIES.len(), "{durations:?}");
    for line in &durations {
        let seconds: f64 = line.rsplit(' ').next().unwrap().parse().unwrap();
        assert!((0.0..60.0).contains(&seconds), "{line}");
    }
    let path = format!("/settlement/reports/failed-payments?{EVERY_DAY}&merchantId=1000044");
    let (status, before) = stack.get(&path).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_same(
        "failed payments before",
        &before["rows"],
        &rows_of(&stack.payment, FAILED_PAYMENTS_OF_POSTGRESQL)
            .await
            .into_iter()
            .filter(|row| row["merchantId"] == "1000044")
            .collect::<Vec<_>>(),
    );

    sqlx::query(
        "INSERT INTO payment (fee_rate_basis_points, fee, franchise_id, payout, request_membership_id, \
         request_price, requested_at, request_id, payment_status) \
         VALUES (300, 30, 1000044, 970, 7001, 1000, timestamptz '2027-03-01 12:00:00+00', 'late', 'FAILED')",
    )
    .execute(&stack.payment)
    .await
    .unwrap();
    let mut followed = Value::Null;
    for _ in 0..120 {
        followed = stack.get(&path).await.1;
        if followed["rows"][0]["day"] == "2027-03-01" {
            break;
        }
        sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(followed["rows"][0]["failedAmount"], 1000, "{followed}");
    assert_eq!(followed["state"], "CURRENT");

    sqlx::query("ALTER TABLE payment RENAME COLUMN fee TO fee_of_the_next_release")
        .execute(&stack.payment)
        .await
        .unwrap();
    let mut failing = Value::Null;
    for _ in 0..120 {
        failing = stack
            .copies()
            .await
            .into_iter()
            .find(|copy| copy["copy"] == "payment")
            .unwrap();
        if failing["failure"] != Value::Null {
            break;
        }
        sleep(Duration::from_millis(500)).await;
    }
    assert!(
        failing["failure"]
            .as_str()
            .is_some_and(|failure| failure.contains("fee")),
        "{failing}"
    );
    assert_eq!(failing["state"], "CURRENT");
    sleep(Duration::from_secs(5)).await;
    let later = stack
        .copies()
        .await
        .into_iter()
        .find(|copy| copy["copy"] == "payment")
        .unwrap();
    assert_eq!(later["copiedAt"], failing["copiedAt"]);
    assert!(
        later["ageSeconds"].as_i64().unwrap() >= failing["ageSeconds"].as_i64().unwrap() + 4,
        "{failing} {later}"
    );
    let (status, kept) = stack.get(&path).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["rows"], followed["rows"]);
    assert_eq!(kept["copiedAt"], later["copiedAt"]);
    assert!(kept["copies"][0]["failure"].as_str().is_some(), "{kept}");
    reports::watch_copies_once(&stack.read_model, &gauges).await;
    let age_of_payment = series(&metrics, reports::COPY_AGE)
        .into_iter()
        .find(|line| line.contains("copy=\"payment\""))
        .unwrap();
    let age: i64 = age_of_payment.rsplit(' ').next().unwrap().parse().unwrap();
    assert!(
        age >= later["ageSeconds"].as_i64().unwrap(),
        "{age_of_payment}"
    );
    drop(stack.postgres);
}

#[tokio::test]
async fn without_clickhouse_the_reports_answer_503_and_the_gauge_says_so() {
    let metrics = Metrics::default();
    let read_model =
        payment_service::read_model(&metrics, Url::parse(NO_READ_MODEL).unwrap(), &generated())
            .unwrap();
    let gauges = CopyGauges::new(&metrics);
    let router = reports::routes(read_model.clone())
        .route_layer(axum::middleware::from_fn(settlement_site::admit));
    let service = format!("http://{}", serve(router).await);
    let get = async |path: &str| {
        let answer = reqwest::Client::new()
            .get(format!("{service}{path}"))
            .header("x-jaypay-staff", "kim")
            .header("x-jaypay-staff-roles", VIEWER.0)
            .header("x-jaypay-staff-groups", VIEWER.1)
            .send()
            .await
            .unwrap();
        let status = answer.status();
        (status, answer.json::<Value>().await.unwrap())
    };

    for (_, path) in reports::routes_served() {
        let (status, answer) = get(path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(answer["error"], "READ_MODEL_NOT_ANSWERING");
    }
    for wrong in [
        "from=2026-12-08&to=2026-12-07",
        "from=2025-01-01&to=2026-12-07",
        "from=yesterday",
        "to=2026-02-30",
    ] {
        let (status, answer) = get(&format!("/settlement/reports/sales?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
        assert_eq!(answer["error"], "INVALID_RANGE");
    }
    for (path, wrong) in [
        ("/settlement/reports/sales", "merchantId=10••••42"),
        (
            "/settlement/reports/payables",
            "merchantId=1%27%20OR%20%271",
        ),
        ("/settlement/reports/settlement-times", "merchantId=1000042"),
    ] {
        let (status, answer) = get(&format!("{path}?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {wrong}");
        assert_eq!(answer["error"], "INVALID_MERCHANT");
    }

    gauges.report(Some(vec![("payment".to_owned(), 5, Some(1500))]));
    assert_eq!(
        series(&metrics, reports::READ_MODEL_ANSWERS),
        [format!("{} 1", reports::READ_MODEL_ANSWERS)]
    );
    assert_eq!(
        series(&metrics, reports::COPY_DURATION),
        [format!(
            "{}{{copy=\"payment\"}} 1.5",
            reports::COPY_DURATION
        )]
    );
    reports::watch_copies_once(&read_model, &gauges).await;
    assert_eq!(
        series(&metrics, reports::READ_MODEL_ANSWERS),
        [format!("{} 0", reports::READ_MODEL_ANSWERS)]
    );
    assert!(series(&metrics, reports::COPY_AGE).is_empty());
    assert!(series(&metrics, reports::COPY_DURATION).is_empty());
}

const READ_AT: i64 = 1_800_000_000;

fn copy_line(copy: &str, age: i64) -> String {
    serde_json::json!({
        "copy": copy,
        "copied_at": READ_AT - age,
        "last_tried_at": READ_AT - age,
        "next_try_at": READ_AT - age + 60,
        "failure": "",
        "took_milliseconds": 1500,
        "read_at": READ_AT,
        "started_at": READ_AT - 1000,
    })
    .to_string()
}

#[tokio::test]
async fn a_report_over_two_copies_is_as_of_the_older_one_and_ignores_the_copies_it_does_not_read() {
    let copies = [
        copy_line("ledger_entry", 30),
        copy_line("ledger_line", 20),
        copy_line("payment", 10),
        copy_line("payout", 200),
    ]
    .join("\n");
    let clickhouse = axum::Router::new().route(
        "/",
        axum::routing::post(move |asked: String| async move {
            if asked.contains("settlement.copies") {
                copies
            } else {
                String::new()
            }
        }),
    );
    let read_model = payment_service::read_model(
        &Metrics::default(),
        Url::parse(&format!("http://{}", serve(clickhouse).await)).unwrap(),
        &generated(),
    )
    .unwrap();
    let router =
        reports::routes(read_model).route_layer(axum::middleware::from_fn(settlement_site::admit));
    let service = format!("http://{}", serve(router).await);

    for (path, copied_at, age, state, read) in [
        ("sales", "2027-01-15T07:56:40Z", 200, "BEHIND", 2),
        ("settlement-times", "2027-01-15T07:59:50Z", 10, "CURRENT", 1),
        ("payables", "2027-01-15T07:59:30Z", 30, "CURRENT", 2),
        ("failed-payments", "2027-01-15T07:59:50Z", 10, "CURRENT", 1),
    ] {
        let answer = reqwest::Client::new()
            .get(format!("{service}/settlement/reports/{path}"))
            .header("x-jaypay-staff", "kim")
            .header("x-jaypay-staff-roles", VIEWER.0)
            .header("x-jaypay-staff-groups", VIEWER.1)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        let answer: Value = answer.json().await.unwrap();
        assert_eq!(answer["copiedAt"], copied_at, "{path}");
        assert_eq!(answer["ageSeconds"], age, "{path}");
        assert_eq!(answer["state"], state, "{path}");
        assert_eq!(answer["copies"].as_array().unwrap().len(), read, "{path}");
        assert_eq!(answer["rows"], serde_json::json!([]), "{path}");
    }
}

async fn as_role(postgres: &Postgres, role: &str, database: &str) -> PgPool {
    pool(
        &postgres
            .url
            .replace("jaypay@", &format!("{role}@"))
            .replace("/payment", &format!("/{database}")),
    )
    .await
}

async fn refused(pool: &PgPool, statement: &'static str) {
    let failure = sqlx::query(statement)
        .execute(pool)
        .await
        .expect_err(statement)
        .to_string();
    assert!(
        failure.contains("permission denied") || failure.contains("must be owner"),
        "{statement}: {failure}"
    );
}

#[tokio::test]
async fn the_account_of_clickhouse_reads_the_columns_of_the_reports_and_writes_nothing() {
    let (postgres, _, _, payment, _) = databases().await;
    sqlx::query(
        "INSERT INTO payment (fee_rate_basis_points, fee, franchise_id, payout, request_membership_id, \
         request_price, requested_at, request_id, payment_status) \
         VALUES (300, 30, 1000044, 970, 7001, 1000, now(), 'one', 'PAID')",
    )
    .execute(&payment)
    .await
    .unwrap();
    assert!(
        as_role_fails(&postgres, "clickhouse_payment").await,
        "the migration leaves an account that cannot log in until the stack sets its password"
    );
    may_log_in(&payment, true).await;
    let account = as_role(&postgres, "clickhouse_payment", "payment").await;

    let price: i64 = sqlx::query_scalar(
        "SELECT request_price FROM payment WHERE payment_status = 'PAID' AND fee = 30 \
         AND payout = 970 AND franchise_id = 1000044 AND refunded_amount = 0 AND refunded_fee = 0 \
         AND requested_at IS NOT NULL AND approved_at IS NULL AND settled_at IS NULL AND payment_id > 0",
    )
    .fetch_one(&account)
    .await
    .unwrap();
    assert_eq!(price, 1000);
    let payouts: i64 = sqlx::query_scalar(
        "SELECT count(payout_id) FROM payout WHERE merchant_id > 0 AND amount > 0 \
         AND payout_status = 'PAID' AND requested_at IS NOT NULL AND answered_at IS NOT NULL",
    )
    .fetch_one(&account)
    .await
    .unwrap();
    assert_eq!(payouts, 0);

    for statement in [
        "SELECT request_membership_id FROM payment",
        "SELECT request_id FROM payment",
        "SELECT * FROM payment",
        "SELECT bank_account_number FROM payout",
        "SELECT * FROM payout",
        "SELECT * FROM merchant",
        "SELECT * FROM refund",
        "SELECT * FROM merchant_api_key",
        "SELECT * FROM webhook_endpoint",
        "INSERT INTO payout (amount, merchant_id, requested_at, request_id, bank_account_number, bank_name, payout_status) \
         VALUES (1, 1, now(), 'mine', 'account', 'bank', 'PAID')",
        "UPDATE payment SET payment_status = 'SETTLED'",
        "UPDATE payment SET fee = 0",
        "DELETE FROM payment",
        "TRUNCATE payment",
        "CREATE TABLE mine (id bigint)",
        "ALTER TABLE payment ADD COLUMN mine bigint",
        "DROP TABLE payout",
        "CREATE ROLE another",
    ] {
        refused(&account, statement).await;
    }

    let other_database = as_role(&postgres, "clickhouse_payment", "money").await;
    for statement in ["SELECT * FROM ledger_line", "SELECT * FROM wallet"] {
        refused(&other_database, statement).await;
    }
}

async fn as_role_fails(postgres: &Postgres, role: &str) -> bool {
    PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&postgres.url.replace("jaypay@", &format!("{role}@")))
        .await
        .is_err()
}
