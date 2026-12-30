use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Json, Router, body::Body, response::Response, routing::post};
use banking_service::{
    adapter::{bank::PretendBank, payout_delivery::Delivery},
    application::Bank,
    domain::BankLookup,
};
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

use super::support::{
    self, Banking,
    payout_sender::{Sender, batch, evidence, key_of, queued, register, registered, terms_of},
};

const EVIDENCE: &str = "/ledger/payout-batches/evidence";

struct Sent {
    banking: Banking,
    sender: Sender,
    batch: Value,
    told: Value,
}

async fn sent(kind: &str) -> Sent {
    let banking = registered().await;
    let suffix = match kind {
        "REFUSAL" => "-refused",
        "CANCELLATION" => "-processing",
        _ => "",
    };
    let account = register(&banking, &format!("100-1{suffix}")).await;
    let sender = Sender::start(&banking).await;
    let batch = batch(30_000_000);
    assert_eq!(sender.prepare(&batch).await, StatusCode::ACCEPTED);
    if kind == "CANCELLATION" {
        assert_eq!(
            bank(&banking).cancel(&key_of(&batch)).await,
            Some(BankLookup::Cancelled)
        );
        assert_eq!(sender.inquire(&batch).await, StatusCode::ACCEPTED);
    }
    let number: i64 =
        sqlx::query_scalar("SELECT transaction_number FROM pretend_bank_received_transfer")
            .fetch_one(banking.database.pool())
            .await
            .unwrap();
    let mut told = terms_of(&batch);
    told["accountId"] = account.to_string().into();
    told["attemptKey"] = key_of(&batch).into();
    told["kind"] = kind.into();
    told["transactionNumber"] = number.to_string().into();
    if kind == "REFUSAL" {
        told["ofTheAccount"] = false.into();
    }
    Sent {
        banking,
        sender,
        batch,
        told,
    }
}

impl Sent {
    fn database(&self) -> &Database {
        &self.banking.database
    }

    fn held_with(&self, number: i64, sent_back: &str) -> Value {
        let mut held = self.held();
        held["holdNumber"] = number.into();
        held["sentBack"] = sent_back.into();
        held
    }

    fn held(&self) -> Value {
        let mut held = self.told.clone();
        held["kind"] = "HOLD".into();
        held["holdNumber"] = 1.into();
        held["sentBack"] = "NOTHING".into();
        held.as_object_mut().unwrap().remove("transactionNumber");
        held.as_object_mut().unwrap().remove("ofTheAccount");
        held
    }

    async fn sql(&self, statement: &'static str) {
        sqlx::raw_sql(statement)
            .execute(self.database().pool())
            .await
            .unwrap();
    }

    async fn all_due(&self) {
        self.sql("UPDATE payout_batch_delivery SET due_at = statement_timestamp()")
            .await;
    }

    async fn rows(&self) -> Vec<(String, bool)> {
        sqlx::query_as(
            "SELECT kind, acknowledged_at IS NOT NULL FROM payout_batch_delivery ORDER BY queued_at, kind",
        )
        .fetch_all(self.database().pool())
        .await
        .unwrap()
    }

    async fn is(&self, rows: &[(&str, bool)]) {
        let rows: Vec<_> = rows
            .iter()
            .map(|(kind, taken)| ((*kind).to_owned(), *taken))
            .collect();
        assert_eq!(self.rows().await, rows);
    }

    async fn contradict(&self) {
        self.the_bank_changes_its_record().await;
        assert_eq!(self.sender.inquire(&self.batch).await, StatusCode::ACCEPTED);
    }

    async fn the_bank_changes_its_record(&self) {
        self.sql(
            "UPDATE pretend_bank_received_transfer
             SET money_moved = true, cancelled = false, answers_cancel = false,
                 bank_decision = CASE WHEN money_moved THEN 'REFUSED' ELSE bank_decision END,
                 refusal_code = CASE WHEN money_moved THEN 'OTHER' ELSE refusal_code END,
                 refusal_message = CASE WHEN money_moved THEN 'Refused' ELSE refusal_message END",
        )
        .await;
    }
}

fn bank(banking: &Banking) -> PretendBank {
    PretendBank::new(banking.database.clone(), support::business_zone())
}

#[derive(Clone)]
pub(super) struct EvidenceLedger {
    answers: Arc<Mutex<(StatusCode, &'static str)>>,
    heard: Arc<Mutex<Vec<Value>>>,
    pub(super) url: Url,
}

impl EvidenceLedger {
    pub(super) async fn answering(status: StatusCode) -> Self {
        let answers = Arc::new(Mutex::new((status, "")));
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (answered, kept) = (answers.clone(), heard.clone());
        let server = Router::new().route(
            EVIDENCE,
            post(move |Json(body): Json<Value>| async move {
                kept.lock().unwrap().push(body);
                let (status, body) = *answered.lock().unwrap();
                Response::builder()
                    .status(status)
                    .body(Body::from(body))
                    .unwrap()
            }),
        );
        Self {
            answers,
            heard,
            url: support::url(support::serve(server).await),
        }
    }

