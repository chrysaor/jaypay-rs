mod support;

use jaypay_common::metrics::Metrics;
use remittance_service::{Gauges, sweep_once};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Remittance, request_id, to_bank};

const STAFF: &str = "operator-kim";
const PAID: &str = "close-as-paid";
const NOT_PAID: &str = "close-as-not-paid";
const ACKNOWLEDGE: &str = "acknowledge-refunded-but-paid";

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
        let id = remittance.stored_remittance_id(&request_id).await;
        Self {
            remittance,
            sender,
            account,
            request_id,
            id,
        }
    }

    async fn listed_as(answer: &str, reason: &str) -> Self {
        let waiting = Self::for_the_bank().await;
        waiting.bank_answers(answer);
        waiting.remittance.sweep().await;
        waiting.waited_too_long().await;
        let listed = waiting.reviews().await;
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0]["reviewReason"], reason);
        waiting
    }

    async fn not_reached() -> Self {
        Self::listed_as("BANK_DID_NOT_ANSWER", "BANK_NOT_REACHED").await
    }

    async fn still_processing() -> Self {
        Self::listed_as("STILL_PROCESSING", "BANK_STILL_PROCESSING").await
    }

    async fn waited_too_long(&self) {
        sqlx::query(
            "UPDATE remittance SET bank_processing_since = bank_processing_since - interval '2 hours', \
             bank_unreached_since = bank_unreached_since - interval '2 hours' WHERE request_id = $1",
        )
        .bind(&self.request_id)
        .execute(self.remittance.database.pool())
        .await
        .unwrap();
    }

    fn bank_answers(&self, outcome: &str) {
        self.remittance
            .jaypay
            .answers_inquiries_about(&self.account, outcome);
    }

    fn bank_ignores_cancels(&self) {
        self.remittance
            .jaypay
            .with(|ledger| ledger.cancels_unanswered = true);
    }

    fn closings_by_hand(&self) -> Vec<String> {
        self.remittance
            .jaypay
            .with(|ledger| ledger.close_calls.clone())
    }

    async fn sweep_and_count(&self) -> String {
        let metrics = Metrics::default();
        sweep_once(&self.remittance.remittances, &Gauges::of(&metrics)).await;
        metrics
            .encode()
            .lines()
            .find(|line| line.starts_with("jaypay_remittance_refunded_but_paid "))
            .unwrap_or_default()
            .to_owned()
    }

    async fn resend(&self) -> Value {
        self.remittance
            .send(
                self.remittance
                    .client()
                    .post(format!(
                        "{}/banking/firmbanking/request",
                        self.remittance.others
                    ))
                    .json(&json!({
                        "requestId": self.transfer_id(),
                        "toBankName": "jay-bank",
                        "toBankAccountNumber": self.account,
                        "moneyAmount": 2500,
                    })),
            )
            .await
            .1
    }

    fn bank_never_got_it(&self) {
        self.remittance
            .jaypay
            .with(|ledger| ledger.asked_without_an_answer.clear());
    }

    async fn status(&self) -> String {
        self.remittance.stored_status(&self.request_id).await
    }

    fn transfer_id(&self) -> String {
        format!("remittance-{}-transfer", self.id)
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

    fn voids(&self) -> Vec<String> {
        self.remittance
            .jaypay
            .with(|ledger| ledger.void_calls.clone())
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

    async fn act_as(&self, action: &str, staff: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut request = self
            .remittance
            .client()
            .post(format!(
                "{}/remittance/reviews/{}/{action}",
                self.remittance.service, self.id
            ))
            .json(&body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        self.remittance.send(request).await
    }

    async fn close(&self, action: &str) -> (StatusCode, Value) {
        self.act_as(
            action,
            Some(STAFF),
            json!({ "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank statement says so", "reference": " STATEMENT-7 " }),
        )
        .await
    }

    async fn rows(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT action, status_before || ' ' || outcome, coalesce(voided_request_id, '-') \
             FROM review_action WHERE remittance_id = $1::uuid ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.remittance.database.pool())
        .await
        .unwrap()
    }

    async fn evidence(&self) -> Vec<(String, String, String, String)> {
        sqlx::query_as(
            "SELECT reason_code, reason, coalesce(reference, '-'), staff FROM review_action \
             WHERE remittance_id = $1::uuid ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.remittance.database.pool())
        .await
        .unwrap()
    }
}

fn row(action: &str, outcome: &str, voided: &str) -> (String, String, String) {
    (
        action.to_owned(),
        format!("TRANSFERRING {outcome}"),
        voided.to_owned(),
    )
}

#[tokio::test]
async fn a_transfer_whose_bank_cannot_be_reached_is_asked_about_past_the_sweep_limit_and_listed_once_it_takes_too_long()
 {
    for answer in [Some("BANK_DID_NOT_ANSWER"), Some("BEING_SENT"), None] {
        let waiting = Waiting::for_the_bank().await;
        match answer {
            Some(answer) => waiting.bank_answers(answer),
            None => waiting
                .remittance
                .jaypay
                .with(|ledger| ledger.inquiries_silent = true),
        }

        for _ in 0..5 {
            waiting.remittance.sweep().await;
        }
        let before = waiting.reviews().await;
        waiting.waited_too_long().await;
        let after = waiting.reviews().await;
        let metrics = Metrics::default();
        sweep_once(&waiting.remittance.remittances, &Gauges::of(&metrics)).await;

        assert_eq!(waiting.status().await, "TRANSFERRING", "{answer:?}");
        assert_eq!(waiting.inquired(), 6, "{answer:?}");
        assert_eq!(before, Vec::<Value>::new(), "{answer:?}");
        assert_eq!(after.len(), 1, "{answer:?}");
        assert_eq!(after[0]["reviewReason"], "BANK_NOT_REACHED");
        assert_eq!(
            after[0]["lastError"],
            "The sender is debited and the inquiry about the transfer has not reached the bank, which the sweep keeps asking. Close it as paid or as not paid with the evidence from the bank"
        );
        let encoded = metrics.encode();
        for line in [
            "jaypay_remittance_sweeps_given_up 0",
            "jaypay_remittance_bank_not_reached 1",
        ] {
            assert!(
                encoded.lines().any(|seen| seen == line),
                "{line}\n{encoded}"
            );
        }
    }
}

#[tokio::test]
async fn closing_as_paid_completes_the_remittance_through_the_ledger_and_records_who_and_why() {
    for waiting in [
        Waiting::still_processing().await,
        Waiting::not_reached().await,
    ] {
        let (status, body) = waiting.close(PAID).await;
        let again = waiting.close(PAID).await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["remittanceStatus"], "COMPLETED");
        assert_eq!(body["decidedBy"], "STAFF");
        assert_eq!(waiting.status().await, "COMPLETED");
        assert_eq!(
            waiting.remittance.jaypay.confirmed_transfers(),
            [format!("remittance-{}-decrease", waiting.id)]
        );
        assert_eq!(waiting.balance(), 7500);
        assert!(waiting.voids().is_empty());
        assert_eq!(again.0, StatusCode::CONFLICT);
        assert_eq!(again.1["error"], "NOT_IN_REVIEW");
        assert_eq!(waiting.reviews().await, Vec::<Value>::new());
        assert_eq!(
            waiting.rows().await,
            [
                row("CLOSE_AS_PAID", "STARTED", "-"),
                row("CLOSE_AS_PAID", "ACCEPTED", "-"),
            ]
        );
        let evidence = (
            "CONFIRMED_WITH_THE_OTHER_SIDE".to_owned(),
            "The bank statement says so".to_owned(),
            "STATEMENT-7".to_owned(),
            STAFF.to_owned(),
        );
        assert_eq!(waiting.evidence().await, [evidence.clone(), evidence]);
    }
}

#[tokio::test]
async fn closing_as_not_paid_voids_the_transfer_then_refunds_the_sender_and_a_late_transfer_never_lands()
 {
    for bank_got_it in [false, true] {
        let waiting = if bank_got_it {
            Waiting::still_processing().await
        } else {
            let waiting = Waiting::not_reached().await;
            waiting.bank_never_got_it();
            waiting
        };

        let (status, body) = waiting.close(NOT_PAID).await;
        let resent = waiting.resend().await;
        let inquired = waiting.inquired();
        waiting.remittance.sweep().await;

        assert_eq!(status, StatusCode::OK, "{bank_got_it} {body}");
        assert_eq!(body["remittanceStatus"], "REFUNDED");
        assert_eq!(body["decidedBy"], "STAFF");
        assert_eq!(body["outcome"], "BANK_VOIDED");
        assert_eq!(waiting.status().await, "REFUNDED");
        assert_eq!(waiting.balance(), 10000);
        assert_eq!(waiting.voids(), [waiting.transfer_id()]);
        assert!(waiting.closings_by_hand().is_empty());
        assert_eq!(resent["transferStatus"], "FAILED", "{resent}");
        assert_eq!(waiting.landed(), 0);
        assert_eq!(waiting.inquired(), inquired, "{bank_got_it}");
        assert_eq!(
            waiting.rows().await,
            [
                row("CLOSE_AS_NOT_PAID", "STARTED", &waiting.transfer_id()),
                row("CLOSE_AS_NOT_PAID", "BANK_VOIDED", &waiting.transfer_id()),
            ]
        );
    }
}

#[tokio::test]
async fn closing_as_not_paid_without_an_answer_of_the_bank_to_its_cancel_refunds_the_sender_and_marks_the_transfer_closed_by_a_person()
 {
    for waiting in [
        Waiting::still_processing().await,
        Waiting::not_reached().await,
    ] {
        waiting.bank_ignores_cancels();

        let (status, body) = waiting.close(NOT_PAID).await;
        let resent = waiting.resend().await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["remittanceStatus"], "REFUNDED");
        assert_eq!(body["decidedBy"], "STAFF");
        assert_eq!(body["outcome"], "CLOSED_WITHOUT_THE_BANK");
        assert_eq!(waiting.status().await, "REFUNDED");
        assert_eq!(waiting.balance(), 10000);
        assert_eq!(waiting.voids(), [waiting.transfer_id()]);
        assert_eq!(waiting.closings_by_hand(), [waiting.transfer_id()]);
        assert_ne!(resent["transferStatus"], "SUCCEEDED", "{resent}");
        assert_eq!(waiting.landed(), 0);
        assert_eq!(waiting.reviews().await, Vec::<Value>::new());
        assert_eq!(
            waiting.rows().await,
            [
                row("CLOSE_AS_NOT_PAID", "STARTED", &waiting.transfer_id()),
                row(
                    "CLOSE_AS_NOT_PAID",
                    "CLOSED_WITHOUT_THE_BANK",
                    &waiting.transfer_id()
                ),
            ]
        );
    }
}

