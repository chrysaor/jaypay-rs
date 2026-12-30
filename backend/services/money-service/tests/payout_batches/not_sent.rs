use serde_json::Value;

use super::{
    ACCOUNT, ANOTHER_ACCOUNT, Batches, PRICE, StatusCode, evidence::Granted, json, names,
    new_member, sorted,
};

const ALL: i64 = 6 * PRICE;
const EVIDENCE: &str = "SELECT count(*) FROM payout_batch_evidence WHERE kind = 'NOT_SENT'";
const HOLDS: &str = "SELECT count(*) FROM payout_batch_evidence WHERE kind = 'HOLD'";
const STOPPED: &str = "SELECT count(*) FROM payout_batch_work WHERE stopped_at IS NOT NULL";
const RESERVED: &str = "SELECT count(*) FROM payout_batch_reservation";

impl Batches {
    async fn not_sent(&self, batch: &Value) -> Value {
        let mut body = self.dispatch_body(batch).await;
        let terms = body.as_object_mut().unwrap();
        terms.remove("callId");
        terms.remove("payoutDay");
        body["kind"] = json!("NOT_SENT");
        body
    }

    async fn is_closed_as_not_sent(&self, batch: &Value) {
        let read = self.read(batch).await;
        assert_eq!(
            json!([read["state"], read["transactionNumber"], read["held"]]),
            json!(["NOT_SENT", null, null]),
            "{read}"
        );
        let (status, shown) = self
            .money
            .get(&format!(
                "/ledger/payout-progress/batches/{}",
                batch["batchId"].as_str().unwrap()
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        assert_eq!(
            json!([shown["batch"]["stage"], shown["batch"]["stuck"]]),
            json!(["NOT_SENT", false]),
            "{shown}"
        );
        assert_eq!(self.total(EVIDENCE).await, 1);
        assert_eq!(self.total(HOLDS).await, 0);
        assert_eq!(self.total(STOPPED).await, 0);
        assert_eq!(self.confirmed().await, 0);
        assert_eq!(self.returned().await, 0);
        assert_eq!(self.unresolved().await, 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_closed_before_its_grant_frees_every_payment_and_is_never_granted() {
    let batches = Batches::with_limits(ALL, ALL, ALL).await;
    let merchant = new_member();
    let first = batches.recorded(&merchant, PRICE).await;
    let second = batches.recorded(&merchant, 2 * PRICE).await;
    let batch = batches.made(&merchant).await;
    let body = batches.not_sent(&batch).await;

    assert_eq!(batches.told(&body).await, StatusCode::OK);
    batches.post_the_payments().await;

    batches.is_closed_as_not_sent(&batch).await;
    assert_eq!(batches.usage().await, (1, 0, 0));
    let (status, answer) = batches.dispatch(&batch).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(batches.total(RESERVED).await, 0);
    batches.a_day_passes().await;
    let next = batches.made(&merchant).await;
    assert_ne!(next["batchId"], batch["batchId"]);
    assert_eq!(
        names(batches.items(&next).await),
        sorted(&[&first, &second])
    );
    batches.granted(&next).await;
    assert_eq!(batches.unresolved().await, 3 * PRICE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_closed_after_its_grant_gives_the_unresolved_amount_back_once() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let body = batches.not_sent(&granted.batch).await;

    let told = tokio::join!(
        batches.told(&body),
        batches.told(&body),
        batches.told(&body)
    );
    assert_eq!(told, (StatusCode::OK, StatusCode::OK, StatusCode::OK));
    batches.post_the_payments().await;
    assert_eq!(batches.told(&body).await, StatusCode::OK);

    batches.is_closed_as_not_sent(&granted.batch).await;
    assert_eq!(batches.usage().await, (1, ALL, 0));
    let (status, late) = batches.dispatch(&granted.batch).await;
    assert_eq!(
        (status, &late["decision"]),
        (StatusCode::OK, &json!("INQUIRE_ONLY")),
        "{late}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_banking_service_that_lost_the_answer_of_the_grant_still_closes_the_batch() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let mut body = batches.not_sent(&granted.batch).await;
    body["controlRevision"] = json!(body["controlRevision"].as_i64().unwrap() + 1);

    assert_eq!(batches.told(&body).await, StatusCode::OK);
    batches.post_the_payments().await;

    batches.is_closed_as_not_sent(&granted.batch).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_does_not_describe_the_batch_closes_nothing() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let body = batches.not_sent(&granted.batch).await;
    for (field, other, expected) in [
        ("amount", json!(ALL + 1), StatusCode::CONFLICT),
        ("merchantId", json!(new_member()), StatusCode::CONFLICT),
        (
            "accountId",
            json!(ANOTHER_ACCOUNT.to_string()),
            StatusCode::CONFLICT,
        ),
        ("transactionNumber", json!("71"), StatusCode::BAD_REQUEST),
        ("ofTheAccount", json!(false), StatusCode::BAD_REQUEST),
        ("holdNumber", json!(1), StatusCode::BAD_REQUEST),
    ] {
        let mut wrong = body.clone();
        wrong[field] = other;
        assert_eq!(batches.told(&wrong).await, expected, "{field}");
    }
    assert_eq!(body["accountId"], json!(ACCOUNT.to_string()));
    assert_eq!(batches.read(&granted.batch).await["state"], "OPEN");
    assert_eq!(batches.unresolved().await, ALL);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_batch_is_not_closed_as_not_sent() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    assert_eq!(
        batches.tell(&granted.batch, "HOLD", 1).await,
        StatusCode::OK
    );

    let body = batches.not_sent(&granted.batch).await;
    assert_eq!(batches.told(&body).await, StatusCode::CONFLICT);

    batches.post_the_payments().await;
    assert_eq!(batches.read(&granted.batch).await["state"], "OPEN");
    assert_eq!(batches.total(EVIDENCE).await, 0);
    assert_eq!(batches.unresolved().await, ALL);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_word_of_the_bank_after_not_sent_holds_the_closed_batch() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let not_sent = batches.not_sent(&granted.batch).await;
    assert_eq!(batches.told(&not_sent).await, StatusCode::OK);

    assert_eq!(
        batches.tell(&granted.batch, "MOVEMENT", 71).await,
        StatusCode::CONFLICT
    );

    granted
        .is_held("ANOTHER_OUTCOME", json!(["MOVEMENT", "71"]))
        .await;
    assert_eq!(batches.read(&granted.batch).await["state"], "NOT_SENT");
}

#[tokio::test(flavor = "multi_thread")]
async fn not_sent_after_a_word_of_the_bank_holds_the_batch_and_changes_no_outcome() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let not_sent = batches.not_sent(&granted.batch).await;
    assert_eq!(
        batches.tell(&granted.batch, "MOVEMENT", 71).await,
        StatusCode::OK
    );

    assert_eq!(batches.told(&not_sent).await, StatusCode::CONFLICT);

    granted
        .is_held("ANOTHER_OUTCOME", json!(["NOT_SENT", null]))
        .await;
    assert_eq!(batches.read(&granted.batch).await["state"], "MOVED");
    assert_eq!(batches.total(EVIDENCE).await, 0);
}
