mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Remittance, request_id, to_member};

const STAFF: &str = "operator-kim";

struct Sent {
    remittance: Remittance,
    sender: String,
    receiver: String,
    request_id: String,
    id: String,
}

impl Sent {
    async fn after(arrange: impl FnOnce(&mut support::jaypay::Ledger, &str, &str)) -> Self {
        let remittance = Remittance::start().await;
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        remittance
            .jaypay
            .with(|ledger| arrange(ledger, &sender, &receiver));
        let request_id = request_id();
        remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await;
        let id = remittance.stored_remittance_id(&request_id).await;
        Self {
            remittance,
            sender,
            receiver,
            request_id,
            id,
        }
    }

    async fn status(&self) -> String {
        self.remittance.stored_status(&self.request_id).await
    }

    fn balances(&self) -> (i64, i64) {
        (
            self.remittance.jaypay.balance(&self.sender),
            self.remittance.jaypay.balance(&self.receiver),
        )
    }

    fn calls(&self, step: &str) -> usize {
        let call = format!("remittance-{}-{step}", self.id);
        self.remittance
            .jaypay
            .money_calls()
            .iter()
            .filter(|asked| **asked == call)
            .count()
    }

    fn voided(&self) -> Vec<String> {
        self.remittance
            .jaypay
            .with(|ledger| ledger.void_calls.clone())
    }

    fn fixed(&self) {
        self.remittance.jaypay.with(|ledger| {
            ledger.not_postable.clear();
            ledger.refunds_not_postable = false;
        });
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

    async fn close_refused_refund(&self) -> (StatusCode, Value) {
        self.remittance
            .send(
                self.remittance
                    .client()
                    .post(format!(
                        "{}/remittance/reviews/{}/close-refused-refund",
                        self.remittance.service, self.id
                    ))
                    .header("x-jaypay-staff", STAFF)
                    .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "The builder of the entry is fixed", "reference": "INC-546"})),
            )
            .await
    }
}

#[tokio::test]
async fn a_debit_that_meets_an_entry_the_ledger_cannot_post_is_voided_and_the_remittance_fails() {
    let sent = Sent::after(|ledger, sender, _| {
        ledger.not_postable.insert(sender.to_owned());
    })
    .await;
    sent.fixed();
    sent.remittance.sweep().await;

    assert_eq!(sent.status().await, "FAILED");
    assert_eq!(sent.balances(), (10000, 0));
    assert_eq!(sent.calls("decrease"), 1);
    assert_eq!(sent.voided(), [format!("remittance-{}-decrease", sent.id)]);
}

#[tokio::test]
async fn a_credit_that_meets_such_an_entry_is_voided_before_the_sender_is_refunded() {
    let sent = Sent::after(|ledger, _, receiver| {
        ledger.not_postable.insert(receiver.to_owned());
    })
    .await;
    sent.fixed();
    sent.remittance.sweep().await;

    assert_eq!(sent.status().await, "REFUNDED");
    assert_eq!(sent.balances(), (10000, 0));
    assert_eq!(sent.calls("increase"), 1);
    assert_eq!(sent.voided(), [format!("remittance-{}-increase", sent.id)]);
}

#[tokio::test]
async fn a_credit_the_ledger_applied_although_it_answered_the_defect_completes_and_refunds_nothing()
{
    let sent = Sent::after(|ledger, _, receiver| {
        ledger.applied_then_not_postable.insert(receiver.to_owned());
    })
    .await;

    assert_eq!(sent.status().await, "COMPLETED");
    assert_eq!(sent.balances(), (7500, 2500));
    assert_eq!(sent.calls("refund"), 0);
}

#[tokio::test]
async fn a_refund_that_meets_such_an_entry_waits_in_review_and_a_close_while_it_lasts_changes_nothing()
 {
    let sent = Sent::after(|ledger, _, receiver| {
        ledger.credit_refused.insert(receiver.to_owned());
        ledger.refunds_not_postable = true;
    })
    .await;
    let listed = sent.reviews().await;
    for _ in 0..3 {
        sent.remittance.sweep().await;
    }
    let (still, refused) = sent.close_refused_refund().await;
    sent.fixed();
    let (closed, answer) = sent.close_refused_refund().await;

    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["reviewReason"], "REFUND_REFUSED");
    assert_eq!(listed[0]["refundRefusal"], "ENTRY_NOT_POSTABLE");
    assert_eq!(sent.calls("refund"), 3);
    assert_eq!(still, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(closed, StatusCode::OK, "{answer}");
    assert_eq!(sent.status().await, "REFUNDED");
    assert_eq!(sent.balances(), (10000, 0));
}
