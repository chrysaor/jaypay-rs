use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    approval_book::APPROVAL_ALREADY_OPEN,
    body::{self, Sent},
    database::Database,
    instant::text,
    jobs::{Asked, INVALID_REQUEST_KEY, REQUEST_KEY_REUSED, request_key},
    paging::{KeyPage, Page},
    staff::{self, ReasonSent, staff_reason},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Refused, Rejection, answered, payout_batch::shown_work, single};
use crate::{
    adapter::{
        bank_balance::day_text,
        payout_batch::{
            recheck::{self, NotRechecked, Recheck, RecheckKept},
            release::{HoldKept, NotAsked, Releasable, Releases},
        },
        payout_progress::{self, OnTheStatement, Progress, Which},
    },
    domain::{CURRENCY, payout_batch::Unmet},
};

pub fn payout_progress_routes(database: Database, zone: BusinessZone) -> Router {
    let releases = Releases::new(database.clone(), zone);
    Router::new()
        .route("/ledger/payout-progress/batches", get(batches))
        .route(
            "/ledger/payout-progress/batches/{batchId}/payments",
            get(payments),
        )
        .route(
            "/ledger/payout-progress/batches/{batchId}/recheck",
            post(recheck_asked),
        )
        .route(
            "/ledger/payout-progress/batches/{batchId}/rechecks",
            get(rechecks),
        )
        .with_state(database.clone())
        .merge(
            Router::new()
                .route("/ledger/payout-progress/batches/{batchId}", get(batch))
                .route(
                    "/ledger/payout-progress/batches/{batchId}/hold-release",
                    post(release_asked),
                )
                .route(
                    "/ledger/payout-progress/batches/{batchId}/holds",
                    get(holds),
                )
                .with_state((database, releases)),
        )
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

async fn batch(
    State((database, releases)): State<(Database, Releases)>,
    uri: Uri,
    Path(id): Path<String>,
) -> Response {
    let answer = async {
        let batch_id = batch_named(&id)?;
        let (batch, statement) = payout_progress::one(&database, batch_id)
            .await
            .map_err(not_read)?
            .ok_or_else(not_found)?;
        let release = releases.releasable(batch_id).await.map_err(not_read)?;
        Ok(json!({
            "batch": shown(&batch),
            "statement": statement.map(|steps| steps.iter().map(shown_step).collect::<Vec<_>>()),
            "release": release.as_ref().and_then(shown_releasable),
        }))
    };
    answered(uri.path(), answer.await)
}

fn shown_releasable(release: &Releasable) -> Option<Value> {
    (release.open_holds > 0 || release.asked.is_some()).then(|| {
        json!({
            "holds": release.open_holds,
            "throughHold": release.last_hold,
            "unmet": names(&release.unmet),
            "closesAs": release.closes_as,
            "statementsThrough": release.statements_through.map(|day| day.to_string()),
            "asked": release.asked.as_ref().map(|asked| json!({
                "approvalId": asked.approval_id,
                "throughHold": asked.through_hold,
                "status": asked.status,
                "askedAt": text(asked.asked_at),
            })),
        })
    })
}

fn names(unmet: &[Unmet]) -> Vec<&'static str> {
    unmet.iter().map(|unmet| unmet.name()).collect()
}

async fn release_asked(
    State((database, releases)): State<(Database, Releases)>,
    uri: Uri,
    Path(id): Path<String>,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let answer = async {
        let sent: RecheckSent = body::read(&headers, &sent)
            .map_err(|refused| Refused::Answered(Box::new(refused.answer(uri.path()))))?;
        let batch_id = batch_named(&id)?;
        let reason = staff_reason(sent.reason, &headers).map_err(Refused::Answered)?;
        let request_key = request_key(sent.request_key).ok_or_else(|| {
            Refused::Answered(Box::new(
                INVALID_REQUEST_KEY.answer(StatusCode::BAD_REQUEST),
            ))
        })?;
        let asked = Asked {
            request_key: &request_key,
            reason: &reason,
        };
        let kept = match releases
            .ask(batch_id, asked)
            .await
            .map_err(|failure| release_not_kept(&failure))?
        {
            Ok(kept) => kept,
            Err(why) => {
                tracing::info!(%batch_id, staff = reason.staff, refused = ?why, "A release of the holds of a payout batch was refused");
                return Err(not_asked(why));
            }
        };
        let (batch, _) = payout_progress::one(&database, batch_id)
            .await
            .map_err(not_read)?
            .ok_or_else(not_found)?;
        Ok(json!({
            "release": {
                "releaseId": kept.release_id,
                "approvalId": kept.approval_id,
                "throughHold": kept.through_hold,
                "requestKey": request_key,
                "askedAt": text(kept.asked_at),
            },
            "batch": shown(&batch),
        }))
    };
    match answer.await {
        Ok(kept) => (StatusCode::ACCEPTED, Json(kept)).into_response(),
        Err(refused) => refused.answer(uri.path()),
    }
}

