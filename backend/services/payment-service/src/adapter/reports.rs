use std::{
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    error::Refusal,
    http_client::{HttpClient, Method, Unanswered, Url},
    instant,
    metrics::Metrics,
};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::time::sleep;
use tracing::warn;

use crate::domain::report::{
    BEHIND_AFTER, COPIED_EVERY, Copy, Days, MOST_ROWS, as_of, day_text, domain_asked,
    merchant_asked,
};

pub const URL: &str = "SETTLEMENT_READ_MODEL_URL";
pub const PASSWORD: &str = "SETTLEMENT_READ_MODEL_PASSWORD";
pub const USER: &str = "settlement_site";
pub const WATCH_EVERY: Duration = Duration::from_secs(15);
pub const ANSWER_WITHIN: Duration = Duration::from_secs(15);

pub const READ_MODEL_ANSWERS: &str = "jaypay_settlement_read_model_answers";
pub const READ_MODEL_ANSWERS_HELP: &str =
    "1 when ClickHouse answered the last read of the state of its copies, 0 when it did not";
pub const COPY_AGE: &str = "jaypay_settlement_copy_age_seconds";
pub const COPY_DURATION: &str = "jaypay_settlement_copy_duration_seconds";
pub const COPY_DURATION_HELP: &str =
    "Seconds the last copy of the table from PostgreSQL that succeeded took, at the last read";
pub const COPY_AGE_HELP: &str = "Seconds since ClickHouse last copied the table from PostgreSQL, or since ClickHouse started when it has not copied it yet, at the last read";

pub const READ_MODEL_NOT_ANSWERING: Refusal = Refusal {
    error: "READ_MODEL_NOT_ANSWERING",
    message: "ClickHouse, which holds the copies the reports read, did not answer. Nothing in PostgreSQL is affected.",
};

pub const COPY_NOT_READY: Refusal = Refusal {
    error: "COPY_NOT_READY",
    message: "ClickHouse has not copied a table of this report from PostgreSQL yet. The state of the copies says why.",
};

pub const INVALID_RANGE: Refusal = Refusal {
    error: "INVALID_RANGE",
    message: "from and to are days as YYYY-MM-DD in UTC, from not after to and at most 366 days apart.",
};

pub const INVALID_MERCHANT: Refusal = Refusal {
    error: "INVALID_MERCHANT",
    message: "merchantId is the whole member number of a merchant.",
};

pub const INVALID_DOMAIN: Refusal = Refusal {
    error: "INVALID_DOMAIN",
    message: "domain is one of TOP_UP, PAYMENT, REFUND, PAYOUT, REMITTANCE, WITHDRAWAL, ADJUSTMENT, BANK and OTHER, and only the report by domain takes it.",
};

pub struct Report {
    pub path: &'static str,
    pub views: &'static [&'static str],
    pub copies: &'static [&'static str],
    pub by_merchant: bool,
    pub by_domain: bool,
    pub sql: &'static str,
}

pub const COPIES_PATH: &str = "/settlement/reports/copies";

