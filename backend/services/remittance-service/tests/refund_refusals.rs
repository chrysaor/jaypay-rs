mod support;

use jaypay_common::metrics::Metrics;
use remittance_service::{Gauges, sweep_once};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Remittance, request_id, to_member};

const STAFF: &str = "operator-kim";
const CLOSE: &str = "close-refused-refund";

struct Refused {
    remittance: Remittance,
    sender: String,
    request_id: String,
    id: String,
    first: (StatusCode, Value),
}

impl Refused {
    async fn with(refusal: Value) -> Self {
        let remittance = Remittance::start().await;
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        remittance.jaypay.with(|ledger| {
            ledger.credit_refused.insert(receiver.clone());
            ledger.refund_refused = Some(refusal);
        });
        let request_id = request_id();
        let first = remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await;
        let id = remittance.stored_remittance_id(&request_id).await;
        Self {
            remittance,
            sender,
            request_id,
            id,
            first,
        }
    }

    async fn because(reason: &str) -> Self {
        Self::with(json!({"error": "NOT_REFUNDABLE", "message": "no", "reason": reason})).await
    }

    fn ledger_takes_refunds_again(&self) {
        self.remittance
            .jaypay
            .with(|ledger| ledger.refund_refused = None);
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

    async fn close(&self) -> (StatusCode, Value) {
        self.act(
            CLOSE,
            json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": " The ledger was adjusted ", "reference": " ADJ-7 "}),
        )
        .await
    }

    async fn status(&self) -> String {
        self.remittance.stored_status(&self.request_id).await
    }

    async fn stored_refusal(&self) -> (Option<String>, bool, Option<String>) {
        sqlx::query_as(
            "SELECT refund_refusal, refund_refused_at IS NOT NULL, refunded_by_request_id \
             FROM remittance WHERE request_id = $1",
        )
        .bind(&self.request_id)
        .fetch_one(self.remittance.database.pool())
        .await
        .unwrap()
    }

    async fn actions(&self) -> Vec<(String, String, String, String)> {
        sqlx::query_as(
            "SELECT action || ' ' || status_before || ' ' || outcome, \
                    reason_code || ' ' || reason || ' ' || coalesce(reference, '-'), staff, \
                    coalesce(voided_request_id, '-') \
             FROM review_action WHERE remittance_id = $1::uuid ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.remittance.database.pool())
        .await
        .unwrap()
    }

    fn refunds_asked(&self) -> usize {
        let refund = format!("remittance-{}-refund", self.id);
        self.remittance
            .jaypay
            .money_calls()
            .iter()
            .filter(|call| **call == refund)
            .count()
    }

    async fn counted(&self) -> Vec<String> {
        let metrics = Metrics::default();
        sweep_once(&self.remittance.remittances, &Gauges::of(&metrics)).await;
        let mut counted: Vec<String> = metrics
            .encode()
            .lines()
            .filter(|line| {
                line.starts_with("jaypay_remittance_refunds_refused ")
                    || line.starts_with("jaypay_remittance_sweeps_given_up ")
            })
            .map(str::to_owned)
            .collect();
        counted.sort();
        counted
    }

    fn balance(&self) -> i64 {
        self.remittance.jaypay.balance(&self.sender)
    }
}

fn recorded(outcome: &str) -> (String, String, String, String) {
    (
        format!("CLOSE_REFUSED_REFUND REFUNDING {outcome}"),
        "CONFIRMED_WITH_THE_OTHER_SIDE The ledger was adjusted ADJ-7".to_owned(),
        STAFF.to_owned(),
        "-".to_owned(),
    )
}

#[tokio::test]
async fn a_refund_the_ledger_refuses_is_listed_at_once_with_why_and_counted_apart_from_the_given_up()
 {
    let refused = Refused::because("NO_DECREASE").await;

    let listed = refused.reviews().await;
    let counted = refused.counted().await;
    for _ in 0..4 {
        refused.remittance.sweep().await;
    }
    let after_every_sweep = refused.counted().await;

    assert_eq!(refused.first.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.status().await, "REFUNDING");
    assert_eq!(listed.len(), 1, "{listed:?}");
    let review = &listed[0];
    assert_eq!(review["remittanceId"], refused.id.as_str());
    assert_eq!(review["state"], "REFUNDING");
    assert_eq!(review["reviewReason"], "REFUND_REFUSED");
    assert_eq!(review["refundRefusal"], "NO_DECREASE");
    assert!(review["refundRefusedAt"].is_string(), "{review}");
    assert_eq!(
        review["lastError"],
        "money-service refuses the refund of the sender: the ledger holds no debit of this remittance. Close the refused refund with the evidence of what was done for the sender, which asks the ledger once more"
    );
    assert_eq!(
        refused.stored_refusal().await,
        (Some("NO_DECREASE".to_owned()), true, None)
    );
    for lines in [counted, after_every_sweep] {
        assert_eq!(
            lines,
            [
                "jaypay_remittance_refunds_refused 1",
                "jaypay_remittance_sweeps_given_up 0"
            ]
        );
    }
    assert_eq!(refused.balance(), 7500);
}

#[tokio::test]
async fn every_reason_of_a_refusal_is_listed_by_its_name_and_one_without_a_reason_as_not_refundable()
 {
    for (reason, listed_as) in [
        (Some("DECREASE_NOT_APPLIED"), "DECREASE_NOT_APPLIED"),
        (Some("REFUNDED_IN_PART"), "REFUNDED_IN_PART"),
        (Some("NOT_WAITING_FOR_THE_BANK"), "NOT_WAITING_FOR_THE_BANK"),
        (Some("ADDED_IN_A_LATER_VERSION"), "NOT_REFUNDABLE"),
        (None, "NOT_REFUNDABLE"),
    ] {
        let refused = match reason {
            Some(reason) => Refused::because(reason).await,
            None => Refused::with(json!({"error": "NOT_REFUNDABLE"})).await,
        };

        let listed = refused.reviews().await;

        assert_eq!(listed.len(), 1, "{reason:?} {listed:?}");
        assert_eq!(listed[0]["reviewReason"], "REFUND_REFUSED", "{reason:?}");
        assert_eq!(listed[0]["refundRefusal"], listed_as, "{reason:?}");
        assert!(
            listed[0]["lastError"]
                .as_str()
                .unwrap()
                .starts_with("money-service refuses the refund of the sender: "),
            "{}",
            listed[0]
        );
    }
}

#[tokio::test]
async fn a_refund_another_request_already_made_ends_the_remittance_as_refunded_by_itself() {
    let refused = Refused::with(json!({
        "error": "NOT_REFUNDABLE",
        "reason": "ALREADY_REFUNDED",
        "refundedBy": "manual-refund-7",
    }))
    .await;

    assert_eq!(refused.first.0, StatusCode::OK, "{}", refused.first.1);
    assert_eq!(refused.first.1["remittanceStatus"], "REFUNDED");
    assert_eq!(refused.status().await, "REFUNDED");
    assert_eq!(
        refused.stored_refusal().await,
        (
            Some("ALREADY_REFUNDED".to_owned()),
            true,
            Some("manual-refund-7".to_owned())
        )
    );
    assert_eq!(refused.reviews().await, Vec::<Value>::new());
    assert_eq!(
        refused.counted().await,
        [
            "jaypay_remittance_refunds_refused 0",
            "jaypay_remittance_sweeps_given_up 0"
        ]
    );
    assert_eq!(refused.actions().await, []);
}

#[tokio::test]
async fn a_refund_the_ledger_takes_later_leaves_the_list_and_forgets_the_refusal() {
    let refused = Refused::because("DECREASE_NOT_APPLIED").await;
    refused.ledger_takes_refunds_again();

    let (status, body) = refused
        .act("retry", json!({"reasonCode": "OTHER", "reason": "Fixed"}))
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "REFUNDED");
    assert_eq!(refused.stored_refusal().await, (None, false, None));
    assert_eq!(refused.reviews().await, Vec::<Value>::new());
    assert_eq!(refused.balance(), 10000);
}

#[tokio::test]
async fn a_person_closes_a_refund_the_ledger_still_refuses_with_evidence_and_the_rows_keep_who_and_why()
 {
    let refused = Refused::because("REFUNDED_IN_PART").await;
    let asked_before = refused.refunds_asked();

    let (status, body) = refused.close().await;
    let again = refused.close().await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "REFUND_CLOSED");
    assert_eq!(body["decidedBy"], "STAFF");
    assert_eq!(body["outcome"], "REFUND_CLOSED");
    assert_eq!(body["refundRefusal"], "REFUNDED_IN_PART");
    assert_eq!(refused.refunds_asked(), asked_before + 1);
    assert_eq!(refused.status().await, "REFUND_CLOSED");
    assert_eq!(again.0, StatusCode::CONFLICT);
    assert_eq!(again.1["error"], "NOT_IN_REVIEW");
    assert_eq!(
        refused.actions().await,
        [recorded("STARTED"), recorded("REFUND_CLOSED")]
    );
    assert_eq!(refused.reviews().await, Vec::<Value>::new());
    assert_eq!(
        refused.counted().await,
        [
            "jaypay_remittance_refunds_refused 0",
            "jaypay_remittance_sweeps_given_up 0"
        ]
    );
    assert_eq!(refused.balance(), 7500);
    let history = refused.remittance.history(&refused.sender).await;
    assert_eq!(history[0]["remittanceStatus"], "REFUND_CLOSED");
    refused.remittance.sweep().await;
    assert_eq!(refused.refunds_asked(), asked_before + 1);
}