    pub(super) fn answer(&self, status: StatusCode, body: &'static str) {
        *self.answers.lock().unwrap() = (status, body);
    }

    pub(super) fn heard(&self) -> Vec<Value> {
        std::mem::take(&mut *self.heard.lock().unwrap())
    }
}

type Asked = (Value, oneshot::Sender<StatusCode>);

async fn waiting_ledger() -> (Url, mpsc::UnboundedReceiver<Asked>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = Router::new().route(
        EVIDENCE,
        post(move |Json(body): Json<Value>| async move {
            let (reply, answer) = oneshot::channel();
            tx.send((body, reply)).unwrap();
            answer.await.unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
        }),
    );
    (support::url(support::serve(server).await), rx)
}

async fn next(asked: &mut mpsc::UnboundedReceiver<Asked>) -> Asked {
    timeout(Duration::from_secs(5), asked.recv())
        .await
        .unwrap()
        .unwrap()
}

pub(super) fn worker(database: &Database, url: &Url) -> Delivery {
    Delivery::new(
        database.clone(),
        Metrics::default(),
        url.clone(),
        support::business_zone(),
    )
    .unwrap()
}

pub(super) async fn deliver_what_is_due(telling: &Delivery) {
    for _ in 0..10 {
        if !telling.deliver_once().await.unwrap() {
            return;
        }
    }
    panic!("the evidence was still due after ten deliveries");
}

const OUTCOMES: [&str; 3] = ["MOVEMENT", "REFUSAL", "CANCELLATION"];

#[tokio::test]
async fn an_outcome_is_told_with_the_terms_of_its_grant_until_the_ledger_took_it() {
    for kind in OUTCOMES {
        let sent = sent(kind).await;
        let ledger = EvidenceLedger::answering(StatusCode::SERVICE_UNAVAILABLE).await;
        let first = worker(sent.database(), &ledger.url);
        let second = worker(&sent.banking.postgres.database().await, &ledger.url);
        for (status, body) in [
            (StatusCode::SERVICE_UNAVAILABLE, ""),
            (StatusCode::NOT_FOUND, ""),
            (StatusCode::OK, "taken"),
            (StatusCode::ACCEPTED, ""),
        ] {
            ledger.answer(status, body);
            assert!(first.deliver_once().await.unwrap());
            assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));
            sent.is(&[(kind, false)]).await;
            assert!(!second.deliver_once().await.unwrap());
            sent.all_due().await;
        }
        ledger.answer(StatusCode::OK, "");

        let (one, two) = tokio::join!(first.deliver_once(), second.deliver_once());

        assert_ne!(one.unwrap(), two.unwrap());
        assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));
        sent.is(&[(kind, true)]).await;
        assert!(!first.deliver_once().await.unwrap());
        assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
        sent.all_due().await;
        first.deliver_once().await.unwrap();
        assert_eq!(ledger.heard(), [] as [Value; 0]);
        sent.is(&[(kind, true)]).await;
    }
}

#[tokio::test]
async fn evidence_is_told_and_checked_again_while_another_request_holds_the_lock_of_the_merchant() {
    for kind in OUTCOMES {
        let sent = sent(kind).await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(sent.database(), &ledger.url);
        let mut inquiring = sent.database().begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 292))")
            .bind(sent.batch["merchantId"].as_str().unwrap())
            .execute(&mut *inquiring)
            .await
            .unwrap();

        assert!(telling.deliver_once().await.unwrap());

        assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));
        sent.is(&[(kind, true)]).await;
        if kind != "MOVEMENT" {
            sent.the_bank_changes_its_record().await;
            sent.all_due().await;
            assert!(telling.deliver_once().await.unwrap());
            sent.is(&[(kind, true), ("HOLD", false)]).await;
        }
        sqlx::query("SELECT FROM payout_batch_attempt FOR UPDATE NOWAIT")
            .execute(&mut *inquiring)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_worker_that_ended_after_it_sent_leaves_the_same_proof_and_a_refusal_becomes_a_hold() {
    for kind in OUTCOMES {
        let sent = sent(kind).await;
        let (url, mut asked) = waiting_ledger().await;
        let ends = worker(sent.database(), &url);
        let sending = tokio::spawn(async move { ends.deliver_once().await });
        let (body, unanswered) = next(&mut asked).await;
        assert_eq!(body, sent.told);
        sending.abort();
        assert!(sending.await.unwrap_err().is_cancelled());
        drop(unanswered);
        let ledger = EvidenceLedger::answering(StatusCode::CONFLICT).await;
        let next = worker(&sent.banking.postgres.database().await, &ledger.url);
        assert!(!next.deliver_once().await.unwrap());
        sent.all_due().await;

        for told in [sent.told.clone(), sent.held()] {
            assert!(next.deliver_once().await.unwrap());
            assert_eq!(ledger.heard(), [told]);
            sent.is(&[(kind, false), ("HOLD", false)]).await;
        }

        ledger.answer(StatusCode::OK, "");
        sent.sql(
            "UPDATE payout_batch_delivery SET due_at = statement_timestamp()
             WHERE due_at <= statement_timestamp() + interval '1 minute'",
        )
        .await;
        deliver_what_is_due(&next).await;
        assert_eq!(ledger.heard(), [sent.held()]);
        sent.is(&[(kind, false), ("HOLD", true)]).await;
        sent.all_due().await;
        deliver_what_is_due(&next).await;
        let moved = kind == "MOVEMENT";
        let again = moved.then(|| sent.told.clone());
        assert_eq!(ledger.heard(), again.into_iter().collect::<Vec<_>>());
        sent.is(&[(kind, moved), ("HOLD", true)]).await;
    }
}