#[tokio::test]
async fn a_transfer_closed_without_the_bank_that_lands_later_waits_as_refunded_but_paid_until_a_person_acknowledges_it()
 {
    let waiting = Waiting::still_processing().await;
    waiting.bank_ignores_cancels();
    waiting.close(NOT_PAID).await;
    let before = waiting.inquired();

    let unanswered = waiting.sweep_and_count().await;
    let asked_while_processing = waiting.inquired();
    waiting.bank_answers("APPLIED");
    let landed = waiting.sweep_and_count().await;
    let asked_after_it_landed = waiting.inquired();
    let listed = waiting.reviews().await;
    let retried = waiting
        .act_as(
            "retry",
            Some(STAFF),
            json!({ "reasonCode": "OTHER", "reason": "Try again" }),
        )
        .await;
    let without_reference = waiting
        .act_as(
            ACKNOWLEDGE,
            Some(STAFF),
            json!({ "reasonCode": "OTHER", "reason": "Seen" }),
        )
        .await;
    let (acknowledged, body) = waiting.close(ACKNOWLEDGE).await;
    let after = waiting.sweep_and_count().await;

    assert_eq!(unanswered, "jaypay_remittance_refunded_but_paid 0");
    assert_eq!(asked_while_processing, before + 1);
    assert_eq!(landed, "jaypay_remittance_refunded_but_paid 1");
    assert_eq!(asked_after_it_landed, asked_while_processing + 1);
    assert_eq!(waiting.landed(), 1);
    assert_eq!(waiting.balance(), 10000);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["reviewReason"], "REFUNDED_BUT_PAID");
    assert_eq!(listed[0]["state"], "REFUNDED");
    assert_eq!(listed[0]["bankAnswer"], "APPLIED");
    assert_eq!(
        listed[0]["lastError"],
        "A person closed the transfer as not paid without an answer of the bank and the sender was refunded, and the bank then answered that it paid the receiver, so the money went out twice. Claim it back, then acknowledge it with the evidence"
    );
    assert_eq!(retried.0, StatusCode::CONFLICT, "{}", retried.1);
    assert_eq!(retried.1["error"], "ACTION_DOES_NOT_FIT");
    assert_eq!(without_reference.0, StatusCode::BAD_REQUEST);
    assert_eq!(without_reference.1["error"], "REVIEW_REFERENCE_REQUIRED");
    assert_eq!(acknowledged, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "REFUNDED");
    assert_eq!(waiting.reviews().await, Vec::<Value>::new());
    assert_eq!(after, "jaypay_remittance_refunded_but_paid 0");
    assert_eq!(waiting.inquired(), asked_after_it_landed);
    assert_eq!(
        waiting.rows().await[2..],
        [(
            "ACKNOWLEDGE_REFUNDED_BUT_PAID".to_owned(),
            "REFUNDED ACCEPTED".to_owned(),
            "-".to_owned()
        )]
    );
}