#[tokio::test]
async fn closing_a_refused_refund_refunds_instead_when_the_ledger_takes_it_now() {
    let refused = Refused::because("DECREASE_NOT_APPLIED").await;
    refused.ledger_takes_refunds_again();

    let (status, body) = refused.close().await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "REFUNDED");
    assert_eq!(body["decidedBy"], "LEDGER");
    assert_eq!(body["outcome"], "LEDGER_REFUNDED");
    assert_eq!(refused.balance(), 10000);
    assert_eq!(refused.stored_refusal().await, (None, false, None));
    assert_eq!(
        refused.actions().await,
        [recorded("STARTED"), recorded("LEDGER_REFUNDED")]
    );
}

#[tokio::test]
async fn closing_a_refused_refund_ends_it_as_refunded_when_the_ledger_says_another_request_refunded_it()
 {
    let refused = Refused::because("NO_DECREASE").await;
    refused.remittance.jaypay.with(|ledger| {
        ledger.refund_refused = Some(json!({
            "error": "NOT_REFUNDABLE",
            "reason": "ALREADY_REFUNDED",
            "refundedBy": "manual-refund-9",
        }));
    });

    let (status, body) = refused.close().await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "REFUNDED");
    assert_eq!(body["decidedBy"], "LEDGER");
    assert_eq!(body["outcome"], "ALREADY_REFUNDED");
    assert_eq!(
        refused.stored_refusal().await,
        (
            Some("ALREADY_REFUNDED".to_owned()),
            true,
            Some("manual-refund-9".to_owned())
        )
    );
    assert_eq!(
        refused.actions().await,
        [recorded("STARTED"), recorded("ALREADY_REFUNDED")]
    );
}