#[tokio::test]
async fn a_late_acknowledgement_does_not_end_the_lease_of_the_next_worker() {
    let sent = sent("MOVEMENT").await;
    let (url, mut asked) = waiting_ledger().await;
    let first = worker(sent.database(), &url);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (_, reply) = next(&mut asked).await;
    sent.all_due().await;
    let ledger = EvidenceLedger::answering(StatusCode::SERVICE_UNAVAILABLE).await;
    let peer = worker(&sent.banking.postgres.database().await, &ledger.url);
    assert!(peer.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));

    reply.send(StatusCode::OK).unwrap();
    assert!(sending.await.unwrap().unwrap());

    sent.is(&[("MOVEMENT", false)]).await;
}

#[tokio::test]
async fn another_answer_of_the_bank_holds_the_batch_before_while_and_after_the_ledger_is_told() {
    for kind in OUTCOMES {
        let before = sent(kind).await;
        before.contradict().await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        deliver_what_is_due(&worker(before.database(), &ledger.url)).await;
        assert_eq!(ledger.heard(), [before.held()]);
        before.is(&[(kind, false), ("HOLD", true)]).await;

        let during = sent(kind).await;
        let (url, mut asked) = waiting_ledger().await;
        let telling = worker(during.database(), &url);
        let sending = tokio::spawn(async move { telling.deliver_once().await });
        let (_, reply) = next(&mut asked).await;
        during.contradict().await;
        reply.send(StatusCode::OK).unwrap();
        assert!(sending.await.unwrap().unwrap());
        during.is(&[(kind, true), ("HOLD", false)]).await;
    }
    for kind in ["REFUSAL", "CANCELLATION"] {
        let after = sent(kind).await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(after.database(), &ledger.url);
        assert!(telling.deliver_once().await.unwrap());
        assert_eq!(ledger.heard(), std::slice::from_ref(&after.told));
        after.contradict().await;
        assert!(telling.deliver_once().await.unwrap());
        assert_eq!(ledger.heard(), [after.held()]);
        after.is(&[(kind, true), ("HOLD", true)]).await;
    }
}

#[tokio::test]
async fn each_new_contradiction_of_a_held_batch_is_a_hold_of_the_next_number_and_a_repeat_is_none()
{
    for kind in ["REFUSAL", "CANCELLATION"] {
        let sent = sent(kind).await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(sent.database(), &ledger.url);
        deliver_what_is_due(&telling).await;
        sent.contradict().await;
        deliver_what_is_due(&telling).await;
        assert_eq!(ledger.heard(), [sent.told.clone(), sent.held()]);
        for _ in 0..2 {
            assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
            sent.all_due().await;
            deliver_what_is_due(&telling).await;
            assert_eq!(ledger.heard(), [] as [Value; 0], "{kind}");
        }

        sent.sql("UPDATE pretend_bank_received_transfer SET refusal_message = 'late'")
            .await;
        sent.all_due().await;
        deliver_what_is_due(&telling).await;

        let mut second = sent.held();
        second["holdNumber"] = 2.into();
        assert_eq!(ledger.heard(), [second], "{kind}");
        bank(&sent.banking)
            .correct_booking(&key_of(&sent.batch), Some(4999))
            .await;
        deliver_what_is_due(&telling).await;
        let mut third = sent.held();
        third["holdNumber"] = 3.into();
        assert_eq!(ledger.heard(), [third], "{kind}");
        for _ in 0..2 {
            sent.all_due().await;
            deliver_what_is_due(&telling).await;
        }
        assert_eq!(ledger.heard(), [] as [Value; 0], "{kind}");
        let holds: Vec<(i64, String, bool)> = sqlx::query_as(
            "SELECT hold_number, held_because, acknowledged_at IS NOT NULL
             FROM payout_batch_delivery WHERE kind = 'HOLD' ORDER BY hold_number",
        )
        .fetch_all(sent.database().pool())
        .await
        .unwrap();
        assert_eq!(
            holds,
            [
                (1, "BANK_ANSWER".to_owned(), true),
                (2, "NO_LONGER_PROVEN".to_owned(), true),
                (3, "BOOKING_CORRECTED".to_owned(), true)
            ],
            "{kind}"
        );
        let seen: i64 = sqlx::query_scalar(
            "SELECT count(DISTINCT held_on) FROM payout_batch_delivery WHERE kind = 'HOLD'",
        )
        .fetch_one(sent.database().pool())
        .await
        .unwrap();
        assert_eq!(seen, 3);
    }
}