fn release_not_kept(failure: &sqlx::Error) -> Refused {
    jaypay_common::database::noted(failure);
    tracing::warn!(error = %failure, "A release of the holds of a payout batch was not kept, and the same request can be sent again");
    Refused::Unavailable(Rejection::new(
        "PAYOUT_HOLD_RELEASE_NOT_KEPT",
        "It is not known whether the request to release the holds was kept. Send the same request again.",
    ))
}

fn not_asked(why: NotAsked) -> Refused {
    match why {
        NotAsked::Unknown => not_found(),
        NotAsked::NotHeld => Refused::Conflict(Rejection::new(
            "PAYOUT_BATCH_NOT_HELD",
            "No hold for what the bank said is open on this payout batch, so there is nothing to release. A hold for stopped payments ends by a recheck.",
        )),
        NotAsked::Unmet {
            unmet,
            statements_through,
        } => Refused::Answered(Box::new(
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "PAYOUT_HOLD_NOT_RELEASABLE",
                    "message": "The ledger cannot prove what a release needs, so the holds stay. Read unmet, mend what it names and ask again.",
                    "unmet": names(&unmet),
                    "statementsThrough": statements_through.map(|day| day.to_string()),
                })),
            )
                .into_response(),
        )),
        NotAsked::KeyOfAnotherRequest => {
            Refused::Answered(Box::new(REQUEST_KEY_REUSED.answer(StatusCode::CONFLICT)))
        }
        NotAsked::AlreadyAsked(_) => {
            Refused::Answered(Box::new(APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT)))
        }
    }
}

async fn holds(
    State((_, releases)): State<(Database, Releases)>,
    uri: Uri,
    Path(id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let page = Page::asked(&pairs).map_err(Refused::Answered)?;
        let listed = releases
            .holds(batch_named(&id)?, &page)
            .await
            .map_err(not_read)?
            .ok_or_else(not_found)?;
        let names_staff = staff::names_staff(&headers);
        Ok(json!({
            "holds": listed.items.iter().map(|hold| shown_hold(hold, names_staff)).collect::<Vec<_>>(),
            "nextBefore": listed.next_before,
        }))
    };
    answered(uri.path(), answer.await)
}

