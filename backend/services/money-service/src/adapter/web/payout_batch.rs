use std::{collections::HashSet, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State, rejection::QueryRejection},
    http::StatusCode,
    routing::{get, post},
};
use jaypay_business_zone::BusinessZone;
use jaypay_common::{body::Whole, database::Database, instant::text, staff};
use jaypay_id::PayoutPublicId;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Money, PayoutDetail, Refused, payout_of,
    payout_receipt::{called_by, canonical_uuid, named_call, positive, read, read_up_to},
};
use crate::{
    adapter::{
        bank_balance::{day_named, day_text},
        payout_batch::{
            self, Batch, BatchAnswer, BatchAsked, BatchDispatch, BatchGrant, Coming, Draft,
            EvidenceAnswer, EvidenceTerms, HandoverAnswer, HandoverAsked, PAYMENTS_A_PAGE, Work,
        },
        payout_control::Control,
    },
    application::{PayoutFailed, PayoutRequest},
    domain::{
        CURRENCY,
        payout_batch::{
            BatchEvidence, BatchOutcome, MOST_PAYMENTS_OF_A_RECORDING, Returned, SentBack,
            attempt_key,
        },
        well_formed_request_id,
    },
};

const PAYMENT: &str = "payment-service";
const BANKING: &str = "banking-service";
const MOST_BYTES_OF_A_RECORDING: usize = 32 * 1024;

#[derive(Clone)]
struct Batches {
    database: Database,
    money: Arc<Money>,
    zone: BusinessZone,
}