#[tokio::test]
async fn a_closed_batch_is_looked_at_again_without_an_inquiry_and_held_when_its_booking_changed() {
    for kind in ["REFUSAL", "CANCELLATION"] {
        let sent = sent(kind).await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(sent.database(), &ledger.url);
        assert!(telling.deliver_once().await.unwrap());
        assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));
        sent.all_due().await;
        assert!(telling.deliver_once().await.unwrap());
        assert!(!telling.deliver_once().await.unwrap());
        sent.is(&[(kind, true)]).await;
        assert_eq!(ledger.heard(), [] as [Value; 0]);

        sent.sql("UPDATE pretend_bank_received_transfer SET money_moved = true")
            .await;
        sent.all_due().await;
        assert!(telling.deliver_once().await.unwrap());
        assert!(telling.deliver_once().await.unwrap());

        assert_eq!(ledger.heard(), [sent.held()]);
        sent.is(&[(kind, true), ("HOLD", true)]).await;
    }
}

#[tokio::test]
async fn another_transaction_number_never_replaces_the_first() {
    for kind in OUTCOMES {
        let sent = sent(kind).await;
        let ledger = EvidenceLedger::answering(StatusCode::SERVICE_UNAVAILABLE).await;
        let telling = worker(sent.database(), &ledger.url);
        assert!(telling.deliver_once().await.unwrap());
        assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));
        sent.sql(
            "UPDATE pretend_bank_received_transfer SET transaction_number = transaction_number + 1",
        )
        .await;
        ledger.answer(StatusCode::OK, "");
        sent.all_due().await;
        for _ in 0..2 {
            assert!(telling.deliver_once().await.unwrap());
        }
        assert_eq!(ledger.heard(), [sent.held()]);
        sent.is(&[(kind, false), ("HOLD", true)]).await;
        let kept: i64 = sqlx::query_scalar(
            "SELECT transaction_number FROM payout_batch_delivery WHERE kind <> 'HOLD'",
        )
        .fetch_one(sent.database().pool())
        .await
        .unwrap();
        assert_eq!(sent.told["transactionNumber"], kept.to_string());
    }
}

#[tokio::test]
async fn an_outcome_that_the_records_of_banking_do_not_bear_out_is_held_and_not_told() {
    const STATEMENT: &str = "INSERT INTO bank_statement (day, revision, account, opening_balance, closing_balance, line_count)
        SELECT (received_at AT TIME ZONE 'Asia/Tokyo')::date, 1, from_account, amount, 0, 1 FROM pretend_bank_received_transfer;";
    let line = |number: &str, amount: &str| {
        format!(
            "{STATEMENT} INSERT INTO bank_statement_line (day, revision, transaction_number, request_id, amount, booked_at)
             SELECT (received_at AT TIME ZONE 'Asia/Tokyo')::date, 1, {number}, request_id, {amount}, received_at FROM pretend_bank_received_transfer"
        )
    };
    let transfer = "INSERT INTO bank_transfer (request_id, amount, requested_at, status)
                    SELECT request_id, amount, now(), 'PENDING' FROM pretend_bank_received_transfer";
    for (kind, records, told) in [
        ("MOVEMENT", line("transaction_number", "-amount"), true),
        ("MOVEMENT", line("transaction_number + 9", "-amount"), false),
        ("MOVEMENT", line("transaction_number", "-amount + 1"), false),
        ("MOVEMENT", STATEMENT.to_owned(), false),
        (
            "MOVEMENT",
            format!(
                "{}; INSERT INTO bank_statement_line (day, revision, transaction_number, request_id, amount, booked_at)
                 SELECT day, revision, transaction_number + 9, request_id, amount, booked_at FROM bank_statement_line",
                line("transaction_number", "-amount")
            ),
            false,
        ),
        ("MOVEMENT", transfer.to_owned(), false),
        ("REFUSAL", line("transaction_number", "-amount"), false),
        ("CANCELLATION", line("transaction_number", "-amount"), false),
        ("REFUSAL", transfer.to_owned(), false),
    ] {
        let sent = sent(kind).await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(records.clone()))
            .execute(sent.database().pool())
            .await
            .unwrap();
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(sent.database(), &ledger.url);

        assert!(telling.deliver_once().await.unwrap());

        if told {
            assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));
            sent.is(&[(kind, true)]).await;
        } else {
            assert_eq!(ledger.heard(), [] as [Value; 0], "{kind} {records}");
            sent.is(&[(kind, false), ("HOLD", false)]).await;
        }
    }
}

