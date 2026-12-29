use reqwest::StatusCode;
use serde_json::{Value, json};

use super::{
    evidence::{EvidenceLedger, deliver_what_is_due, worker},
    support::{
        Banking,
        payout_sender::{Ledger, Sender, batch, evidence, key_of, queued, register, registered},
    },
};

const STAFF: &str = "ops-1";

fn because(note: &str) -> Value {
    json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": note, "reference": "CASE-7"})
}

struct Sent {
    banking: Banking,
    sender: Sender,
    batch: Value,
}

impl Sent {
    async fn to(suffix: &str) -> Self {
        let banking = registered().await;
        register(&banking, &format!("100-1{suffix}")).await;
        let sender = Sender::start(&banking).await;
        let batch = batch(5000);
        assert_eq!(sender.prepare(&batch).await, StatusCode::ACCEPTED);
        assert_eq!(sender.inquire(&batch).await, StatusCode::ACCEPTED);
        Self {
            banking,
            sender,
            batch,
        }
    }

    async fn cancel(&self) -> (StatusCode, Value) {
        self.sender
            .ask_to_cancel(STAFF, &self.batch, &because("the merchant waits"))
            .await
    }

    async fn cancelled(&self) -> Value {
        let (status, asked) = self.cancel().await;
        assert_eq!(status, StatusCode::CREATED, "{asked}");
        asked
    }

    async fn sql(&self, statement: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
            .execute(self.banking.database.pool())
            .await
            .unwrap();
    }

    async fn number_of_the_bank(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT transaction_number FROM pretend_bank_received_transfer WHERE request_id = $1",
        )
        .bind(key_of(&self.batch))
        .fetch_one(self.banking.database.pool())
        .await
        .unwrap()
    }

    async fn holds(&self) -> Vec<(i64, String, Option<i64>)> {
        sqlx::query_as(
            "SELECT hold_number, held_because, cancelled_number FROM payout_batch_delivery
             WHERE kind = 'HOLD' ORDER BY hold_number",
        )
        .fetch_all(self.banking.database.pool())
        .await
        .unwrap()
    }

    async fn kinds(&self) -> Vec<String> {
        queued(&self.banking)
            .await
            .into_iter()
            .map(|(_, kind, _)| kind)
            .collect()
    }

    async fn bank_received(&self) -> Vec<(Option<i64>, bool, bool)> {
        sqlx::query_as(
            "SELECT amount, cancelled, money_moved FROM pretend_bank_received_transfer ORDER BY transaction_number",
        )
        .fetch_all(self.banking.database.pool())
        .await
        .unwrap()
    }

    async fn all_due(&self) {
        self.sql("UPDATE payout_batch_delivery SET due_at = statement_timestamp()")
            .await;
    }
}

fn hold(number: i64, because: &str, cancelled: Option<i64>) -> (i64, String, Option<i64>) {
    (number, because.to_owned(), cancelled)
}