fn shown_hold(hold: &HoldKept, names_staff: bool) -> Value {
    json!({
        "number": hold.hold_number,
        "since": text(hold.recorded_at),
        "reason": hold.held_because,
        "toldKind": hold.told_kind,
        "toldNumber": hold.told_number.map(|number| number.to_string()),
        "toldHold": hold.told_hold,
        "endedAt": hold.ended_at.map(text),
        "endedBecause": hold.ended_because,
        "release": hold.approval_id.map(|approval_id| json!({
            "approvalId": approval_id,
            "throughHold": hold.through_hold,
            "requestedBy": names_staff.then_some(&hold.requested_by),
            "approvedBy": names_staff.then_some(&hold.approved_by),
        })),
    })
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecheckSent {
    #[serde(default)]
    request_key: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

async fn recheck_asked(
    State(database): State<Database>,
    uri: Uri,
    Path(id): Path<String>,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let answer = async {
        let sent: RecheckSent = body::read(&headers, &sent)
            .map_err(|refused| Refused::Answered(Box::new(refused.answer(uri.path()))))?;
        let batch_id = batch_named(&id)?;
        let reason = staff_reason(sent.reason, &headers).map_err(Refused::Answered)?;
        let request_key = request_key(sent.request_key).ok_or_else(|| {
            Refused::Answered(Box::new(
                INVALID_REQUEST_KEY.answer(StatusCode::BAD_REQUEST),
            ))
        })?;
        let asked = Asked {
            request_key: &request_key,
            reason: &reason,
        };
        let kept = match recheck::recheck(&database, batch_id, asked)
            .await
            .map_err(|failure| not_rechecked(&failure))?
        {
            Ok(kept) => kept,
            Err(why) => {
                tracing::info!(%batch_id, staff = reason.staff, refused = ?why, "A recheck of a payout batch was refused");
                return Err(refused(why));
            }
        };
        tracing::info!(
            %batch_id,
            recheck_id = kept.recheck_id,
            work = kept.kind,
            staff = kept.staff,
            "A staff member had a stopped payout batch checked again from its first payment"
        );
        let (batch, _) = payout_progress::one(&database, batch_id)
            .await
            .map_err(not_read)?
            .ok_or_else(not_found)?;
        Ok(json!({ "recheck": shown_recheck(&kept, true), "batch": shown(&batch) }))
    };
    answered(uri.path(), answer.await)
}

fn not_rechecked(failure: &sqlx::Error) -> Refused {
    jaypay_common::database::noted(failure);
    tracing::warn!(error = %failure, "A recheck of a payout batch was not kept, and the same request can be sent again");
    Refused::Unavailable(Rejection::new(
        "PAYOUT_RECHECK_NOT_KEPT",
        "It is not known whether the recheck was kept. Send the same request again.",
    ))
}

fn refused(why: NotRechecked) -> Refused {
    match why {
        NotRechecked::Unknown => not_found(),
        NotRechecked::NotStopped => Refused::Conflict(Rejection::new(
            "PAYOUT_BATCH_NOT_STOPPED",
            "Nothing of this payout batch is stopped, so there is nothing to check again. Read the batch again.",
        )),
        NotRechecked::KeyOfAnotherRequest => {
            Refused::Answered(Box::new(REQUEST_KEY_REUSED.answer(StatusCode::CONFLICT)))
        }
    }
}

async fn rechecks(
    State(database): State<Database>,
    uri: Uri,
    Path(id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let page = Page::asked(&pairs).map_err(Refused::Answered)?;
        let listed = recheck::rechecks(&database, batch_named(&id)?, &page)
            .await
            .map_err(not_read)?
            .ok_or_else(not_found)?;
        let names_staff = staff::names_staff(&headers);
        Ok(json!({
            "rechecks": listed.items.iter().map(|kept| shown_kept(kept, names_staff)).collect::<Vec<_>>(),
            "nextBefore": listed.next_before,
        }))
    };
    answered(uri.path(), answer.await)
}

fn shown_recheck(kept: &Recheck, names_staff: bool) -> Value {
    json!({
        "recheckId": kept.recheck_id,
        "kind": kept.kind,
        "requestKey": kept.request_key,
        "staff": names_staff.then_some(&kept.staff),
        "reasonCode": kept.reason_code,
        "reason": kept.reason,
        "reference": kept.reference,
        "askedAt": text(kept.asked_at),
        "stoppedAt": text(kept.stopped_at),
        "stoppedBecause": kept.stopped_because,
        "stoppedAtPayment": kept.stopped_at_payment.map(|payment| payment.to_string()),
        "payments": kept.payments,
        "amount": kept.amount,
    })
}

fn shown_kept(kept: &RecheckKept, names_staff: bool) -> Value {
    let mut shown = shown_recheck(&kept.recheck, names_staff);
    shown["outcome"] = json!(kept.outcome().name());
    shown["heldSince"] = json!(kept.held_since.map(text));
    shown["holdEndedAt"] = json!(kept.hold_ended_at.map(text));
    shown
}

fn shown(batch: &Progress) -> Value {
    let reached = batch.reached();
    let (stage, since) = reached.stage();
    json!({
        "batchId": batch.batch_id.to_string(),
        "merchantId": batch.merchant_id.to_string(),
        "currency": CURRENCY,
        "payoutDay": day_text(batch.payout_day),
        "payments": batch.of_payments,
        "amount": batch.of_amount,
        "stage": stage.name(),
        "since": text(since),
        "stuck": reached.is_stuck(),
        "takenAgain": batch.taken_again,
        "merchantWaitsFor": batch.merchant_waits_for,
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
            "since": text(held.since), "number": held.number, "reason": held.because,
            "toldKind": held.told_kind,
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
