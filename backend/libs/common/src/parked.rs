use std::{sync::Arc, time::Duration};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use prometheus_client::metrics::gauge::Gauge;
use serde::Serialize;
use time::OffsetDateTime;
use tokio::time::sleep;
use tracing::warn;

use crate::{
    consumer::{Handler, Refused},
    database::Database,
    error::{JsonBody, Refusal, default_error},
    instant::text_in_millis,
    paging::{self, Mark, MarkId, QueuePage},
    staff::{self, ReasonSent, StaffReason},
};

pub const PARKED_RECORDS: &str = "jaypay_kafka_parked_records";
pub const PARKED_RECORDS_HELP: &str = "Records a Kafka reader of this service parked because their handler does not take them, and that nobody processed again or closed yet";
pub const COUNT_EVERY: Duration = Duration::from_secs(30);
pub const LISTED: i64 = 100;
pub const PROCESSED: &str = "PROCESSED";
pub const CLOSED: &str = "CLOSED";

const RECORD_NOT_PARKED: Refusal = Refusal {
    error: "RECORD_NOT_PARKED",
    message: "No record of this partition and offset was parked.",
};

const RECORD_NOT_OPEN: Refusal = Refusal {
    error: "RECORD_NOT_OPEN",
    message: "This parked record was processed again or closed before.",
};