#[tokio::test]
async fn a_cancel_the_bank_confirms_is_told_in_a_hold_and_the_batch_is_never_closed_or_sent_alone()
{
    let sent = Sent::to("-processing").await;
    assert_eq!(
        evidence(&sent.banking, &sent.batch).await,
        ["NO_ANSWER", "STILL_PROCESSING"]
    );
    assert_eq!(sent.kinds().await, [] as [&str; 0]);
    let number = sent.number_of_the_bank().await;

    let asked = sent.cancelled().await;

    assert_eq!(
        json!([
            asked["batchId"],
            asked["answer"],
            asked["cancelledNumber"],
            asked["askedBy"],
            asked["reasonCode"],
            asked["reason"],
            asked["reference"]
        ]),
        json!([
            sent.batch["batchId"],
            "CANCELLED",
            number.to_string(),
            STAFF,
            "CONFIRMED_WITH_THE_OTHER_SIDE",
            "the merchant waits",
            "CASE-7"
        ]),
        "{asked}"
    );
    assert!(
        asked["askedAt"].is_string() && asked["cancelId"].is_string(),
        "{asked}"
    );
    assert_eq!(
        evidence(&sent.banking, &sent.batch).await,
        ["NO_ANSWER", "STILL_PROCESSING", "CANCELLED"]
    );
    assert_eq!(sent.holds().await, [hold(1, "CANCEL_ASKED", Some(number))]);
    sent.sender.ledger(Ledger::Grants);
    let grants = sent.sender.asked();
    for _ in 0..2 {
        assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
        assert_eq!(sent.sender.prepare(&sent.batch).await, StatusCode::ACCEPTED);
    }
    assert_eq!(sent.kinds().await, ["HOLD"]);
    assert_eq!(sent.holds().await, [hold(1, "CANCEL_ASKED", Some(number))]);
    assert_eq!(sent.sender.asked(), grants);
    assert_eq!(sent.bank_received().await, [(Some(5000), true, false)]);

    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(&sent.banking.database, &ledger.url);
    deliver_what_is_due(&telling).await;
    let heard = ledger.heard();
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(
        json!([
            heard[0]["kind"],
            heard[0]["holdNumber"],
            heard[0]["cancelledNumber"],
            heard[0]["sentBack"],
            heard[0]["attemptKey"]
        ]),
        json!([
            "HOLD",
            1,
            number.to_string(),
            "NOTHING",
            key_of(&sent.batch)
        ]),
        "{heard:?}"
    );
    for _ in 0..2 {
        sent.all_due().await;
        deliver_what_is_due(&telling).await;
    }
    assert_eq!(ledger.heard(), [] as [Value; 0]);
    assert_eq!(sent.kinds().await, ["HOLD"]);

    let again = sent.cancelled().await;
    assert_ne!(again["cancelId"], asked["cancelId"]);
    assert_eq!(again["cancelledNumber"], number.to_string());
    assert_eq!(sent.holds().await, [hold(1, "CANCEL_ASKED", Some(number))]);
    let (status, listed) = sent.sender.asked_to_cancel(&sent.batch).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["cancelledNumber"], number.to_string(), "{listed}");
    assert_eq!(
        json!([listed["cancelRequests"][0], listed["cancelRequests"][1]]),
        json!([again, asked]),
        "{listed}"
    );
}

#[tokio::test]
async fn a_bank_that_refused_and_moved_nothing_confirms_that_it_will_not_pay() {
    let sent = Sent::to("-refused").await;
    assert_eq!(sent.kinds().await, ["REFUSAL"]);
    sent.sql(
        "UPDATE pretend_bank_received_transfer SET bank_decision = 'ACCEPTED', refusal_code = NULL, \
           refusal_message = NULL",
    )
    .await;
    assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
    sent.sql(
        "UPDATE pretend_bank_received_transfer SET bank_decision = 'REFUSED', refusal_code = 'OTHER', \
           refusal_message = 'Refused'",
    )
    .await;
    assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
    assert_eq!(
        evidence(&sent.banking, &sent.batch).await,
        ["REFUSED", "STILL_PROCESSING", "REFUSED"]
    );
    assert_eq!(sent.kinds().await, ["REFUSAL", "HOLD", "HOLD"]);
    let number = sent.number_of_the_bank().await;

    let asked = sent.cancelled().await;

    assert_eq!(
        json!([asked["answer"], asked["cancelledNumber"]]),
        json!(["REFUSED", number.to_string()]),
        "{asked}"
    );
    assert_eq!(
        sent.holds().await,
        [
            hold(1, "BANK_ANSWER", None),
            hold(2, "BANK_ANSWER", None),
            hold(3, "CANCEL_ASKED", Some(number))
        ]
    );
    assert_eq!(sent.bank_received().await, [(Some(5000), false, false)]);
}