#[tokio::test]
async fn a_corrected_booking_holds_a_movement_that_the_ledger_already_took() {
    let sent = sent("MOVEMENT").await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(sent.database(), &ledger.url);
    assert!(telling.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));

    bank(&sent.banking)
        .correct_booking(&key_of(&sent.batch), Some(4500))
        .await;

    sent.is(&[("MOVEMENT", true), ("HOLD", false)]).await;
    assert!(telling.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), [sent.held()]);
    assert!(!telling.deliver_once().await.unwrap());
}

#[tokio::test]
async fn a_correction_that_waits_does_not_miss_the_first_look_at_the_booking() {
    let banking = registered().await;
    register(&banking, "100-1-processing").await;
    let sender = Sender::start(&banking).await;
    let body = batch(5000);
    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    sqlx::query("UPDATE pretend_bank_received_transfer SET money_moved = true")
        .execute(banking.database.pool())
        .await
        .unwrap();
    let mut barrier = banking.database.begin().await.unwrap();
    sqlx::query("SELECT transaction_number FROM pretend_bank_received_transfer FOR UPDATE")
        .execute(&mut *barrier)
        .await
        .unwrap();
    let bank = bank(&banking);
    let key = key_of(&body);
    let correction = bank.correct_booking(&key, Some(4500));
    tokio::pin!(correction);
    tokio::select! {
        () = &mut correction => panic!("the correction did not wait for the booking"),
        seen = timeout(
            Duration::from_secs(5),
            support::payout_sender::wait_for_claims(&mut barrier, 1),
        ) => seen.unwrap(),
    }
    let look = sender.inquire(&body);
    let release = async {
        timeout(Duration::from_secs(5), async {
            loop {
                let waits: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM pg_locks a JOIN pg_locks b ON a.pid = ANY(pg_blocking_pids(b.pid))
                     WHERE NOT a.granted AND NOT b.granted AND pg_backend_pid() = ANY(pg_blocking_pids(a.pid)))",
                )
                .fetch_one(&mut *barrier)
                .await
                .unwrap();
                if waits {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        barrier.commit().await.unwrap();
    };

    let (status, (), ()) = tokio::join!(look, correction, release);

    assert_eq!(status, StatusCode::ACCEPTED);
    let kinds: Vec<_> = queued(&banking)
        .await
        .into_iter()
        .map(|(_, kind, _)| kind)
        .collect();
    assert_eq!(kinds, ["HOLD", "HOLD"]);
    let held: Vec<String> =
        sqlx::query_scalar("SELECT held_because FROM payout_batch_delivery ORDER BY hold_number")
            .fetch_all(banking.database.pool())
            .await
            .unwrap();
    assert_eq!(held, ["BOOKING_CORRECTED", "BANK_ANSWER"]);
}

#[tokio::test]
async fn a_redirect_neither_forwards_the_proof_nor_acknowledges_it() {
    let sent = sent("MOVEMENT").await;
    let other = EvidenceLedger::answering(StatusCode::OK).await;
    let target = other.url.join(EVIDENCE).unwrap();
    let server = Router::new().route(
        EVIDENCE,
        post(move || async move { axum::response::Redirect::temporary(target.as_str()) }),
    );
    let telling = worker(sent.database(), &support::url(support::serve(server).await));
    assert!(telling.deliver_once().await.unwrap());
    sent.is(&[("MOVEMENT", false)]).await;
    assert_eq!(other.heard(), [] as [Value; 0]);
}

#[tokio::test]
async fn a_hold_that_waits_for_the_ledger_does_not_stop_another_batch() {
    let sent = sent("MOVEMENT").await;
    sent.contradict().await;
    let ledger = EvidenceLedger::answering(StatusCode::SERVICE_UNAVAILABLE).await;
    let telling = worker(sent.database(), &ledger.url);
    deliver_what_is_due(&telling).await;
    assert_eq!(ledger.heard(), [sent.held()]);
    let another = batch(5000);
    assert_eq!(sent.sender.prepare(&another).await, StatusCode::ACCEPTED);

    ledger.answer(StatusCode::OK, "");
    assert!(telling.deliver_once().await.unwrap());

    assert_eq!(ledger.heard()[0]["attemptKey"], key_of(&another));
    assert!(!telling.deliver_once().await.unwrap());
}

async fn returned(sent: &Sent, amount: i64) -> (String, i64) {
    let request = support::new_request_id();
    let number = sqlx::query_scalar(
        "WITH receipt AS (
           INSERT INTO pretend_bank_received_transfer
             (request_id, bank_decision, money_moved, amount, from_account, to_account)
           SELECT $2, 'ACCEPTED', true, $3, to_account, from_account
           FROM pretend_bank_received_transfer WHERE request_id = $1 RETURNING transaction_number
         ) INSERT INTO pretend_bank_return (original_number, return_number)
         SELECT o.transaction_number, receipt.transaction_number
         FROM pretend_bank_received_transfer o, receipt WHERE o.request_id = $1
         RETURNING return_number",
    )
    .bind(key_of(&sent.batch))
    .bind(&request)
    .bind(amount)
    .fetch_one(sent.database().pool())
    .await
    .unwrap();
    (request, number)
}

#[tokio::test]
async fn a_return_is_told_after_its_movement_was_taken_and_with_both_numbers() {
    let sent = sent("MOVEMENT").await;
    let (request, number) = returned(&sent, 30_000_000).await;
    let ledger = EvidenceLedger::answering(StatusCode::SERVICE_UNAVAILABLE).await;
    let telling = worker(sent.database(), &ledger.url);
    assert!(telling.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));
    sent.is(&[("MOVEMENT", false)]).await;
    ledger.answer(StatusCode::OK, "");
    sent.all_due().await;
    assert!(telling.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), std::slice::from_ref(&sent.told));

    let mut told = sent.told.clone();
    told["kind"] = "RETURN".into();
    told["returnNumber"] = json!(number.to_string());
    told["returnRequestId"] = json!(request);
    for status in [StatusCode::SERVICE_UNAVAILABLE, StatusCode::OK] {
        ledger.answer(status, "");
        sent.all_due().await;
        assert!(telling.deliver_once().await.unwrap());
        assert_eq!(ledger.heard(), std::slice::from_ref(&told));
    }
    sent.is(&[("MOVEMENT", true), ("RETURN", true)]).await;
    assert!(!telling.deliver_once().await.unwrap());

    bank(&sent.banking)
        .correct_booking(&request, Some(4999))
        .await;
    assert!(telling.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), [sent.held_with(1, "BEYOND_THE_RETURN")]);
}