pub const REPORTS: [Report; 5] = [
    Report {
        path: "/settlement/reports/sales",
        views: &["sales_by_merchant_and_day"],
        copies: &["payment", "old_payout", "payout_batch"],
        by_merchant: true,
        by_domain: false,
        sql: "SELECT toString(merchant_id) AS merchantId, toString(day) AS day, payments, sales, fees, \
              refunded, fees_given_back AS feesGivenBack, payouts, paid_out AS paidOut \
              FROM settlement.sales_by_merchant_and_day AS answer \
              WHERE answer.day >= {from:Date} AND answer.day <= {to:Date} \
              AND ({merchant:String} = '' OR toString(merchant_id) = {merchant:String}) \
              ORDER BY answer.day DESC, answer.merchant_id LIMIT {rows:UInt32} FORMAT JSONEachRow",
    },
    Report {
        path: "/settlement/reports/settlement-times",
        views: &["settlement_time_by_day"],
        copies: &["payment"],
        by_merchant: false,
        by_domain: false,
        sql: "SELECT toString(day) AS day, payments, total_seconds AS totalSeconds, \
              median_seconds AS medianSeconds, p95_seconds AS p95Seconds, \
              longest_seconds AS longestSeconds \
              FROM settlement.settlement_time_by_day AS answer \
              WHERE answer.day >= {from:Date} AND answer.day <= {to:Date} AND {merchant:String} = '' \
              ORDER BY answer.day DESC LIMIT {rows:UInt32} FORMAT JSONEachRow",
    },
    Report {
        path: "/settlement/reports/payables",
        views: &["payables_by_day", "payables_by_merchant_and_day"],
        copies: &["ledger_entry", "ledger_line"],
        by_merchant: true,
        by_domain: false,
        sql: "SELECT toString(answer.day) AS day, change, balance FROM ( \
              SELECT day, change, balance FROM settlement.payables_by_day \
              WHERE {merchant:String} = '' \
              UNION ALL \
              SELECT day, change, balance FROM settlement.payables_by_merchant_and_day \
              WHERE {merchant:String} != '' AND merchant_id = {merchant:String}) AS answer \
              WHERE answer.day >= {from:Date} AND answer.day <= {to:Date} \
              ORDER BY answer.day DESC LIMIT {rows:UInt32} FORMAT JSONEachRow",
    },
    Report {
        path: "/settlement/reports/failed-payments",
        views: &["failed_payments_by_merchant_and_day"],
        copies: &["payment"],
        by_merchant: true,
        by_domain: false,
        sql: "SELECT toString(merchant_id) AS merchantId, toString(day) AS day, payments, failed, \
              failed_amount AS failedAmount \
              FROM settlement.failed_payments_by_merchant_and_day AS answer \
              WHERE failed > 0 AND answer.day >= {from:Date} AND answer.day <= {to:Date} \
              AND ({merchant:String} = '' OR toString(merchant_id) = {merchant:String}) \
              ORDER BY answer.day DESC, answer.merchant_id LIMIT {rows:UInt32} FORMAT JSONEachRow",
    },
    Report {
        path: "/settlement/reports/by-domain",
        views: &["ledger_by_domain_and_day"],
        copies: &["ledger_entry", "ledger_line"],
        by_merchant: false,
        by_domain: true,
        sql: "SELECT toString(day) AS day, domain, entries, amount \
              FROM settlement.ledger_by_domain_and_day AS answer \
              WHERE answer.day >= {from:Date} AND answer.day <= {to:Date} AND {merchant:String} = '' \
              AND ({domain:String} = '' OR answer.domain = {domain:String}) \
              ORDER BY answer.day DESC, answer.domain LIMIT {rows:UInt32} FORMAT JSONEachRow",
    },
];

const COPIES_SQL: &str = "SELECT copy, toUnixTimestamp(copied_at) AS copied_at, \
     toUnixTimestamp(last_tried_at) AS last_tried_at, toUnixTimestamp(next_try_at) AS next_try_at, \
     failure, copy_took_milliseconds AS took_milliseconds, toUnixTimestamp(read_at) AS read_at, toUnixTimestamp(started_at) AS started_at \
     FROM settlement.copies ORDER BY copy FORMAT JSONEachRow";

pub fn routes_served() -> Vec<(&'static str, &'static str)> {
    std::iter::once(("GET", COPIES_PATH))
        .chain(REPORTS.iter().map(|report| ("GET", report.path)))
        .collect()
}

#[derive(Debug)]
pub enum NotAnswered {
    Unanswered(Unanswered),
    Refused { status: StatusCode, said: String },
    Unreadable(String),
}

impl fmt::Display for NotAnswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unanswered(error) => write!(f, "{error}"),
            Self::Refused { status, said } => write!(f, "ClickHouse answered {status}: {said}"),
            Self::Unreadable(error) => {
                write!(f, "the answer of ClickHouse is not readable: {error}")
            }
        }
    }
}

#[derive(Deserialize)]
struct CopyRow {
    copy: String,
    copied_at: Option<i64>,
    last_tried_at: Option<i64>,
    next_try_at: Option<i64>,
    failure: String,
    took_milliseconds: Option<u64>,
    read_at: i64,
    started_at: i64,
}

fn instant_of(seconds: i64) -> Result<OffsetDateTime, NotAnswered> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .map_err(|error| NotAnswered::Unreadable(error.to_string()))
}

fn first_line(text: &str) -> Option<String> {
    let line = text.lines().next().unwrap_or_default().trim();
    (!line.is_empty()).then(|| line.chars().take(300).collect())
}

impl CopyRow {
    fn copy(self) -> Result<Copy, NotAnswered> {
        Ok(Copy {
            name: self.copy,
            copied_at: self.copied_at.map(instant_of).transpose()?,
            last_tried_at: self.last_tried_at.map(instant_of).transpose()?,
            next_try_at: self.next_try_at.map(instant_of).transpose()?,
            failure: first_line(&self.failure),
            took_milliseconds: self.took_milliseconds.filter(|_| self.copied_at.is_some()),
            read_at: instant_of(self.read_at)?,
            waiting_since: instant_of(self.started_at)?,
        })
    }
}