#[tokio::test]
async fn a_cancel_is_not_asked_of_a_batch_that_was_never_sent_or_whose_outcome_is_proven() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let unknown = batch(5000);
    let (status, refused) = sender
        .ask_to_cancel(STAFF, &unknown, &because("unknown"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_BATCH_NOT_FOUND", "{refused}");
    let (status, refused) = sender.asked_to_cancel(&unknown).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");

    sender.ledger(Ledger::Refuses);
    let unsent = batch(5000);
    assert_eq!(sender.prepare(&unsent).await, StatusCode::CONFLICT);
    let (status, refused) = sender
        .ask_to_cancel(STAFF, &unsent, &because("unsent"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_BATCH_NOT_SENT", "{refused}");
    let (status, listed) = sender.asked_to_cancel(&unsent).await;
    assert_eq!(
        (status, &listed),
        (
            StatusCode::OK,
            &json!({"cancelRequests": [], "cancelledNumber": null})
        )
    );
    sender.ledger(Ledger::Grants);
    assert_eq!(sender.prepare(&unsent).await, StatusCode::ACCEPTED);
    assert_eq!(queued(&banking).await.len(), 1);

    let (status, refused) = sender
        .ask_to_cancel(STAFF, &unsent, &because("moved"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_BATCH_OUTCOME_PROVEN", "{refused}");

    let refused_alone = Sent::to("-refused").await;
    let (status, refused) = refused_alone.cancel().await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_BATCH_OUTCOME_PROVEN", "{refused}");
    assert_eq!(refused_alone.kinds().await, ["REFUSAL"]);
    assert_eq!(
        evidence(&refused_alone.banking, &refused_alone.batch).await,
        ["REFUSED"]
    );

    let sent = Sent::to("-processing").await;
    let (status, refused) = sent
        .sender
        .ask_to_cancel("", &sent.batch, &because("nobody"))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "STAFF_NOT_NAMED", "{refused}");
    let (status, refused) = sent
        .sender
        .ask_to_cancel(STAFF, &sent.batch, &json!({"reasonCode": "OTHER"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "REVIEW_REASON_REQUIRED", "{refused}");
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, to_bank_account_number, amount, status, requested_at) \
         VALUES ($1, '100-1-processing', 5000, 'REQUESTED', now())",
    )
    .bind(key_of(&sent.batch))
    .execute(sent.banking.database.pool())
    .await
    .unwrap();
    let (status, refused) = sent.cancel().await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"], "PAYOUT_REQUEST_OF_ANOTHER_TRANSFER",
        "{refused}"
    );
    assert_eq!(sent.kinds().await, [] as [&str; 0]);
    assert_eq!(sent.bank_received().await, [(Some(5000), false, false)]);
}

#[tokio::test]
async fn a_bank_that_does_not_answer_or_does_not_know_the_transfer_confirms_nothing() {
    for (suffix, answer, then, received) in [
        (
            "-uncancellable",
            "NO_ANSWER",
            vec!["HOLD"],
            (Some(5000), false, false),
        ),
        (
            "-pays-late",
            "NO_ANSWER",
            vec!["HOLD", "MOVEMENT"],
            (Some(5000), false, true),
        ),
        (
            "-refused-moved",
            "REFUSED_BUT_MOVED",
            vec!["HOLD"],
            (Some(5000), false, true),
        ),
    ] {
        let sent = Sent::to(suffix).await;

        let asked = sent.cancelled().await;

        assert_eq!(
            json!([asked["answer"], asked["cancelledNumber"]]),
            json!([answer, null]),
            "{suffix} {asked}"
        );
        assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
        let mut kinds = sent.kinds().await;
        kinds.sort();
        kinds.dedup();
        assert_eq!(kinds, then, "{suffix}");
        assert!(
            sent.holds()
                .await
                .iter()
                .all(|(_, _, cancelled)| cancelled.is_none()),
            "{suffix}"
        );
        assert_eq!(sent.bank_received().await, [received], "{suffix}");
        let (_, listed) = sent.sender.asked_to_cancel(&sent.batch).await;
        assert_eq!(listed["cancelledNumber"], json!(null), "{suffix} {listed}");
    }

    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    sender.ledger(Ledger::Refuses);
    let lost = batch(5000);
    assert_eq!(sender.prepare(&lost).await, StatusCode::CONFLICT);
    sqlx::raw_sql(
        "INSERT INTO payout_batch_bank_evidence (batch_id, answer) SELECT batch_id, 'NO_ANSWER' FROM payout_batch_attempt",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();
    let sent = Sent {
        banking,
        sender,
        batch: lost,
    };

    let asked = sent.cancelled().await;

    assert_eq!(
        json!([asked["answer"], asked["cancelledNumber"]]),
        json!(["CANCELLED", null]),
        "{asked}"
    );
    assert_eq!(sent.bank_received().await, [(None, true, false)]);
    assert_eq!(sent.holds().await, [hold(1, "CANCEL_ASKED", None)]);
    sent.sender.ledger(Ledger::Grants);
    assert_eq!(sent.sender.prepare(&sent.batch).await, StatusCode::ACCEPTED);
    assert_eq!(sent.sender.asked(), 1);
    assert_eq!(sent.bank_received().await, [(None, true, false)]);
}

#[tokio::test]
async fn what_the_bank_shows_after_it_confirmed_a_cancel_is_told_in_a_new_hold_without_the_number()
{
    const LINE: &str = "INSERT INTO bank_statement (day, revision, account, opening_balance, closing_balance, line_count)
        SELECT (received_at AT TIME ZONE 'Asia/Tokyo')::date, 1, from_account, amount, 0, 1 FROM pretend_bank_received_transfer;
        INSERT INTO bank_statement_line (day, revision, transaction_number, request_id, amount, booked_at)
        SELECT (received_at AT TIME ZONE 'Asia/Tokyo')::date, 1, transaction_number, request_id, -amount, received_at
        FROM pretend_bank_received_transfer";
    for (shown, inquired) in [
        (LINE, false),
        (
            "UPDATE pretend_bank_received_transfer SET cancelled = false",
            true,
        ),
        (
            "UPDATE pretend_bank_received_transfer SET cancelled = false",
            false,
        ),
        (
            "UPDATE pretend_bank_received_transfer SET pays_late = true",
            false,
        ),
        (
            "INSERT INTO pretend_bank_booking_correction (transaction_number, amount, corrected_at)
             SELECT transaction_number, amount - 1, now() FROM pretend_bank_received_transfer",
            false,
        ),
        (
            "INSERT INTO payout_batch_bank_evidence (batch_id, answer)
             SELECT batch_id, 'STILL_PROCESSING' FROM payout_batch_attempt",
            false,
        ),
        (
            "INSERT INTO payout_batch_bank_evidence (batch_id, answer)
             SELECT batch_id, 'LANDED' FROM payout_batch_attempt;
             INSERT INTO payout_batch_bank_evidence (batch_id, answer)
             SELECT batch_id, 'CANCELLED' FROM payout_batch_attempt",
            false,
        ),
        (
            "INSERT INTO payout_batch_delivery (batch_id, kind, transaction_number, acknowledged_at)
             SELECT batch_id, 'RETURN', 999, statement_timestamp() FROM payout_batch_attempt",
            false,
        ),
    ] {
        let sent = Sent::to("-processing").await;
        let number = sent.number_of_the_bank().await;
        sent.cancelled().await;
        let ledger = EvidenceLedger::answering(StatusCode::OK).await;
        let telling = worker(&sent.banking.database, &ledger.url);
        deliver_what_is_due(&telling).await;
        assert_eq!(ledger.heard().len(), 1);

        sent.sql(shown).await;
        if inquired {
            assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
        }
        sent.all_due().await;
        deliver_what_is_due(&telling).await;

        let holds = sent.holds().await;
        assert_eq!(
            holds.iter().map(|(n, _, c)| (*n, *c)).collect::<Vec<_>>(),
            [(1, Some(number)), (2, None)],
            "{shown}"
        );
        let heard = ledger.heard();
        assert_eq!(heard.len(), 1, "{shown} {heard:?}");
        assert_eq!(
            json!([heard[0]["holdNumber"], heard[0].get("cancelledNumber")]),
            json!([2, null]),
            "{shown}"
        );
        let (_, listed) = sent.sender.asked_to_cancel(&sent.batch).await;
        assert_eq!(listed["cancelledNumber"], json!(null), "{shown} {listed}");
        for _ in 0..2 {
            sent.all_due().await;
            deliver_what_is_due(&telling).await;
        }
        assert_eq!(sent.holds().await.len(), 2, "{shown}");
    }
}

#[tokio::test]
async fn a_cancel_that_the_bank_confirms_again_after_it_wavered_is_told_in_one_more_hold() {
    let sent = Sent::to("-processing").await;
    let number = sent.number_of_the_bank().await;
    sent.cancelled().await;
    let ledger = EvidenceLedger::answering(StatusCode::OK).await;
    let telling = worker(&sent.banking.database, &ledger.url);
    deliver_what_is_due(&telling).await;
    sent.sql("UPDATE pretend_bank_received_transfer SET cancelled = false")
        .await;
    assert_eq!(sent.sender.inquire(&sent.batch).await, StatusCode::ACCEPTED);
    sent.all_due().await;
    deliver_what_is_due(&telling).await;
    assert_eq!(sent.holds().await.len(), 2);

    let again = sent.cancelled().await;

    assert_eq!(again["cancelledNumber"], number.to_string(), "{again}");
    assert_eq!(
        sent.holds()
            .await
            .iter()
            .map(|(n, _, c)| (*n, *c))
            .collect::<Vec<_>>(),
        [(1, Some(number)), (2, None), (3, Some(number))]
    );
    assert_eq!(
        evidence(&sent.banking, &sent.batch).await,
        [
            "NO_ANSWER",
            "STILL_PROCESSING",
            "CANCELLED",
            "STILL_PROCESSING",
            "CANCELLED"
        ]
    );
}

#[tokio::test]
async fn a_cancel_and_a_send_at_once_never_leave_a_cancel_of_a_transfer_the_bank_books_later() {
    for round in 0..8 {
        let banking = registered().await;
        register(&banking, "100-1-processing").await;
        let sender = Sender::start(&banking).await;
        let batch = batch(5000);
        let sent = Sent {
            banking,
            sender,
            batch,
        };

        let (prepared, (status, asked)) = tokio::join!(sent.sender.prepare(&sent.batch), async {
            if round % 2 == 0 {
                tokio::task::yield_now().await;
            }
            sent.cancel().await
        });

        assert_eq!(prepared, StatusCode::ACCEPTED);
        let received = sent.bank_received().await;
        match status {
            StatusCode::CREATED => {
                assert_eq!(
                    received,
                    [(Some(5000), true, false)],
                    "round {round} {asked}"
                );
                assert!(
                    asked["cancelledNumber"].is_string(),
                    "round {round} {asked}"
                );
            }
            StatusCode::CONFLICT | StatusCode::NOT_FOUND => {
                assert_eq!(
                    received,
                    [(Some(5000), false, false)],
                    "round {round} {asked}"
                );
                assert_eq!(sent.holds().await, [], "round {round}");
            }
            other => panic!("round {round} {other} {asked}"),
        }
        assert_eq!(sent.sender.asked(), 1, "round {round}");
    }
}

#[tokio::test]
async fn a_cancel_that_fails_before_its_commit_leaves_nothing_at_the_bank_and_is_asked_again() {
    let sent = Sent::to("-processing").await;
    let number = sent.number_of_the_bank().await;
    let mut holder = sent.banking.database.begin().await.unwrap();
    sqlx::raw_sql("LOCK TABLE payout_batch_cancel_request IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let (status, lost) = sent
        .sender
        .ask_to_cancel(STAFF, &sent.batch, &because("lost"))
        .await;
    holder.rollback().await.unwrap();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{lost}");
    assert_eq!(sent.bank_received().await, [(Some(5000), false, false)]);
    assert_eq!(
        evidence(&sent.banking, &sent.batch).await,
        ["NO_ANSWER", "STILL_PROCESSING"]
    );
    assert_eq!(sent.holds().await, []);
    let (_, listed) = sent.sender.asked_to_cancel(&sent.batch).await;
    assert_eq!(listed["cancelRequests"], json!([]), "{listed}");

    let asked = sent.cancelled().await;
    assert_eq!(asked["cancelledNumber"], number.to_string(), "{asked}");
    assert_eq!(sent.holds().await, [hold(1, "CANCEL_ASKED", Some(number))]);
}