const RECORD_STILL_REFUSED: Refusal = Refusal {
    error: "RECORD_STILL_REFUSED",
    message: "The handler still does not take this record. Its row holds the new error.",
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parked {
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
    pub value: Option<Vec<u8>>,
    pub error: String,
    pub tries: i32,
    pub parked_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordKey {
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
}

impl MarkId for RecordKey {
    fn written(&self) -> String {
        format!("{}.{}.{}", self.partition, self.offset, self.topic)
    }

    fn read(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, '.');
        let partition = parts.next()?.parse().ok()?;
        let offset = parts.next()?.parse().ok()?;
        let topic = parts.next().filter(|topic| !topic.is_empty())?;
        Some(Self {
            topic: topic.to_owned(),
            partition,
            offset,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParkedList {
    pub count: i64,
    pub oldest: Vec<Parked>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    Ended,
    StillRefused,
    NotOpen,
    Unknown,
}

#[derive(Clone)]
pub struct ParkedRecords {
    database: Database,
    group: &'static str,
}

type Row = (
    String,
    i32,
    i64,
    Option<Vec<u8>>,
    String,
    i32,
    OffsetDateTime,
);

impl ParkedRecords {
    pub fn new(database: Database, group: &'static str) -> Self {
        Self { database, group }
    }

    pub async fn open(&self) -> Result<ParkedList, sqlx::Error> {
        self.page(None, LISTED).await
    }

    pub async fn page(
        &self,
        after: Option<&Mark<RecordKey>>,
        limit: i64,
    ) -> Result<ParkedList, sqlx::Error> {
        let mut connection = self.database.acquire().await?;
        let count = sqlx::query_scalar(
            "SELECT count(*) FROM kafka_parked_record WHERE consumer_group = $1 AND ended_at IS NULL",
        )
        .bind(self.group)
        .fetch_one(&mut *connection)
        .await?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT topic, kafka_partition, kafka_offset, record_value, error, tries, parked_at \
             FROM kafka_parked_record WHERE consumer_group = $1 AND ended_at IS NULL \
             AND ($2::timestamptz IS NULL \
                  OR (parked_at, topic, kafka_partition, kafka_offset) > ($2, $3, $4, $5)) \
             ORDER BY parked_at, topic, kafka_partition, kafka_offset LIMIT $6",
        )
        .bind(self.group)
        .bind(after.map(|mark| mark.since))
        .bind(after.map(|mark| mark.id.topic.as_str()))
        .bind(after.map(|mark| mark.id.partition))
        .bind(after.map(|mark| mark.id.offset))
        .bind(limit)
        .fetch_all(&mut *connection)
        .await?;
        Ok(ParkedList {
            count,
            oldest: rows
                .into_iter()
                .map(
                    |(topic, partition, offset, value, error, tries, parked_at)| Parked {
                        topic,
                        partition,
                        offset,
                        value,
                        error,
                        tries,
                        parked_at,
                    },
                )
                .collect(),
        })
    }

    pub async fn process_again<H: Handler>(
        &self,
        handler: &H,
        topic: &str,
        partition: i32,
        offset: i64,
        by: &StaffReason,
    ) -> Result<Ending, sqlx::Error> {
        let mut transaction = self.database.begin().await?;
        let Some(value) = self
            .locked(&mut transaction, topic, partition, offset)
            .await?
        else {
            return self.missing(topic, partition, offset).await;
        };
        match handler.handle(value.as_deref()).await {
            Ok(()) => {
                self.end(&mut transaction, topic, partition, offset, PROCESSED, by)
                    .await?;
                transaction.commit().await?;
                Ok(Ending::Ended)
            }
            Err(refused) => {
                let error = match refused {
                    Refused::Never(error) => error,
                    Refused::Later => "The handler asked to get the record again later".to_owned(),
                };
                sqlx::query(
                    "UPDATE kafka_parked_record SET tries = tries + 1, error = $5 \
                     WHERE consumer_group = $1 AND topic = $2 AND kafka_partition = $3 AND kafka_offset = $4",
                )
                .bind(self.group)
                .bind(topic)
                .bind(partition)
                .bind(offset)
                .bind(error)
                .execute(&mut *transaction)
                .await?;
                transaction.commit().await?;
                Ok(Ending::StillRefused)
            }
        }
    }

    pub async fn close(
        &self,
        topic: &str,
        partition: i32,
        offset: i64,
        by: &StaffReason,
    ) -> Result<Ending, sqlx::Error> {
        let mut transaction = self.database.begin().await?;
        if self
            .locked(&mut transaction, topic, partition, offset)
            .await?
            .is_none()
        {
            return self.missing(topic, partition, offset).await;
        }
        self.end(&mut transaction, topic, partition, offset, CLOSED, by)
            .await?;
        transaction.commit().await?;
        Ok(Ending::Ended)
    }

    async fn locked(
        &self,
        transaction: &mut sqlx::Transaction<'static, sqlx::Postgres>,
        topic: &str,
        partition: i32,
        offset: i64,
    ) -> Result<Option<Option<Vec<u8>>>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT record_value FROM kafka_parked_record \
             WHERE consumer_group = $1 AND topic = $2 AND kafka_partition = $3 AND kafka_offset = $4 \
             AND ended_at IS NULL FOR UPDATE",
        )
        .bind(self.group)
        .bind(topic)
        .bind(partition)
        .bind(offset)
        .fetch_optional(&mut **transaction)
        .await
    }

    async fn missing(
        &self,
        topic: &str,
        partition: i32,
        offset: i64,
    ) -> Result<Ending, sqlx::Error> {
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM kafka_parked_record \
             WHERE consumer_group = $1 AND topic = $2 AND kafka_partition = $3 AND kafka_offset = $4)",
        )
        .bind(self.group)
        .bind(topic)
        .bind(partition)
        .bind(offset)
        .fetch_one(&mut *self.database.acquire().await?)
        .await?;
        Ok(if known {
            Ending::NotOpen
        } else {
            Ending::Unknown
        })
    }

    async fn end(
        &self,
        transaction: &mut sqlx::Transaction<'static, sqlx::Postgres>,
        topic: &str,
        partition: i32,
        offset: i64,
        how: &str,
        by: &StaffReason,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE kafka_parked_record SET ended_at = now(), ended_how = $5, ended_by = $6, \
             ended_code = $7, ended_note = $8, ended_reference = $9 \
             WHERE consumer_group = $1 AND topic = $2 AND kafka_partition = $3 AND kafka_offset = $4",
        )
        .bind(self.group)
        .bind(topic)
        .bind(partition)
        .bind(offset)
        .bind(how)
        .bind(&by.staff)
        .bind(by.code)
        .bind(&by.note)
        .bind(by.reference.as_deref())
        .execute(&mut **transaction)
        .await?;
        Ok(())
    }
}

pub async fn count_every(records: ParkedRecords, gauge: Gauge, every: Duration) {
    loop {
        match records.open().await {
            Ok(list) => {
                gauge.set(list.count);
            }
            Err(failure) => {
                crate::database::noted(&failure);
                warn!(error = %failure, "Could not count the parked records");
            }
        }
        sleep(every).await;
    }
}

pub struct Reader<H> {
    records: ParkedRecords,
    handler: Arc<H>,
}