#[tokio::test]
async fn acknowledging_a_transfer_refunded_but_paid_marks_its_claim_recovered_in_the_ledger_once_and_waits_while_the_ledger_does_not_answer()
 {
    let waiting = Waiting::still_processing().await;
    waiting.bank_ignores_cancels();
    waiting.close(NOT_PAID).await;
    waiting.bank_answers("APPLIED");
    waiting.sweep_and_count().await;
    waiting
        .remittance
        .jaypay
        .with(|ledger| ledger.bank_claim_recoveries_lost = 1);

    let (lost, refused) = waiting.close(ACKNOWLEDGE).await;
    let still_listed = waiting.reviews().await.len();
    let (acknowledged, body) = waiting.close(ACKNOWLEDGE).await;

    assert_eq!(lost, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "BANK_CLAIM_NOT_RECOVERED");
    assert_eq!(still_listed, 1);
    assert_eq!(acknowledged, StatusCode::OK, "{body}");
    assert_eq!(waiting.reviews().await, Vec::<Value>::new());
    let (claims, recoveries) = waiting.remittance.jaypay.with(|ledger| {
        (
            ledger.bank_claim_answers.clone(),
            ledger.bank_claim_recoveries.clone(),
        )
    });
    assert_eq!(recoveries.len(), 1, "{recoveries:?}");
    assert_eq!(recoveries[0]["requestId"], json!(claims[0].0));
    assert_eq!(recoveries[0]["staff"], STAFF);
    assert_eq!(recoveries[0]["reasonCode"], "CONFIRMED_WITH_THE_OTHER_SIDE");
    assert!(recoveries[0]["reference"].is_string(), "{recoveries:?}");
}

