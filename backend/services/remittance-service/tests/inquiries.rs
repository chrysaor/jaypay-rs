mod support;

use jaypay_common::metrics::Metrics;
use remittance_service::{Gauges, sweep_once};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Remittance, StoredBank, jaypay::REFUSAL_CODE, jaypay::REFUSAL_MESSAGE, request_id, to_bank,
};

const STAFF: &str = "operator-kim";

struct Waiting {
    remittance: Remittance,
    sender: String,
    account: String,
    request_id: String,
    id: String,
}

impl Waiting {
    async fn for_the_bank() -> Self {
        let remittance = Remittance::start().await;
        let sender = remittance.jaypay.member_with_balance(10000);
        let account = format!("1002-{}", request_id());
        remittance.jaypay.with(|ledger| {
            ledger
                .accounts_the_bank_is_silent_about
                .insert(account.clone())
        });
        let request_id = request_id();
        let (status, body) = remittance
            .post(&to_bank(&request_id, &sender, "jay-bank", &account, "2500"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(remittance.stored_status(&request_id).await, "TRANSFERRING");
        let id = remittance.stored_remittance_id(&request_id).await;
        Self {
            remittance,
            sender,
            account,
            request_id,
            id,
        }
    }

    async fn in_review() -> Self {
        let waiting = Self::for_the_bank().await;
        for _ in 0..3 {
            waiting.remittance.sweep().await;
        }
        sqlx::query(
            "UPDATE remittance SET bank_unreached_since = bank_unreached_since - interval '2 hours' \
             WHERE request_id = $1",
        )
        .bind(&waiting.request_id)
        .execute(waiting.remittance.database.pool())
        .await
        .unwrap();
        assert_eq!(waiting.reviews().await.len(), 1);
        waiting
    }

    fn bank_answers(&self, outcome: &str) {
        self.remittance
            .jaypay
            .answers_inquiries_about(&self.account, outcome);
    }

    async fn status(&self) -> String {
        self.remittance.stored_status(&self.request_id).await
    }

    async fn bank(&self) -> StoredBank {
        self.remittance.stored_bank(&self.request_id).await
    }

    fn transfer_id(&self) -> String {
        format!("remittance-{}-transfer", self.id)
    }

    fn sent(&self) -> usize {
        self.remittance.jaypay.asked_ids(&self.account).len()
    }

    fn inquired(&self) -> usize {
        self.remittance.jaypay.inquired(&self.transfer_id())
    }

    fn landed(&self) -> usize {
        self.remittance.jaypay.transfers_to(&self.account).len()
    }

    fn balance(&self) -> i64 {
        self.remittance.jaypay.balance(&self.sender)
    }

    async fn reviews(&self) -> Vec<Value> {
        let (status, body) = self
            .remittance
            .send(
                self.remittance
                    .client()
                    .get(format!("{}/remittance/reviews", self.remittance.service)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["reviews"].as_array().unwrap().clone()
    }

    async fn act(&self, action: &str, body: Value) -> (StatusCode, Value) {
        self.remittance
            .send(
                self.remittance
                    .client()
                    .post(format!(
                        "{}/remittance/reviews/{}/{action}",
                        self.remittance.service, self.id
                    ))
                    .header("x-jaypay-staff", STAFF)
                    .json(&body),
            )
            .await
    }

    async fn refund_by_hand(&self) -> (StatusCode, Value) {
        self.act(
            "refund",
            json!({ "reasonCode": "SYSTEM_FAULT", "reason": "The bank never sent it", "reference": "CASE-1" }),
        )
        .await
    }

    async fn outcomes(&self) -> Vec<(String, String)> {
        sqlx::query_as(
            "SELECT action, outcome FROM review_action WHERE remittance_id = $1::uuid ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.remittance.database.pool())
        .await
        .unwrap()
    }
}

fn stored(answer: &str) -> StoredBank {
    StoredBank {
        answer: Some(answer.to_owned()),
        refusal_code: None,
        refusal_message: None,
        mismatch: false,
        answered: true,
        processing: false,
    }
}

fn refused(answer: &str, mismatch: bool) -> StoredBank {
    StoredBank {
        refusal_code: Some(REFUSAL_CODE.to_owned()),
        refusal_message: Some(REFUSAL_MESSAGE.to_owned()),
        mismatch,
        ..stored(answer)
    }
}

fn outcome(action: &str, outcome: &str) -> (String, String) {
    (action.to_owned(), outcome.to_owned())
}

#[tokio::test]
async fn a_transfer_the_bank_applied_is_completed_after_an_inquiry_without_sending_it_again() {
    let waiting = Waiting::for_the_bank().await;
    waiting.bank_answers("APPLIED");

    waiting.remittance.sweep().await;

    assert_eq!(waiting.status().await, "COMPLETED");
    assert_eq!(waiting.bank().await, stored("APPLIED"));
    assert_eq!(
        (waiting.sent(), waiting.inquired(), waiting.landed()),
        (1, 1, 1)
    );
    assert_eq!(waiting.balance(), 7500);
    assert_eq!(waiting.remittance.jaypay.confirmed_transfers().len(), 1);
}

#[tokio::test]
async fn a_transfer_the_bank_refused_is_refunded_and_keeps_the_code_and_words_of_the_refusal() {
    let waiting = Waiting::for_the_bank().await;
    waiting.bank_answers("REFUSED");

    waiting.remittance.sweep().await;

    assert_eq!(waiting.status().await, "REFUNDED");
    assert_eq!(waiting.bank().await, refused("REFUSED", false));
    assert_eq!((waiting.sent(), waiting.landed()), (1, 0));
    assert_eq!(waiting.balance(), 10000);
}

#[tokio::test]
async fn a_transfer_the_bank_never_received_is_refunded_and_never_sent_again() {
    let waiting = Waiting::for_the_bank().await;
    waiting.bank_answers("NEVER_RECEIVED");

    waiting.remittance.sweep().await;
    waiting.remittance.sweep().await;

    assert_eq!(waiting.status().await, "REFUNDED");
    assert_eq!(waiting.bank().await, stored("NEVER_RECEIVED"));
    assert_eq!(
        (waiting.sent(), waiting.inquired(), waiting.landed()),
        (1, 1, 0)
    );
    assert_eq!(waiting.balance(), 10000);
}

#[tokio::test]
async fn a_transfer_the_bank_refused_although_its_money_moved_completes_and_waits_for_a_person_to_confirm_it()
 {
    let waiting = Waiting::for_the_bank().await;
    waiting.bank_answers("REFUSED_BUT_MOVED");

    waiting.remittance.sweep().await;
    let listed = waiting.reviews().await;
    let refund = waiting.refund_by_hand().await;
    let without_evidence = waiting
        .act(
            "confirm-bank-mismatch",
            json!({ "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank statement shows the money left" }),
        )
        .await;
    let confirmed = waiting
        .act(
            "confirm-bank-mismatch",
            json!({ "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank statement shows the money left", "reference": "STATEMENT-7" }),
        )
        .await;

    assert_eq!(waiting.status().await, "COMPLETED");
    assert_eq!(waiting.bank().await, refused("REFUSED_BUT_MOVED", true));
    assert_eq!((waiting.landed(), waiting.balance()), (1, 7500));
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["reviewReason"], "BANK_ANSWER_MISMATCH");
    assert_eq!(listed[0]["state"], "COMPLETED");
    assert_eq!(listed[0]["bankAnswer"], "REFUSED_BUT_MOVED");
    assert_eq!(listed[0]["bankAnswerMismatch"], true);
    assert_eq!(listed[0]["refusalCode"], REFUSAL_CODE);
    assert_eq!(listed[0]["refusalMessage"], REFUSAL_MESSAGE);
    assert_eq!(
        listed[0]["lastError"],
        "The bank refused the transfer although its money moved, so the remittance completed. Confirm it with the evidence from the bank"
    );
    assert_eq!(refund.0, StatusCode::CONFLICT, "{}", refund.1);
    assert_eq!(refund.1["error"], "ACTION_DOES_NOT_FIT");
    assert_eq!(without_evidence.0, StatusCode::BAD_REQUEST);
    assert_eq!(without_evidence.1["error"], "REVIEW_REFERENCE_REQUIRED");
    assert_eq!(confirmed.0, StatusCode::OK, "{}", confirmed.1);
    assert_eq!(confirmed.1["remittanceStatus"], "COMPLETED");
    assert_eq!(waiting.reviews().await, Vec::<Value>::new());
    assert_eq!(
        waiting.outcomes().await,
        [outcome("CONFIRM_BANK_MISMATCH", "ACCEPTED")]
    );
}

#[tokio::test]
async fn a_transfer_answered_as_refused_with_its_money_moved_completes_as_a_mismatch_at_once() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let account = format!("1002-{}", request_id());
    remittance
        .jaypay
        .with(|ledger| ledger.refused_but_moved_accounts.insert(account.clone()));
    let request_id = request_id();

    let answer = remittance
        .remit(&to_bank(&request_id, &sender, "jay-bank", &account, "2500"))
        .await;

    assert_eq!(answer["remittanceStatus"], "COMPLETED", "{answer}");
    assert_eq!(
        remittance.stored_bank(&request_id).await,
        refused("REFUSED_BUT_MOVED", true)
    );
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.transfers_to(&account).len(), 1);
}

#[tokio::test]
async fn a_transfer_the_bank_still_processes_is_asked_about_past_the_sweep_limit_and_listed_once_it_takes_too_long()
 {
    let waiting = Waiting::for_the_bank().await;
    waiting.bank_answers("STILL_PROCESSING");

    for _ in 0..5 {
        waiting.remittance.sweep().await;
    }
    let before = waiting.reviews().await;
    sqlx::query(
        "UPDATE remittance SET bank_processing_since = bank_processing_since - interval '2 hours' \
         WHERE request_id = $1",
    )
    .bind(&waiting.request_id)
    .execute(waiting.remittance.database.pool())
    .await
    .unwrap();
    let after = waiting.reviews().await;

    assert_eq!(waiting.status().await, "TRANSFERRING");
    assert_eq!(
        waiting.bank().await,
        StoredBank {
            processing: true,
            ..stored("STILL_PROCESSING")
        }
    );
    assert_eq!((waiting.sent(), waiting.inquired()), (1, 5));
    assert_eq!(waiting.balance(), 7500);
    assert_eq!(before, Vec::<Value>::new());
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["reviewReason"], "BANK_STILL_PROCESSING");
    assert_eq!(after[0]["bankAnswer"], "STILL_PROCESSING");
    assert!(after[0]["bankProcessingSince"].is_string(), "{}", after[0]);
    let refund = waiting.refund_by_hand().await;
    assert_eq!(refund.0, StatusCode::CONFLICT, "{}", refund.1);
    assert_eq!(refund.1["error"], "BANK_ANSWER_UNKNOWN");
    assert_eq!(
        waiting.outcomes().await,
        [
            outcome("REFUND", "STARTED"),
            outcome("REFUND", "BANK_STILL_PROCESSING"),
        ]
    );

    waiting.bank_answers("APPLIED");
    waiting.remittance.sweep().await;
    assert_eq!(waiting.status().await, "COMPLETED");
    assert_eq!(waiting.landed(), 1);
}

#[tokio::test]
async fn a_transfer_being_sent_or_one_the_bank_did_not_answer_about_changes_nothing_and_is_asked_about_again()
 {
    for answer in ["BEING_SENT", "BANK_DID_NOT_ANSWER"] {
        let waiting = Waiting::for_the_bank().await;
        waiting.bank_answers(answer);

        waiting.remittance.sweep().await;
        waiting.remittance.sweep().await;

        assert_eq!(waiting.status().await, "TRANSFERRING", "{answer}");
        assert_eq!(waiting.bank().await, stored(answer));
        assert_eq!((waiting.sent(), waiting.inquired()), (1, 2), "{answer}");
        assert_eq!(waiting.balance(), 7500);
    }
}

#[tokio::test]
async fn a_transfer_banking_service_does_not_answer_the_inquiry_about_is_asked_about_again_and_not_sent()
 {
    let waiting = Waiting::for_the_bank().await;
    waiting
        .remittance
        .jaypay
        .with(|ledger| ledger.inquiries_silent = true);

    waiting.remittance.sweep().await;

    assert_eq!(waiting.status().await, "TRANSFERRING");
    assert_eq!(waiting.bank().await, stored("BANKING_DID_NOT_ANSWER"));
    assert_eq!((waiting.sent(), waiting.inquired()), (1, 1));
}

#[tokio::test]
async fn a_transfer_the_bank_has_no_record_of_is_sent_once_more_and_completes() {
    let waiting = Waiting::for_the_bank().await;
    waiting.bank_answers("NO_TRANSFER");
    waiting.remittance.jaypay.with(|ledger| {
        ledger.accounts_the_bank_is_silent_about.clear();
        ledger.asked_without_an_answer.clear();
    });

    waiting.remittance.sweep().await;

    assert_eq!(waiting.status().await, "COMPLETED");
    assert_eq!(waiting.bank().await, stored("APPLIED"));
    assert_eq!(
        (waiting.sent(), waiting.inquired(), waiting.landed()),
        (2, 1, 1)
    );
    assert_eq!(waiting.balance(), 7500);
}

#[tokio::test]
async fn a_refund_by_hand_of_a_transfer_the_bank_applied_is_refused_and_the_remittance_completes() {
    let waiting = Waiting::in_review().await;
    waiting.bank_answers("APPLIED");

    let (status, body) = waiting.refund_by_hand().await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "REMITTANCE_ARRIVED");
    assert_eq!(waiting.status().await, "COMPLETED");
    assert_eq!((waiting.landed(), waiting.balance()), (1, 7500));
    assert!(
        waiting
            .remittance
            .jaypay
            .with(|ledger| ledger.void_calls.is_empty())
    );
    assert_eq!(
        waiting.outcomes().await,
        [outcome("REFUND", "STARTED"), outcome("REFUND", "ARRIVED"),]
    );
}

