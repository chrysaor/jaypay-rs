use reqwest::StatusCode;
use serde_json::{Value, json};

use super::{
    evidence::{EvidenceLedger, deliver_what_is_due, worker},
    support::{
        Banking,
        payout_sender::{Ledger, Sender, batch, key_of, paid_to, queued, registered, terms_of},
    },
};

const NOT_SENT: &str = "INSERT INTO payout_batch_delivery (batch_id, kind)
     SELECT batch_id, 'NOT_SENT' FROM payout_batch_attempt";
const ALL_DUE: &str = "UPDATE payout_batch_delivery SET due_at = statement_timestamp()";
const NO_ANSWER: &str = "INSERT INTO payout_batch_bank_evidence (batch_id, answer)
     SELECT batch_id, 'NO_ANSWER' FROM payout_batch_attempt";
const SEEN_AT_THE_BANK: &str = "INSERT INTO payout_batch_bank_evidence (batch_id, answer)
     SELECT batch_id, 'STILL_PROCESSING' FROM payout_batch_attempt";

struct Closed {
    banking: Banking,
    sender: Sender,
    batch: Value,
}

impl Closed {
    async fn start() -> Self {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        sender.ledger(Ledger::Refuses);
        let batch = batch(30_000_000);
        sender.prepare(&batch).await;
        let closed = Self {
            banking,
            sender,
            batch,
        };
        closed.sql(NOT_SENT).await;
        closed
    }

    async fn sql(&self, statement: &'static str) {
        sqlx::raw_sql(statement)
            .execute(self.banking.database.pool())
            .await
            .unwrap();
    }

    fn told(&self) -> Value {
        let mut told = terms_of(&self.batch);
        told["accountId"] = json!("1");
        told["attemptKey"] = json!(key_of(&self.batch));
        told["kind"] = json!("NOT_SENT");
        told
    }

    async fn kinds(&self) -> Vec<String> {
        queued(&self.banking)
            .await
            .into_iter()
            .map(|(_, kind, _)| kind)
            .collect()
    }
}

#[tokio::test]
async fn a_batch_closed_as_not_sent_is_told_without_a_number_and_never_leaves() {
    let closed = Closed::start().await;
    let ledger = EvidenceLedger::answering(StatusCode::SERVICE_UNAVAILABLE).await;
    let telling = worker(&closed.banking.database, &ledger.url);
    assert!(telling.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), [closed.told()]);
    ledger.answer(StatusCode::OK, "");
    closed.sql(ALL_DUE).await;
    assert!(telling.deliver_once().await.unwrap());
    assert_eq!(ledger.heard(), [closed.told()]);

    closed.sender.ledger(Ledger::Grants);
    closed.sender.prepare(&closed.batch).await;
    closed.sender.inquire(&closed.batch).await;
    closed.sql(NO_ANSWER).await;
    closed.sql(ALL_DUE).await;
    deliver_what_is_due(&telling).await;

    assert_eq!(paid_to(&closed.banking).await, []);
    assert_eq!(closed.kinds().await, ["NOT_SENT"]);
    assert_eq!(ledger.heard(), [] as [Value; 0]);
}

#[tokio::test]
async fn a_trace_at_the_bank_holds_a_batch_closed_as_not_sent_before_and_after_it_is_told() {
    for told_first in [false, true] {
        let closed = Closed::start().await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(&closed.banking.database, &ledger.url);
        if told_first {
            assert!(telling.deliver_once().await.unwrap());
            assert_eq!(ledger.heard(), [closed.told()]);
        }

        closed.sql(SEEN_AT_THE_BANK).await;
        closed.sql(ALL_DUE).await;
        deliver_what_is_due(&telling).await;

        assert_eq!(closed.kinds().await, ["NOT_SENT", "HOLD"]);
        let heard: Vec<_> = ledger
            .heard()
            .into_iter()
            .map(|told| told["kind"].clone())
            .collect();
        assert_eq!(heard, ["HOLD"], "{told_first}");
    }
}

#[tokio::test]
async fn a_batch_keeps_one_outcome_and_not_sent_names_no_transfer() {
    let closed = Closed::start().await;
    for (statement, constraint) in [
        (
            "INSERT INTO payout_batch_delivery (batch_id, kind, transaction_number)
             SELECT batch_id, 'MOVEMENT', 71 FROM payout_batch_attempt",
            "payout_batch_delivery_one_outcome",
        ),
        (
            "UPDATE payout_batch_delivery SET transaction_number = 71",
            "payout_batch_delivery_names_what_the_bank_booked",
        ),
    ] {
        let failure = sqlx::raw_sql(statement)
            .execute(closed.banking.database.pool())
            .await
            .unwrap_err();
        assert_eq!(
            failure.as_database_error().unwrap().constraint(),
            Some(constraint)
        );
    }
}