#[tokio::test]
async fn closing_as_not_paid_is_refused_and_refunds_nothing_when_banking_service_does_not_answer_the_void()
 {
    let waiting = Waiting::still_processing().await;
    waiting
        .remittance
        .jaypay
        .with(|ledger| ledger.voids_silent = true);

    let (answered, body) = waiting.close(NOT_PAID).await;

    assert_eq!(answered, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(waiting.status().await, "TRANSFERRING");
    assert_eq!(waiting.balance(), 7500);
    assert_eq!(waiting.voids(), [waiting.transfer_id()]);
    assert_eq!(
        waiting.rows().await,
        [
            row("CLOSE_AS_NOT_PAID", "STARTED", &waiting.transfer_id()),
            row(
                "CLOSE_AS_NOT_PAID",
                "VOID_NOT_CONFIRMED",
                &waiting.transfer_id()
            ),
        ]
    );
    let listed = waiting.reviews().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["reviewReason"], "BANK_STILL_PROCESSING");
}

#[tokio::test]
async fn a_transfer_that_landed_before_its_void_closes_as_paid_by_the_answer_of_the_bank() {
    let waiting = Waiting::still_processing().await;
    let id = waiting.transfer_id();
    waiting
        .remittance
        .jaypay
        .with(|ledger| ledger.transfer_results.insert(id, "SUCCEEDED".to_owned()));

    let (status, body) = waiting.close(NOT_PAID).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "COMPLETED");
    assert_eq!(body["decidedBy"], "BANK");
    assert_eq!(body["outcome"], "BANK_SAID_PAID");
    assert_eq!(waiting.balance(), 7500);
    assert_eq!(
        waiting.rows().await,
        [
            row("CLOSE_AS_NOT_PAID", "STARTED", &waiting.transfer_id()),
            row(
                "CLOSE_AS_NOT_PAID",
                "BANK_SAID_PAID",
                &waiting.transfer_id()
            ),
        ]
    );
    assert_eq!(waiting.reviews().await, Vec::<Value>::new());
}