#[tokio::test]
async fn a_refund_by_hand_of_a_transfer_the_bank_never_received_or_refused_refunds_the_sender() {
    for (answer, bank) in [
        ("NEVER_RECEIVED", stored("NEVER_RECEIVED")),
        ("REFUSED", refused("REFUSED", false)),
    ] {
        let waiting = Waiting::in_review().await;
        waiting.bank_answers(answer);

        let (status, body) = waiting.refund_by_hand().await;

        assert_eq!(status, StatusCode::OK, "{answer} {body}");
        assert_eq!(body["remittanceStatus"], "REFUNDED");
        assert_eq!(waiting.bank().await, bank);
        assert_eq!((waiting.landed(), waiting.balance()), (0, 10000));
        assert_eq!(
            waiting.outcomes().await,
            [outcome("REFUND", "STARTED"), outcome("REFUND", "ACCEPTED"),]
        );
    }
}

#[tokio::test]
async fn a_refund_by_hand_is_refused_only_while_the_bank_processes_the_transfer_or_cannot_be_reached_and_says_which()
 {
    for (answer, why) in [
        (Some("STILL_PROCESSING"), "BANK_STILL_PROCESSING"),
        (Some("BEING_SENT"), "TRANSFER_BEING_SENT"),
        (Some("BANK_DID_NOT_ANSWER"), "BANK_NOT_REACHED"),
        (None, "BANK_NOT_REACHED"),
    ] {
        let waiting = Waiting::in_review().await;
        match answer {
            Some(answer) => waiting.bank_answers(answer),
            None => waiting
                .remittance
                .jaypay
                .with(|ledger| ledger.inquiries_silent = true),
        }

        let (status, body) = waiting.refund_by_hand().await;

        assert_eq!(status, StatusCode::CONFLICT, "{why} {body}");
        assert_eq!(body["error"], "BANK_ANSWER_UNKNOWN");
        assert_eq!(waiting.status().await, "TRANSFERRING");
        assert_eq!(waiting.balance(), 7500);
        assert!(
            waiting
                .remittance
                .jaypay
                .with(|ledger| ledger.void_calls.is_empty())
        );
        assert_eq!(
            waiting.outcomes().await,
            [outcome("REFUND", "STARTED"), outcome("REFUND", why),]
        );
    }
}