#[tokio::test]
async fn money_the_bank_sends_back_again_after_the_return_was_told_is_a_hold_beyond_the_return() {
    let sent = sent("MOVEMENT").await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(sent.database(), &ledger.url);
    deliver_what_is_due(&telling).await;
    returned(&sent, 30_000_000).await;
    sent.all_due().await;
    deliver_what_is_due(&telling).await;
    sent.is(&[("MOVEMENT", true), ("RETURN", true)]).await;
    ledger.heard();

    returned(&sent, 30_000_000).await;
    sent.all_due().await;
    deliver_what_is_due(&telling).await;

    assert_eq!(ledger.heard(), [sent.held_with(1, "BEYOND_THE_RETURN")]);
    for _ in 0..2 {
        sent.all_due().await;
        deliver_what_is_due(&telling).await;
    }
    assert_eq!(ledger.heard(), [] as [Value; 0]);
}

#[tokio::test]
async fn a_return_that_the_ledger_refused_is_held_as_one_the_ledger_still_awaits() {
    let sent = sent("MOVEMENT").await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(sent.database(), &ledger.url);
    deliver_what_is_due(&telling).await;
    returned(&sent, 30_000_000).await;
    ledger.heard();
    ledger.answer(StatusCode::CONFLICT, "");
    sent.all_due().await;
    deliver_what_is_due(&telling).await;
    sent.is(&[("MOVEMENT", true), ("RETURN", false), ("HOLD", false)])
        .await;

    ledger.answer(StatusCode::OK, "");
    sent.sql("UPDATE payout_batch_delivery SET due_at = statement_timestamp() WHERE kind = 'HOLD'")
        .await;
    deliver_what_is_due(&telling).await;

    assert_eq!(
        ledger.heard().last(),
        Some(&sent.held_with(1, "AWAITS_RETURN"))
    );
}