#[derive(Clone)]
pub struct ReadModel {
    client: HttpClient,
    url: Url,
    password: Arc<str>,
}

impl ReadModel {
    pub fn new(client: HttpClient, url: Url, password: &str) -> Self {
        Self {
            client,
            url,
            password: Arc::from(password),
        }
    }

    async fn lines<T: for<'a> Deserialize<'a>>(
        &self,
        sql: &'static str,
        parameters: &[(&str, String)],
    ) -> Result<Vec<T>, NotAnswered> {
        let reply = self
            .client
            .exchange(Method::POST, &self.url, "/", &[], |request| {
                request
                    .header("X-ClickHouse-User", USER)
                    .header("X-ClickHouse-Key", &*self.password)
                    .query(parameters)
                    .body(sql)
            })
            .await
            .map_err(NotAnswered::Unanswered)?;
        let text = String::from_utf8_lossy(&reply.body);
        if !reply.status.is_success() {
            return Err(NotAnswered::Refused {
                status: reply.status,
                said: first_line(&text).unwrap_or_default(),
            });
        }
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line)
                    .map_err(|error| NotAnswered::Unreadable(error.to_string()))
            })
            .collect()
    }

    pub async fn copies(&self) -> Result<Vec<Copy>, NotAnswered> {
        self.lines::<CopyRow>(COPIES_SQL, &[])
            .await?
            .into_iter()
            .map(CopyRow::copy)
            .collect()
    }

    pub async fn rows(
        &self,
        report: &Report,
        days: Days,
        merchant: &str,
        domain: &str,
    ) -> Result<Vec<Value>, NotAnswered> {
        let mut parameters = vec![
            ("param_from", day_text(days.from)),
            ("param_to", day_text(days.to)),
            ("param_merchant", merchant.to_owned()),
            ("param_rows", (MOST_ROWS + 1).to_string()),
        ];
        if report.by_domain {
            parameters.push(("param_domain", domain.to_owned()));
        }
        self.lines(report.sql, &parameters).await
    }
}

type AgesOfCopies = Option<Vec<(String, i64, Option<u64>)>>;

#[derive(Clone, Debug, Default)]
pub struct CopyGauges(Arc<Mutex<AgesOfCopies>>);

impl CopyGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub fn report(&self, ages: AgesOfCopies) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = ages;
    }
}

impl Collector for CopyGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let read = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ConstGauge::new(i64::from(read.is_some())).encode(encoder.encode_descriptor(
            READ_MODEL_ANSWERS,
            READ_MODEL_ANSWERS_HELP,
            None,
            MetricType::Gauge,
        )?)?;
        let Some(ages) = read.as_ref().filter(|ages| !ages.is_empty()) else {
            return Ok(());
        };
        let mut family =
            encoder.encode_descriptor(COPY_AGE, COPY_AGE_HELP, None, MetricType::Gauge)?;
        for (copy, age, _) in ages {
            ConstGauge::new(*age).encode(family.encode_family(&[("copy", copy.as_str())])?)?;
        }
        if ages.iter().all(|(_, _, took)| took.is_none()) {
            return Ok(());
        }
        let mut family = encoder.encode_descriptor(
            COPY_DURATION,
            COPY_DURATION_HELP,
            None,
            MetricType::Gauge,
        )?;
        for (copy, _, took) in ages {
            if let Some(milliseconds) = took {
                ConstGauge::new(*milliseconds as f64 / 1000.0)
                    .encode(family.encode_family(&[("copy", copy.as_str())])?)?;
            }
        }
        Ok(())
    }
}

pub async fn watch_copies_once(read_model: &ReadModel, gauges: &CopyGauges) {
    match read_model.copies().await {
        Ok(copies) => gauges.report(Some(
            copies
                .iter()
                .map(|copy| {
                    (
                        copy.name.clone(),
                        copy.age_seconds(),
                        copy.took_milliseconds,
                    )
                })
                .collect(),
        )),
        Err(error) => {
            warn!(%error, "ClickHouse did not answer for the state of the copies of settlement");
            gauges.report(None);
        }
    }
}

pub async fn watch_copies_every(read_model: ReadModel, gauges: CopyGauges, every: Duration) {
    loop {
        watch_copies_once(&read_model, &gauges).await;
        sleep(every).await;
    }
}