impl<H> Reader<H> {
    pub fn new(records: ParkedRecords, handler: Arc<H>) -> Arc<Self> {
        Arc::new(Self { records, handler })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ParkedView {
    topic: String,
    partition: i32,
    offset: i64,
    value: Option<String>,
    error: String,
    tries: i32,
    parked_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ParkedListView {
    count: i64,
    records: Vec<ParkedView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ParkedPageView {
    records: Vec<ParkedView>,
    next_after: Option<String>,
    total: i64,
}

fn view(parked: Parked) -> ParkedView {
    ParkedView {
        topic: parked.topic,
        partition: parked.partition,
        offset: parked.offset,
        value: parked
            .value
            .map(|value| String::from_utf8_lossy(&value).into_owned()),
        error: parked.error,
        tries: parked.tries,
        parked_at: text_in_millis(parked.parked_at),
    }
}

fn key(parked: &Parked) -> Mark<RecordKey> {
    Mark {
        since: parked.parked_at,
        id: RecordKey {
            topic: parked.topic.clone(),
            partition: parked.partition,
            offset: parked.offset,
        },
    }
}

pub async fn open<H: Handler>(
    State(reader): State<Arc<Reader<H>>>,
    uri: Uri,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    if paging::sends_no_page(&query) {
        return match reader.records.open().await {
            Ok(list) => Json(ParkedListView {
                count: list.count,
                records: list.oldest.into_iter().map(view).collect(),
            })
            .into_response(),
            Err(failure) => failed(&failure, &uri),
        };
    }
    let page = match QueuePage::<RecordKey>::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match reader
        .records
        .page(page.after.as_ref(), page.one_more())
        .await
    {
        Ok(list) => {
            let queued = page.cut(list.oldest, key);
            Json(ParkedPageView {
                records: queued.items.into_iter().map(view).collect(),
                next_after: queued.next_after,
                total: list.count,
            })
            .into_response()
        }
        Err(failure) => failed(&failure, &uri),
    }
}

fn failed(failure: &sqlx::Error, uri: &Uri) -> Response {
    crate::database::noted(failure);
    default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndedView {
    topic: String,
    partition: i32,
    offset: i64,
    ended_how: &'static str,
    ended_by: String,
}

fn ended(
    outcome: Result<Ending, sqlx::Error>,
    (topic, partition, offset): (String, i32, i64),
    how: &'static str,
    by: StaffReason,
    uri: &Uri,
) -> Response {
    match outcome {
        Ok(Ending::Ended) => Json(EndedView {
            topic,
            partition,
            offset,
            ended_how: how,
            ended_by: by.staff,
        })
        .into_response(),
        Ok(Ending::StillRefused) => RECORD_STILL_REFUSED.answer(StatusCode::CONFLICT),
        Ok(Ending::NotOpen) => RECORD_NOT_OPEN.answer(StatusCode::CONFLICT),
        Ok(Ending::Unknown) => RECORD_NOT_PARKED.answer(StatusCode::NOT_FOUND),
        Err(failure) => {
            crate::database::noted(&failure);
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

fn place(topic: String, partition: &str, offset: &str) -> Option<(String, i32, i64)> {
    Some((topic, partition.parse().ok()?, offset.parse().ok()?))
}

pub async fn process_again<H: Handler>(
    State(reader): State<Arc<Reader<H>>>,
    Path((topic, partition, offset)): Path<(String, String, String)>,
    uri: Uri,
    headers: HeaderMap,
    JsonBody(sent): JsonBody<ReasonSent>,
) -> Response {
    let Some(place) = place(topic, &partition, &offset) else {
        return RECORD_NOT_PARKED.answer(StatusCode::NOT_FOUND);
    };
    let by = match staff::staff_reason(sent, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let outcome = reader
        .records
        .process_again(reader.handler.as_ref(), &place.0, place.1, place.2, &by)
        .await;
    ended(outcome, place, PROCESSED, by, &uri)
}

pub async fn close<H: Handler>(
    State(reader): State<Arc<Reader<H>>>,
    Path((topic, partition, offset)): Path<(String, String, String)>,
    uri: Uri,
    headers: HeaderMap,
    JsonBody(sent): JsonBody<ReasonSent>,
) -> Response {
    let Some(place) = place(topic, &partition, &offset) else {
        return RECORD_NOT_PARKED.answer(StatusCode::NOT_FOUND);
    };
    let by = match staff::staff_reason(sent, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let outcome = reader.records.close(&place.0, place.1, place.2, &by).await;
    ended(outcome, place, CLOSED, by, &uri)
}