pub fn batch_routes(database: Database, money: Arc<Money>, zone: BusinessZone) -> Router {
    Router::new()
        .route("/ledger/payout-batches", post(make))
        .route("/ledger/payout-batches/readiness", post(readiness))
        .route("/ledger/payout-batches/payouts", post(record))
        .route("/ledger/payout-batches/dispatch-grants", post(dispatch))
        .route("/ledger/payout-batches/evidence", post(evidence))
        .route("/ledger/payout-batches/handovers", post(hand_over))
        .route("/ledger/payout-batches/recorded/{paymentId}", get(recorded))
        .route("/ledger/payout-batches/{batchId}", get(batch))
        .with_state(Batches {
            database,
            money,
            zone,
        })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MakeSent {
    merchant_id: String,
    payout_day: String,
    account_id: String,
    currency: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadinessSent {
    merchant_id: String,
    payout_day: String,
    account_id: String,
    currency: String,
    payments: i64,
    amount: i64,
}

impl MakeSent {
    fn asked(&self) -> Result<BatchAsked, StatusCode> {
        let asked = || {
            Some(BatchAsked {
                merchant_id: positive(&self.merchant_id)?,
                payout_day: day_named(&self.payout_day)?,
                account_id: positive(&self.account_id)?,
            })
        };
        asked()
            .filter(|_| self.currency == CURRENCY)
            .ok_or(StatusCode::BAD_REQUEST)
    }
}

async fn make(State(batches): State<Batches>, request: Request) -> Result<Json<Value>, StatusCode> {
    let asked = read::<MakeSent>(request, PAYMENT).await?.asked()?;
    told(payout_batch::make(&batches.database, &batches.zone, &asked).await)
}

async fn readiness(
    State(batches): State<Batches>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    let ReadinessSent {
        merchant_id,
        payout_day,
        account_id,
        currency,
        payments,
        amount,
    } = read(request, PAYMENT).await?;
    let asked = MakeSent {
        merchant_id,
        payout_day,
        account_id,
        currency,
    }
    .asked()?;
    if payments < 0 || amount < 0 || (payments == 0) != (amount == 0) {
        return Err(StatusCode::BAD_REQUEST);
    }
    told(
        payout_batch::readiness(
            &batches.database,
            &batches.zone,
            &asked,
            Coming { payments, amount },
        )
        .await,
    )
}

fn told(answer: Result<BatchAnswer, sqlx::Error>) -> Result<Json<Value>, StatusCode> {
    let of = |decision: &str, batch: &Batch| json!({"decision": decision, "batch": shown(batch)});
    Ok(Json(
        match answer.map_err(|failure| not_answered(&failure))? {
            BatchAnswer::Ready { amount } => json!({"decision": "READY", "amount": amount}),
            BatchAnswer::Making(draft) => {
                json!({"decision": "MAKING", "draft": shown_draft(&draft)})
            }
            BatchAnswer::OfTheDay(batch) => of("BATCH_OF_THE_DAY", &batch),
            BatchAnswer::Open(batch) => of("OPEN_BATCH", &batch),
            BatchAnswer::NothingToSend => json!({"decision": "NOTHING_TO_SEND"}),
            BatchAnswer::Waits {
                reason,
                since,
                amount,
                waits_for,
            } => json!({
                "decision": "WAITS", "reason": reason.name(), "since": text(since), "amount": amount,
                "waitsFor": waits_for.map(|batch| batch.to_string()),
            }),
            BatchAnswer::Blocked => json!({"decision": "BLOCKED"}),
            BatchAnswer::NotToday => return Err(StatusCode::CONFLICT),
            BatchAnswer::ControlNotRead => return Err(StatusCode::SERVICE_UNAVAILABLE),
        },
    ))
}

fn not_answered(failure: &sqlx::Error) -> StatusCode {
    jaypay_common::database::noted(failure);
    tracing::warn!(error = %failure, "A payout batch was not answered, and the same request can be sent again");
    StatusCode::SERVICE_UNAVAILABLE
}

fn shown(batch: &Batch) -> Value {
    json!({
        "batchId": batch.batch_id.to_string(),
        "merchantId": batch.merchant_id.to_string(),
        "currency": CURRENCY,
        "payoutDay": day_text(batch.payout_day),
        "amount": batch.amount,
        "payments": batch.payments,
        "madeAt": text(batch.made_at),
        "state": batch.closed_as.as_deref().unwrap_or("OPEN"),
        "closedAt": batch.closed_at.map(text),
        "ofTheAccount": batch.of_the_account,
        "transactionNumber": batch.transaction_number.map(|number| number.to_string()),
        "returnNumber": batch.return_number.map(|number| number.to_string()),
        "held": batch.held.as_ref().map(|held| json!({
            "since": text(held.since), "number": held.number, "reason": held.because,
            "toldKind": held.told_kind,
            "toldNumber": held.told_number.map(|number| number.to_string()),
        })),
        "work": batch.work.iter().map(shown_work).collect::<Vec<_>>(),
        "waitsFor": batch.waits_for.map(|batch| batch.to_string()),
    })
}

fn shown_draft(draft: &Draft) -> Value {
    json!({
        "batchId": draft.batch_id.to_string(),
        "merchantId": draft.merchant_id.to_string(),
        "currency": CURRENCY,
        "payoutDay": day_text(draft.payout_day),
        "state": if draft.dropped_because.is_some() { "EMPTYING" } else { "FILLING" },
        "payments": draft.payments,
        "amount": draft.amount,
        "ofPayments": draft.of_payments,
        "ofAmount": draft.of_amount,
        "queuedAt": text(draft.queued_at),
        "servedAt": text(draft.served_at),
        "droppedBecause": draft.dropped_because,
    })
}

pub(super) fn shown_work(work: &Work) -> Value {
    let state = match (work.done_at, work.stopped_at) {
        (Some(_), _) => "DONE",
        (None, Some(_)) => "STOPPED",
        (None, None) => "WAITING",
    };
    json!({
        "kind": work.kind,
        "state": state,
        "payments": work.payments,
        "amount": work.amount,
        "queuedAt": text(work.queued_at),
        "servedAt": text(work.served_at),
        "doneAt": work.done_at.map(text),
        "stoppedAt": work.stopped_at.map(text),
        "stoppedBecause": work.stopped_because,
        "stoppedAtPayment": work.stopped_at_payment.map(|payment| payment.to_string()),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordingSent {
    merchant_id: String,
    payments: Vec<PaymentSent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PaymentSent {
    payment_id: String,
    debit_request_id: String,
    amount: Whole,
    fee: Option<Whole>,
    offset: Option<Whole>,
}

impl RecordingSent {
    fn asked(self) -> Result<(String, Vec<PayoutRequest>), StatusCode> {
        let Self {
            merchant_id,
            payments,
        } = self;
        positive(&merchant_id).ok_or(StatusCode::BAD_REQUEST)?;
        if !(1..=MOST_PAYMENTS_OF_A_RECORDING).contains(&payments.len()) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let requests = payments
            .into_iter()
            .map(|payment| {
                payout_of(
                    Some(payment.payment_id),
                    Some(payment.debit_request_id),
                    Some(merchant_id.clone()),
                    Some(payment.amount),
                    payment.fee,
                    payment.offset,
                )
                .map_err(|_| StatusCode::BAD_REQUEST)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let each_once = |of: fn(&PayoutRequest) -> &str| {
            requests.iter().map(of).collect::<HashSet<_>>().len() == requests.len()
        };
        if !each_once(|request| &request.payment_id)
            || !each_once(|request| &request.debit_request_id)
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        Ok((merchant_id, requests))
    }
}

const MOST_ATTEMPTS_OF_A_HANDOVER: usize = 100;
const MOST_BYTES_OF_A_HANDOVER: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HandoverSent {
    run_id: String,
    payment_id: String,
    merchant_id: String,
    sent: i64,
    currency: String,
    attempts: Vec<String>,
    staff: String,
    reason_code: String,
    reason: String,
    #[serde(default)]
    reference: Option<String>,
}

impl HandoverSent {
    fn asked(self) -> Option<HandoverAsked> {
        let trimmed = |text: &str, longest: usize| {
            let text = text.trim();
            (!text.is_empty() && text.chars().count() <= longest).then(|| text.to_owned())
        };
        let payment_id = positive(&self.payment_id)?;
        let first = format!("settlement-{payment_id}");
        let later = format!("{first}-");
        let of_this_payment = |attempt: &String| {
            well_formed_request_id(attempt)
                && (*attempt == first
                    || attempt
                        .strip_prefix(&later)
                        .is_some_and(|number| positive(number).is_some()))
        };
        let each_once = self.attempts.iter().collect::<HashSet<_>>().len() == self.attempts.len();
        let well_formed = (1..=MOST_ATTEMPTS_OF_A_HANDOVER).contains(&self.attempts.len())
            && each_once
            && self.attempts.iter().all(of_this_payment)
            && self.currency == CURRENCY
            && self.sent > 0;
        let reference = match self.reference.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(reference) => Some(trimmed(reference, staff::LONGEST_REFERENCE)?),
        };
        well_formed.then_some(())?;
        Some(HandoverAsked {
            run_id: canonical_uuid(&self.run_id).ok()?,
            payment_id,
            merchant_id: positive(&self.merchant_id)?,
            sent: self.sent,
            attempts: self.attempts,
            staff: trimmed(&self.staff, staff::LONGEST_STAFF)?,
            reason_code: trimmed(&self.reason_code, 64)?,
            reason: trimmed(&self.reason, staff::LONGEST_REASON)?,
            reference,
            service: PAYMENT,
        })
    }
}

async fn hand_over(
    State(batches): State<Batches>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    let asked = read_up_to::<HandoverSent>(request, PAYMENT, MOST_BYTES_OF_A_HANDOVER)
        .await?
        .asked()
        .ok_or(StatusCode::BAD_REQUEST)?;
    let answer = payout_batch::hand_over(&batches.database, &asked)
        .await
        .map_err(|failure| not_answered(&failure))?;
    match answer {
        HandoverAnswer::HandedOver { run_id, at } => {
            tracing::info!(
                payment_id = asked.payment_id,
                merchant_id = asked.merchant_id,
                %run_id,
                staff = asked.staff,
                "Payout {} of the old sender is handed over to the batches",
                asked.payment_id
            );
            Ok(Json(json!({
                "decision": "HANDED_OVER", "runId": run_id.to_string(), "handedOverAt": text(at),
            })))
        }
        HandoverAnswer::Refused(why) => {
            tracing::warn!(
                payment_id = asked.payment_id,
                merchant_id = asked.merchant_id,
                reason = why.name(),
                "Payout {} of the old sender is not handed over to the batches: {}",
                asked.payment_id,
                why.name()
            );
            Ok(Json(json!({"decision": "REFUSED", "reason": why.name()})))
        }
        HandoverAnswer::ControlNotRead => Err(StatusCode::SERVICE_UNAVAILABLE),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OfAMerchant {
    merchant_id: String,
}

async fn recorded(
    State(batches): State<Batches>,
    Path(payment): Path<String>,
    merchant: Result<Query<OfAMerchant>, QueryRejection>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    called_by(&request, PAYMENT)?;
    let Query(merchant) = merchant.map_err(|_| StatusCode::BAD_REQUEST)?;
    let (payment_id, merchant_id) = positive(&payment)
        .zip(positive(&merchant.merchant_id))
        .ok_or(StatusCode::BAD_REQUEST)?;
    let read = payout_batch::recorded_for(&batches.database, payment_id, merchant_id)
        .await
        .map_err(|failure| not_answered(&failure))?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(json!({
        "paymentId": payment_id.to_string(), "nothingRecorded": read.nothing,
        "singleGrantsClosed": read.single_grants_closed, "payoutsStopped": read.payouts_stopped,
    })))
}

async fn record(
    State(batches): State<Batches>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    let sent: RecordingSent = read_up_to(request, PAYMENT, MOST_BYTES_OF_A_RECORDING).await?;
    let (merchant_id, requests) = sent.asked()?;
    let answers = batches
        .money
        .record_payouts_for_a_batch(PAYMENT, &merchant_id, &requests)
        .await
        .map_err(|failed| match failed {
            PayoutFailed::NotPosted(_) => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        })?;
    let payments = requests
        .iter()
        .zip(answers)
        .map(|(request, answer)| match answer {
            Ok(fact) => Ok(json!(PayoutDetail::of(fact, true))),
            Err(failed) => {
                let rejection = Refused::from(failed)
                    .conflict()
                    .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
                Ok(json!({
                    "paymentId": request.payment_id, "error": rejection.error, "message": rejection.message,
                }))
            }
        })
        .collect::<Result<Vec<Value>, StatusCode>>()?;
    Ok(Json(
        json!({"merchantId": merchant_id, "payments": payments}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageSent {
    after: Option<String>,
    limit: Option<i64>,
}

fn batch_named(value: &str) -> Result<Uuid, StatusCode> {
    let id = canonical_uuid(value)?;
    PayoutPublicId::try_from(id)
        .map(|_| id)
        .map_err(|_| StatusCode::BAD_REQUEST)
}

async fn batch(
    State(batches): State<Batches>,
    Path(id): Path<String>,
    page: Result<Query<PageSent>, QueryRejection>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    called_by(&request, PAYMENT)?;
    let id = batch_named(&id)?;
    let Query(page) = page.map_err(|_| StatusCode::BAD_REQUEST)?;
    let limit = page.limit.unwrap_or(PAYMENTS_A_PAGE);
    let after = page
        .after
        .as_deref()
        .map_or(Some(0), positive)
        .filter(|_| (1..=PAYMENTS_A_PAGE).contains(&limit))
        .ok_or(StatusCode::BAD_REQUEST)?;
    let (batch, mut payments) = payout_batch::read(&batches.database, id, after, limit + 1)
        .await
        .map_err(|failure| not_answered(&failure))?
        .ok_or(StatusCode::NOT_FOUND)?;
    let page = usize::try_from(limit).map_err(|_| StatusCode::BAD_REQUEST)?;
    let more = payments.len() > page;
    payments.truncate(page);
    let next = payments
        .last()
        .filter(|_| more)
        .map(|last| last.payment_id.to_string());
    let payments: Vec<_> = payments
        .iter()
        .map(|kept| json!({"paymentId": kept.payment_id.to_string(), "sent": kept.sent}))
        .collect();
    Ok(Json(json!({
        "batch": shown(&batch), "payments": payments, "next": next
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DispatchSent {
    batch_id: String,
    merchant_id: String,
    account_id: String,
    attempt_key: String,
    payout_day: String,
    amount: i64,
    currency: String,
    control_incarnation: String,
    control_revision: i64,
    call_id: String,
}

async fn dispatch(
    State(batches): State<Batches>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    let sent = read::<DispatchSent>(request, BANKING).await?;
    named_call(&sent.call_id)?;
    let batch_id = batch_named(&sent.batch_id)?;
    if sent.amount <= 0
        || sent.currency != CURRENCY
        || sent.control_revision <= 0
        || sent.attempt_key != attempt_key(batch_id)
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let seen = Control {
        incarnation: canonical_uuid(&sent.control_incarnation)?,
        revision: sent.control_revision,
    };
    let asked = BatchDispatch {
        batch_id,
        merchant_id: positive(&sent.merchant_id).ok_or(StatusCode::BAD_REQUEST)?,
        account_id: positive(&sent.account_id).ok_or(StatusCode::BAD_REQUEST)?,
        payout_day: day_named(&sent.payout_day).ok_or(StatusCode::BAD_REQUEST)?,
        amount: sent.amount,
    };
    match payout_batch::grant(&batches.database, seen, &asked)
        .await
        .map_err(|failure| not_answered(&failure))?
    {
        BatchGrant::Granted { control_revision } => Ok(Json(json!({
            "callId": sent.call_id, "attemptKey": sent.attempt_key, "decision": "GRANTED_NOW",
            "controlRevision": control_revision,
        }))),
        BatchGrant::InquireOnly => Ok(Json(json!({
            "callId": sent.call_id, "attemptKey": sent.attempt_key, "decision": "INQUIRE_ONLY"
        }))),
        BatchGrant::Refused => Err(StatusCode::CONFLICT),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EvidenceSent {
    batch_id: String,
    merchant_id: String,
    account_id: String,
    attempt_key: String,
    amount: i64,
    currency: String,
    control_incarnation: String,
    control_revision: i64,
    kind: String,
    transaction_number: Option<String>,
    return_number: Option<String>,
    return_request_id: Option<String>,
    of_the_account: Option<bool>,
    hold_number: Option<i64>,
    sent_back: Option<String>,
    cancelled_number: Option<String>,
}

impl EvidenceSent {
    fn terms(&self) -> Result<EvidenceTerms, StatusCode> {
        let batch_id = batch_named(&self.batch_id)?;
        if self.amount <= 0
            || self.currency != CURRENCY
            || self.control_revision <= 0
            || self.attempt_key != attempt_key(batch_id)
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        Ok(EvidenceTerms {
            batch_id,
            merchant_id: positive(&self.merchant_id).ok_or(StatusCode::BAD_REQUEST)?,
            account_id: positive(&self.account_id).ok_or(StatusCode::BAD_REQUEST)?,
            amount: self.amount,
            reserved: Control {
                incarnation: canonical_uuid(&self.control_incarnation)?,
                revision: self.control_revision,
            },
        })
    }

    fn evidence(&self) -> Result<BatchEvidence, StatusCode> {
        let number = |sent: &Option<String>| {
            sent.as_deref()
                .map(|sent| positive(sent).ok_or(StatusCode::BAD_REQUEST))
                .transpose()
        };
        let outcome = |outcome, number| Ok(BatchEvidence::Outcome { outcome, number });
        let sent_back = self
            .sent_back
            .as_deref()
            .map(|sent_back| SentBack::named(sent_back).ok_or(StatusCode::BAD_REQUEST))
            .transpose()?;
        let cancelled_number = number(&self.cancelled_number)?;
        if self.kind != "HOLD" && cancelled_number.is_some() {
            return Err(StatusCode::BAD_REQUEST);
        }
        match (
            self.kind.as_str(),
            number(&self.transaction_number)?,
            number(&self.return_number)?,
            self.return_request_id.as_deref(),
            self.of_the_account,
            self.hold_number,
            sent_back,
        ) {
            ("MOVEMENT", Some(number), None, None, None, None, None) => {
                outcome(BatchOutcome::Moved, number)
            }
            ("REFUSAL", Some(number), None, None, Some(of_the_account), None, None) => {
                outcome(BatchOutcome::Refused { of_the_account }, number)
            }
            ("CANCELLATION", Some(number), None, None, None, None, None) => {
                outcome(BatchOutcome::Cancelled, number)
            }
            ("NOT_SENT", None, None, None, None, None, None) => Ok(BatchEvidence::NotSent),
            ("RETURN", Some(movement_number), Some(number), Some(request_id), None, None, None)
                if well_formed_request_id(request_id) =>
            {
                Ok(BatchEvidence::Return {
                    movement_number,
                    returned: Returned {
                        number,
                        request_id: request_id.to_owned(),
                    },
                })
            }
            ("HOLD", None, None, None, None, Some(number), Some(sent_back)) if number > 0 => {
                Ok(BatchEvidence::Hold {
                    number,
                    sent_back,
                    cancelled_number,
                })
            }
            _ => Err(StatusCode::BAD_REQUEST),
        }
    }
}

async fn evidence(
    State(batches): State<Batches>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let sent = read::<EvidenceSent>(request, BANKING).await?;
    let answer =
        payout_batch::take_evidence(&batches.database, &sent.terms()?, &sent.evidence()?).await;
    match answer.map_err(|failure| not_answered(&failure))? {
        EvidenceAnswer::Taken => Ok(StatusCode::OK),
        EvidenceAnswer::Contradicted => Err(StatusCode::CONFLICT),
    }
}