#[tokio::test]
async fn closing_a_refused_refund_is_refused_while_the_ledger_does_not_answer_and_changes_nothing()
{
    let refused = Refused::because("NO_DECREASE").await;
    refused
        .remittance
        .jaypay
        .with(|ledger| ledger.refund_silent = true);

    let (status, body) = refused.close().await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "REFUND_NOT_CONFIRMED");
    assert_eq!(refused.status().await, "REFUNDING");
    assert_eq!(
        refused.actions().await,
        [recorded("STARTED"), recorded("REFUND_NOT_CONFIRMED")]
    );
    let listed = refused.reviews().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["reviewReason"], "REFUND_REFUSED");
    assert!(
        listed[0]["lastError"]
            .as_str()
            .unwrap()
            .ends_with("Closing the refused refund was refused because the ledger did not answer whether it still refuses the refund. Close it again"),
        "{}",
        listed[0]
    );
}

#[tokio::test]
async fn closing_a_refused_refund_needs_the_reference_of_the_evidence_and_fits_no_other_review() {
    let refused = Refused::because("NO_DECREASE").await;
    let asked_before = refused.refunds_asked();

    let without_reference = refused
        .act(
            CLOSE,
            json!({"reasonCode": "OTHER", "reason": "Looked at it"}),
        )
        .await;
    let does_not_fit = [
        refused
            .act(
                "close-as-paid",
                json!({"reasonCode": "OTHER", "reason": "Looked at it", "reference": "CASE-1"}),
            )
            .await,
        refused
            .act(
                "confirm-bank-mismatch",
                json!({"reasonCode": "OTHER", "reason": "Looked at it", "reference": "CASE-1"}),
            )
            .await,
    ];

    assert_eq!(without_reference.0, StatusCode::BAD_REQUEST);
    assert_eq!(without_reference.1["error"], "REVIEW_REFERENCE_REQUIRED");
    for (status, body) in does_not_fit {
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"], "ACTION_DOES_NOT_FIT");
    }
    assert_eq!(refused.actions().await, []);
    assert_eq!(refused.refunds_asked(), asked_before);
    assert_eq!(refused.status().await, "REFUNDING");
}

#[tokio::test]
async fn a_remittance_the_sweep_gave_up_on_is_not_closed_as_a_refused_refund() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.money_silent.insert(receiver.clone()));
    let request_id = request_id();
    remittance
        .post(&to_member(&request_id, &sender, &receiver, "2500"))
        .await;
    for _ in 0..3 {
        remittance.sweep().await;
    }
    let id = remittance.stored_remittance_id(&request_id).await;

    let (status, body) = remittance
        .send(
            remittance
                .client()
                .post(format!(
                    "{}/remittance/reviews/{id}/{CLOSE}",
                    remittance.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "OTHER", "reason": "Looked at it", "reference": "CASE-1"})),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "ACTION_DOES_NOT_FIT");
    assert_eq!(remittance.stored_status(&request_id).await, "DEBITED");
}