#[tokio::test]
async fn a_settled_answer_of_the_bank_wins_over_the_person_and_the_answer_says_so() {
    for (action, answer, ends, outcome, landed, balance) in [
        (
            PAID,
            "NEVER_RECEIVED",
            "REFUNDED",
            "BANK_SAID_NOT_PAID",
            0,
            10000,
        ),
        (PAID, "REFUSED", "REFUNDED", "BANK_SAID_NOT_PAID", 0, 10000),
        (NOT_PAID, "APPLIED", "COMPLETED", "BANK_SAID_PAID", 1, 7500),
        (
            NOT_PAID,
            "REFUSED_BUT_MOVED",
            "COMPLETED",
            "BANK_SAID_PAID",
            1,
            7500,
        ),
    ] {
        let waiting = Waiting::still_processing().await;
        waiting.bank_answers(answer);

        let (status, body) = waiting.close(action).await;

        assert_eq!(status, StatusCode::OK, "{action} {answer} {body}");
        assert_eq!(body["remittanceStatus"], ends, "{action} {answer}");
        assert_eq!(body["decidedBy"], "BANK", "{action} {answer}");
        assert_eq!(body["bankAnswer"], answer, "{action} {answer}");
        assert_eq!(waiting.status().await, ends);
        assert_eq!((waiting.landed(), waiting.balance()), (landed, balance));
        assert!(waiting.voids().is_empty(), "{action} {answer}");
        let kind = if action == PAID {
            "CLOSE_AS_PAID"
        } else {
            "CLOSE_AS_NOT_PAID"
        };
        let voided = if action == PAID {
            "-".to_owned()
        } else {
            waiting.transfer_id()
        };
        assert_eq!(
            waiting.rows().await,
            [row(kind, "STARTED", &voided), row(kind, outcome, &voided)],
            "{action} {answer}"
        );
        let listed = waiting.reviews().await;
        if answer == "REFUSED_BUT_MOVED" {
            assert_eq!(listed[0]["reviewReason"], "BANK_ANSWER_MISMATCH");
        } else {
            assert_eq!(listed, Vec::<Value>::new(), "{action} {answer}");
        }
    }
}