fn copy_json(copy: &Copy) -> Value {
    json!({
        "copy": copy.name,
        "state": copy.state().as_str(),
        "copiedAt": copy.copied_at.map(instant::text),
        "ageSeconds": copy.age_seconds(),
        "lastTriedAt": copy.last_tried_at.map(instant::text),
        "nextTryAt": copy.next_try_at.map(instant::text),
        "failure": copy.failure,
        "tookMilliseconds": copy.took_milliseconds,
    })
}

fn not_answering(error: NotAnswered, path: &str) -> Response {
    warn!(%error, path, "ClickHouse did not answer a report of the settlement site");
    READ_MODEL_NOT_ANSWERING.answer(StatusCode::SERVICE_UNAVAILABLE)
}

async fn copies(State(read_model): State<ReadModel>) -> Response {
    match read_model.copies().await {
        Ok(copies) => Json(json!({
            "copiedEverySeconds": COPIED_EVERY.as_secs(),
            "behindAfterSeconds": BEHIND_AFTER.as_secs(),
            "copies": copies.iter().map(copy_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(error) => not_answering(error, COPIES_PATH),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    from: Option<String>,
    to: Option<String>,
    merchant_id: Option<String>,
    domain: Option<String>,
}

async fn report(read_model: &ReadModel, report: &'static Report, asked: Asked) -> Response {
    let today = OffsetDateTime::now_utc().date();
    let Some(days) = Days::asked(asked.from.as_deref(), asked.to.as_deref(), today) else {
        return INVALID_RANGE.answer(StatusCode::BAD_REQUEST);
    };
    let merchant = match merchant_asked(asked.merchant_id.as_deref()) {
        Some(merchant) if report.by_merchant || merchant.is_empty() => merchant,
        _ => return INVALID_MERCHANT.answer(StatusCode::BAD_REQUEST),
    };
    let domain = match domain_asked(asked.domain.as_deref()) {
        Some(domain) if report.by_domain || domain.is_empty() => domain,
        _ => return INVALID_DOMAIN.answer(StatusCode::BAD_REQUEST),
    };
    let copies = match read_model.copies().await {
        Ok(copies) => copies,
        Err(error) => return not_answering(error, report.path),
    };
    let read: Vec<Copy> = copies
        .into_iter()
        .filter(|copy| report.copies.contains(&copy.name.as_str()))
        .collect();
    let Some(as_of) = as_of(&read).filter(|_| read.len() == report.copies.len()) else {
        return COPY_NOT_READY.answer(StatusCode::SERVICE_UNAVAILABLE);
    };
    let mut rows = match read_model.rows(report, days, &merchant, &domain).await {
        Ok(rows) => rows,
        Err(error) => return not_answering(error, report.path),
    };
    let truncated = rows.len() > MOST_ROWS;
    rows.truncate(MOST_ROWS);
    Json(json!({
        "copiedAt": instant::text(as_of.copied_at),
        "ageSeconds": as_of.age_seconds,
        "state": as_of.state.as_str(),
        "copies": read.iter().map(copy_json).collect::<Vec<_>>(),
        "from": day_text(days.from),
        "to": day_text(days.to),
        "truncated": truncated,
        "rows": rows,
    }))
    .into_response()
}

async fn sales(State(read_model): State<ReadModel>, Query(asked): Query<Asked>) -> Response {
    report(&read_model, &REPORTS[0], asked).await
}

async fn settlement_times(
    State(read_model): State<ReadModel>,
    Query(asked): Query<Asked>,
) -> Response {
    report(&read_model, &REPORTS[1], asked).await
}

async fn payables(State(read_model): State<ReadModel>, Query(asked): Query<Asked>) -> Response {
    report(&read_model, &REPORTS[2], asked).await
}

async fn failed_payments(
    State(read_model): State<ReadModel>,
    Query(asked): Query<Asked>,
) -> Response {
    report(&read_model, &REPORTS[3], asked).await
}

async fn by_domain(State(read_model): State<ReadModel>, Query(asked): Query<Asked>) -> Response {
    report(&read_model, &REPORTS[4], asked).await
}

pub fn routes(read_model: ReadModel) -> Router {
    Router::new()
        .route(COPIES_PATH, get(copies))
        .route(REPORTS[0].path, get(sales))
        .route(REPORTS[1].path, get(settlement_times))
        .route(REPORTS[2].path, get(payables))
        .route(REPORTS[3].path, get(failed_payments))
        .route(REPORTS[4].path, get(by_domain))
        .with_state(read_model)
}
