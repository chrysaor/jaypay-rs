use axum::{
    Router,
    extract::{Path, Query, State},
    http::Uri,
    response::Response,
    routing::get,
};
use jaypay_common::{database::Database, instant::text, paging::KeyPage};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Refused, Rejection, answered, payout_batch::shown_work, single};
use crate::{
    adapter::{
        bank_balance::day_text,
        payout_progress::{self, OnTheStatement, Progress, Which},
    },
    domain::CURRENCY,
};

pub fn payout_progress_routes(database: Database) -> Router {
    Router::new()
        .route("/ledger/payout-progress/batches", get(batches))
        .route("/ledger/payout-progress/batches/{batchId}", get(batch))
        .route(
            "/ledger/payout-progress/batches/{batchId}/payments",
            get(payments),
        )
        .with_state(database)
}

fn not_read(failure: sqlx::Error) -> Refused {
    jaypay_common::database::noted(&failure);
    tracing::warn!(error = %failure, "The progress of the payout batches could not be read");
    Refused::Unavailable(Rejection::new(
        "PAYOUT_PROGRESS_NOT_READ",
        "The payout batches could not be read, so nothing is known about them. Ask again.",
    ))
}

fn not_found() -> Refused {
    Refused::NotFound(Rejection::new(
        "PAYOUT_BATCH_NOT_FOUND",
        "No payout batch and no draft of one has this id.",
    ))
}

fn batch_named(id: &str) -> Result<Uuid, Refused> {
    Uuid::parse_str(id).map_err(|_| not_found())
}

async fn batches(
    State(database): State<Database>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let which = match single(&pairs, "stuck") {
            Ok(None) => Which::Every,
            Ok(Some("true")) => Which::Stuck,
            _ => {
                return Err(Refused::from(Rejection::new(
                    "INVALID_BATCHES_ASKED",
                    "Send stuck at most once, as true: only the batches that nothing moves on are listed.",
                )));
            }
        };
        let page: KeyPage<Uuid> = KeyPage::asked(&pairs).map_err(Refused::Answered)?;
        let found = payout_progress::listed(&database, which, &page)
            .await
            .map_err(not_read)?;
        let listed = page.cut(found, |batch| batch.batch_id);
        Ok(json!({
            "batches": listed.items.iter().map(shown).collect::<Vec<_>>(),
            "nextAfter": listed.next_after,
        }))
    };
    answered(uri.path(), answer.await)
}

async fn batch(State(database): State<Database>, uri: Uri, Path(id): Path<String>) -> Response {
    let answer = async {
        let (batch, statement) = payout_progress::one(&database, batch_named(&id)?)
            .await
            .map_err(not_read)?
            .ok_or_else(not_found)?;
        Ok(json!({
            "batch": shown(&batch),
            "statement": statement.map(|steps| steps.iter().map(shown_step).collect::<Vec<_>>()),
        }))
    };
    answered(uri.path(), answer.await)
}

async fn payments(
    State(database): State<Database>,
    uri: Uri,
    Path(id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let page: KeyPage<i64> = KeyPage::asked(&pairs).map_err(Refused::Answered)?;
        let found = payout_progress::payments(&database, batch_named(&id)?, &page)
            .await
            .map_err(not_read)?
            .ok_or_else(not_found)?;
        let listed = page.cut(found, |payment| payment.payment_id);
        let payments: Vec<_> = listed
            .items
            .iter()
            .map(|payment| {
                json!({
                    "paymentId": payment.payment_id.to_string(),
                    "sent": payment.sent,
                    "state": payment.state,
                })
            })
            .collect();
        Ok(json!({ "payments": payments, "nextAfter": listed.next_after }))
    };
    answered(uri.path(), answer.await)
}

fn shown(batch: &Progress) -> Value {
    let (stage, since) = batch.reached().stage();
    json!({
        "batchId": batch.batch_id.to_string(),
        "merchantId": batch.merchant_id.to_string(),
        "currency": CURRENCY,
        "payoutDay": day_text(batch.payout_day),
        "payments": batch.of_payments,
        "amount": batch.of_amount,
        "stage": stage.name(),
        "since": text(since),
        "stuck": stage.is_stuck(),
        "draft": {
            "payments": batch.drafted_payments,
            "amount": batch.drafted_amount,
            "queuedAt": text(batch.queued_at),
            "servedAt": text(batch.served_at),
            "sealedAt": batch.sealed_at.map(text),
            "droppedAt": batch.dropped_at.map(text),
            "droppedBecause": batch.dropped_because,
            "emptiedAt": batch.emptied_at.map(text),
            "stoppedAt": batch.stopped_at.map(text),
            "stoppedBecause": batch.stopped_because,
            "stoppedAtPayment": batch.stopped_at_payment.map(|payment| payment.to_string()),
        },
        "madeAt": batch.made_at.map(text),
        "grantedAt": batch.granted_at.map(text),
        "closedAt": batch.closed_at.map(text),
        "closedAs": batch.closed_as,
        "ofTheAccount": batch.of_the_account,
        "transactionNumber": batch.transaction_number.map(|number| number.to_string()),
        "returnNumber": batch.return_number.map(|number| number.to_string()),
        "returnedAt": batch.returned_at.map(text),
        "held": batch.held.as_ref().map(|held| json!({
            "since": text(held.since), "reason": held.because, "toldKind": held.told_kind,
            "toldNumber": held.told_number.map(|number| number.to_string()),
        })),
        "work": batch.work.iter().map(shown_work).collect::<Vec<_>>(),
    })
}

fn shown_step(step: &OnTheStatement) -> Value {
    json!({
        "step": step.step,
        "state": step.state.name(),
        "day": step.day.map(day_text),
    })
}