#[tokio::test]
async fn a_hold_says_whether_the_bank_sent_money_back_that_is_not_proven_as_a_return() {
    let sent = sent("MOVEMENT").await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(sent.database(), &ledger.url);
    deliver_what_is_due(&telling).await;
    ledger.heard();
    bank(&sent.banking)
        .correct_booking(&key_of(&sent.batch), Some(4999))
        .await;
    deliver_what_is_due(&telling).await;
    assert_eq!(ledger.heard(), [sent.held()]);

    returned(&sent, 30_000_000).await;
    sent.all_due().await;
    deliver_what_is_due(&telling).await;

    assert_eq!(ledger.heard(), [sent.held_with(2, "AWAITS_RETURN")]);
    for _ in 0..2 {
        sent.all_due().await;
        deliver_what_is_due(&telling).await;
    }
    assert_eq!(ledger.heard(), [] as [Value; 0]);
    let kept: Vec<(i64, String)> = sqlx::query_as(
        "SELECT hold_number, sent_back FROM payout_batch_delivery
         WHERE kind = 'HOLD' ORDER BY hold_number",
    )
    .fetch_all(sent.database().pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        [(1, "NOTHING".to_owned()), (2, "AWAITS_RETURN".to_owned())]
    );
}

#[tokio::test]
async fn a_return_that_stops_being_proven_is_a_new_hold_though_nothing_else_changed() {
    let sent = sent("MOVEMENT").await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(sent.database(), &ledger.url);
    deliver_what_is_due(&telling).await;
    let (request, _) = returned(&sent, 30_000_000).await;
    ledger.answer(StatusCode::CONFLICT, "");
    sent.all_due().await;
    deliver_what_is_due(&telling).await;
    ledger.answer(StatusCode::OK, "");
    sent.sql("UPDATE payout_batch_delivery SET due_at = statement_timestamp() WHERE kind = 'HOLD'")
        .await;
    deliver_what_is_due(&telling).await;
    assert_eq!(
        ledger.heard().last(),
        Some(&sent.held_with(1, "AWAITS_RETURN"))
    );

    sqlx::query(
        "UPDATE pretend_bank_received_transfer SET received_at = received_at - interval '1 day'
         WHERE request_id = $1",
    )
    .bind(&request)
    .execute(sent.database().pool())
    .await
    .unwrap();
    sent.all_due().await;
    deliver_what_is_due(&telling).await;

    assert_eq!(
        ledger.heard().last(),
        Some(&sent.held_with(2, "BEYOND_THE_RETURN"))
    );
}

#[tokio::test]
async fn what_the_bank_shows_again_after_it_showed_something_else_is_a_new_hold() {
    let sent = sent("MOVEMENT").await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(sent.database(), &ledger.url);
    deliver_what_is_due(&telling).await;
    let (request, _) = returned(&sent, 30_000_000).await;
    ledger.answer(StatusCode::CONFLICT, "");
    sent.all_due().await;
    deliver_what_is_due(&telling).await;

    for (days, sent_back) in [
        (-1, "BEYOND_THE_RETURN"),
        (1, "AWAITS_RETURN"),
        (-1, "BEYOND_THE_RETURN"),
    ] {
        sqlx::query(
            "UPDATE pretend_bank_received_transfer SET received_at = received_at + $2 * interval '1 day'
             WHERE request_id = $1",
        )
        .bind(&request)
        .bind(days)
        .execute(sent.database().pool())
        .await
        .unwrap();
        for _ in 0..2 {
            sent.all_due().await;
            deliver_what_is_due(&telling).await;
        }
        let last: String = sqlx::query_scalar(
            "SELECT sent_back FROM payout_batch_delivery WHERE kind = 'HOLD' ORDER BY hold_number DESC LIMIT 1",
        )
        .fetch_one(sent.database().pool())
        .await
        .unwrap();
        assert_eq!(last, sent_back);
    }

    let holds: i64 =
        sqlx::query_scalar("SELECT count(*) FROM payout_batch_delivery WHERE kind = 'HOLD'")
            .fetch_one(sent.database().pool())
            .await
            .unwrap();
    assert_eq!(holds, 4);
}

#[tokio::test]
async fn a_return_of_a_part_twice_or_taken_back_is_held_and_never_told_as_a_return() {
    for case in ["part", "twice", "taken back"] {
        let sent = sent("MOVEMENT").await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(sent.database(), &ledger.url);
        assert!(telling.deliver_once().await.unwrap());
        ledger.heard();
        let amount = 30_000_000 - i64::from(case == "part");
        let (request, _) = returned(&sent, amount).await;
        match case {
            "twice" => {
                returned(&sent, amount).await;
            }
            "taken back" => bank(&sent.banking).correct_booking(&request, None).await,
            _ => {}
        }

        assert!(telling.deliver_once().await.unwrap(), "{case}");

        assert_eq!(
            ledger.heard(),
            [sent.held_with(1, "AWAITS_RETURN")],
            "{case}"
        );
        sent.is(&[("MOVEMENT", true), ("HOLD", true)]).await;
        assert!(!telling.deliver_once().await.unwrap());
    }
}