#[tokio::test]
async fn a_retry_or_a_refund_does_not_fit_a_mismatch_and_its_confirmation_fits_nothing_else() {
    let waiting = Waiting::in_review().await;

    let (status, body) = waiting
        .act(
            "confirm-bank-mismatch",
            json!({ "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "Checked", "reference": "STATEMENT-7" }),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "ACTION_DOES_NOT_FIT");
    assert_eq!(waiting.outcomes().await, Vec::<(String, String)>::new());
    assert_eq!(
        waiting.reviews().await[0]["reviewReason"],
        "BANK_NOT_REACHED"
    );
}

#[tokio::test]
async fn the_sweep_counts_transfers_the_bank_processes_too_long_and_unconfirmed_mismatches_apart_from_what_it_gave_up()
 {
    let processing = Waiting::for_the_bank().await;
    processing.bank_answers("STILL_PROCESSING");
    processing.remittance.sweep().await;
    sqlx::query(
        "UPDATE remittance SET bank_processing_since = bank_processing_since - interval '2 hours'",
    )
    .execute(processing.remittance.database.pool())
    .await
    .unwrap();
    let remittances = &processing.remittance;
    let sender = remittances.jaypay.member_with_balance(10000);
    let account = format!("1002-{}", request_id());
    remittances
        .jaypay
        .with(|ledger| ledger.refused_but_moved_accounts.insert(account.clone()));
    remittances
        .remit(&to_bank(
            &request_id(),
            &sender,
            "jay-bank",
            &account,
            "2500",
        ))
        .await;
    let metrics = Metrics::default();

    sweep_once(&remittances.remittances, &Gauges::of(&metrics)).await;

    let encoded = metrics.encode();
    for line in [
        "jaypay_remittance_sweeps_given_up 0",
        "jaypay_remittance_bank_still_processing 1",
        "jaypay_remittance_bank_answer_mismatches 1",
    ] {
        assert!(
            encoded.lines().any(|seen| seen == line),
            "{line}\n{encoded}"
        );
    }
}