#[tokio::test]
async fn closing_as_paid_is_refused_when_banking_service_has_no_transfer_or_the_ledger_does_not_confirm_it()
 {
    for (cause, status, error) in [
        ("NO_TRANSFER", StatusCode::CONFLICT, "TRANSFER_NEVER_SENT"),
        (
            "LEDGER_NOT_CONFIRMED",
            StatusCode::SERVICE_UNAVAILABLE,
            "LEDGER_NOT_CONFIRMED",
        ),
    ] {
        let waiting = Waiting::not_reached().await;
        if cause == "NO_TRANSFER" {
            waiting.bank_answers("NO_TRANSFER");
        } else {
            let sender = waiting.sender.clone();
            waiting
                .remittance
                .jaypay
                .with(|ledger| ledger.ledger_silent.insert(sender));
        }

        let (answered, body) = waiting.close(PAID).await;

        assert_eq!(answered, status, "{cause} {body}");
        assert_eq!(body["error"], error);
        assert_eq!(waiting.status().await, "TRANSFERRING");
        assert_eq!((waiting.landed(), waiting.balance()), (0, 7500));
        assert_eq!(
            waiting.rows().await,
            [
                row("CLOSE_AS_PAID", "STARTED", "-"),
                row("CLOSE_AS_PAID", cause, "-"),
            ]
        );
        assert_eq!(
            waiting.reviews().await.len(),
            usize::from(cause != "NO_TRANSFER")
        );
    }
}

#[tokio::test]
async fn a_closing_fits_only_a_transfer_the_bank_still_processes_or_that_cannot_be_reached() {
    let waiting = Waiting::for_the_bank().await;
    for _ in 0..3 {
        waiting.remittance.sweep().await;
    }
    sqlx::query("UPDATE remittance SET bank_answer = NULL WHERE request_id = $1")
        .bind(&waiting.request_id)
        .execute(waiting.remittance.database.pool())
        .await
        .unwrap();
    assert_eq!(waiting.reviews().await[0]["reviewReason"], "SWEEP_GAVE_UP");

    for action in [PAID, NOT_PAID] {
        let (status, body) = waiting.close(action).await;

        assert_eq!(status, StatusCode::CONFLICT, "{action} {body}");
        assert_eq!(body["error"], "ACTION_DOES_NOT_FIT");
    }
    assert_eq!(waiting.rows().await, Vec::<(String, String, String)>::new());
    assert_eq!(waiting.status().await, "TRANSFERRING");

    let mismatch = Waiting::still_processing().await;
    mismatch.bank_answers("REFUSED_BUT_MOVED");
    mismatch.remittance.sweep().await;
    assert_eq!(
        mismatch.reviews().await[0]["reviewReason"],
        "BANK_ANSWER_MISMATCH"
    );
    for action in [PAID, NOT_PAID] {
        let (status, body) = mismatch.close(action).await;

        assert_eq!(status, StatusCode::CONFLICT, "{action} {body}");
        assert_eq!(body["error"], "ACTION_DOES_NOT_FIT");
    }
    assert_eq!(
        mismatch.rows().await,
        Vec::<(String, String, String)>::new()
    );
}

#[tokio::test]
async fn a_closing_without_a_reference_or_a_named_staff_member_is_refused_before_the_bank_is_asked()
{
    let waiting = Waiting::still_processing().await;
    let asked = waiting.inquired();

    for action in [PAID, NOT_PAID] {
        let without_reference = waiting
            .act_as(
                action,
                Some(STAFF),
                json!({ "reasonCode": "OTHER", "reason": "Checked", "reference": "  " }),
            )
            .await;
        let without_staff = waiting
            .act_as(
                action,
                None,
                json!({ "reasonCode": "OTHER", "reason": "Checked", "reference": "STATEMENT-7" }),
            )
            .await;
        let blank_staff = waiting
            .act_as(
                action,
                Some(" "),
                json!({ "reasonCode": "OTHER", "reason": "Checked", "reference": "STATEMENT-7" }),
            )
            .await;

        assert_eq!(without_reference.0, StatusCode::BAD_REQUEST, "{action}");
        assert_eq!(without_reference.1["error"], "REVIEW_REFERENCE_REQUIRED");
        for refused in [without_staff, blank_staff] {
            assert_eq!(refused.0, StatusCode::FORBIDDEN, "{action}");
            assert_eq!(refused.1["error"], "STAFF_NOT_NAMED");
        }
    }
    assert_eq!(waiting.inquired(), asked);
    assert_eq!(waiting.rows().await, Vec::<(String, String, String)>::new());
    assert_eq!(waiting.status().await, "TRANSFERRING");
}