#[tokio::test]
async fn a_return_that_is_proven_only_after_the_hold_is_told_beside_it() {
    let sent = sent("MOVEMENT").await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(sent.database(), &ledger.url);
    deliver_what_is_due(&telling).await;
    let (request, number) = returned(&sent, 30_000_000).await;
    bank(&sent.banking)
        .correct_booking(&request, Some(4999))
        .await;
    deliver_what_is_due(&telling).await;
    assert_eq!(
        ledger.heard(),
        [sent.told.clone(), sent.held_with(1, "AWAITS_RETURN")]
    );
    sent.all_due().await;
    deliver_what_is_due(&telling).await;
    assert_eq!(ledger.heard(), [] as [Value; 0]);

    sent.sql("DELETE FROM pretend_bank_booking_correction")
        .await;
    deliver_what_is_due(&telling).await;
    assert_eq!(ledger.heard(), [] as [Value; 0]);
    sent.all_due().await;
    deliver_what_is_due(&telling).await;

    let mut told = sent.told.clone();
    told["kind"] = "RETURN".into();
    told["returnNumber"] = json!(number.to_string());
    told["returnRequestId"] = json!(request);
    assert_eq!(ledger.heard(), [told]);
    sent.is(&[("MOVEMENT", true), ("HOLD", true), ("RETURN", true)])
        .await;
}

#[tokio::test]
async fn a_closed_batch_that_is_looked_at_again_does_not_delay_the_next_outcome() {
    for kind in ["REFUSAL", "CANCELLATION"] {
        let sent = sent(kind).await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(sent.database(), &ledger.url);
        assert!(telling.deliver_once().await.unwrap());
        ledger.heard();
        sent.all_due().await;
        register(&sent.banking, "1007").await;
        let another = batch(5000);
        assert_eq!(sent.sender.prepare(&another).await, StatusCode::ACCEPTED);

        assert!(telling.deliver_once().await.unwrap());

        let heard = ledger.heard();
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0]["attemptKey"], key_of(&another));
    }
}

#[tokio::test]
async fn an_inquiry_that_hears_the_same_answer_looks_at_the_booking_again() {
    let sent = sent("MOVEMENT").await;
    assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
    sent.is(&[("MOVEMENT", false)]).await;
    sent.sql("UPDATE pretend_bank_received_transfer SET refusal_message = 'late'")
        .await;

    assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);

    sent.is(&[("MOVEMENT", false), ("HOLD", false)]).await;
    let answers: Vec<String> = sqlx::query_scalar("SELECT answer FROM payout_batch_bank_evidence")
        .fetch_all(sent.database().pool())
        .await
        .unwrap();
    assert_eq!(answers, ["LANDED"]);
}

#[tokio::test]
async fn a_refusal_for_another_reason_than_the_one_before_is_kept_and_a_repeat_is_not() {
    let sent = sent("REFUSAL").await;
    for code in ["OTHER", "LIMIT_EXCEEDED", "LIMIT_EXCEEDED"] {
        sqlx::query("UPDATE pretend_bank_received_transfer SET refusal_code = $1")
            .bind(code)
            .execute(sent.database().pool())
            .await
            .unwrap();
        assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
    }
    let codes: Vec<String> = sqlx::query_scalar(
        "SELECT refusal_code FROM payout_batch_bank_evidence ORDER BY evidence_id",
    )
    .fetch_all(sent.database().pool())
    .await
    .unwrap();
    assert_eq!(codes.last().map(String::as_str), Some("LIMIT_EXCEEDED"));
    assert!(codes.windows(2).all(|pair| pair[0] != pair[1]), "{codes:?}");
    sent.is(&[("REFUSAL", false)]).await;
}

#[tokio::test]
async fn an_answer_whose_delivery_is_not_kept_is_not_kept_and_two_inquiries_queue_it_once() {
    let banking = registered().await;
    register(&banking, "100-1-processing").await;
    let sender = Sender::start(&banking).await;
    let body = batch(5000);
    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(
        bank(&banking).cancel(&key_of(&body)).await,
        Some(BankLookup::Cancelled)
    );
    let run = |statement: &'static str| {
        let database = banking.database.clone();
        async move {
            sqlx::query(statement)
                .execute(database.pool())
                .await
                .unwrap();
        }
    };
    run("ALTER TABLE payout_batch_delivery ADD CONSTRAINT fails CHECK (false)").await;
    assert_eq!(sender.inquire(&body).await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(evidence(&banking, &body).await, ["NO_ANSWER"]);
    run("ALTER TABLE payout_batch_delivery DROP CONSTRAINT fails").await;

    let answers = tokio::join!(sender.inquire(&body), sender.inquire(&body));

    assert_eq!(answers, (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
    assert_eq!(evidence(&banking, &body).await, ["NO_ANSWER", "CANCELLED"]);
    assert_eq!(
        queued(&banking).await,
        [(key_of(&body), "CANCELLATION".to_owned(), None)]
    );
}
