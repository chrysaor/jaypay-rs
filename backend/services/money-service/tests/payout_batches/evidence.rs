use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use jaypay_common::{http_client::Url, metrics::Metrics};
use money_service::{
    BALANCE_TIMING, Settings,
    adapter::metrics::BankBalanceGauges,
    domain::{SumsRun, SumsState, VerifyWhen},
};
use serde_json::Value;

use super::{
    ACCOUNT, ANOTHER_ACCOUNT, Batches, Caller, PRICE, Paid, StatusCode, json, names, new_member,
    sorted, until_waits_for,
};
use crate::support::{
    APPROVAL_WAITS_AT_MOST, NOWHERE, TEST_TIMEOUT,
    bank_statement::{PretendBanking, reconciled},
    business_zone, concurrently, owner_tiers,
};

const MANY: i64 = 1_000 * PRICE;
const EVIDENCE: &str = "/ledger/payout-batches/evidence";
const CHANGE_OF_THE_USAGE: &str = "UPDATE payout_usage";

struct Granted {
    batches: Batches,
    merchant: String,
    paid: Vec<Paid>,
    batch: Value,
}

impl Batches {
    pub(super) async fn evidence_body(&self, batch: &Value, kind: &str, number: i64) -> Value {
        let (incarnation, revision, account): (uuid::Uuid, i64, i64) = sqlx::query_as(
            "SELECT incarnation, control_revision, account_id FROM payout_batch_reservation
             WHERE batch_id::text = $1",
        )
        .bind(batch["batchId"].as_str().unwrap())
        .fetch_one(self.money.database.pool())
        .await
        .unwrap();
        let mut body = json!({
            "batchId": batch["batchId"], "merchantId": batch["merchantId"],
            "accountId": account.to_string(),
            "attemptKey": format!("payout-batch-{}", batch["batchId"].as_str().unwrap()),
            "amount": batch["amount"], "currency": "KRW",
            "controlIncarnation": incarnation.to_string(), "controlRevision": revision,
            "kind": kind,
        });
        if kind != "HOLD" {
            body["transactionNumber"] = json!(number.to_string());
        }
        if kind == "REFUSAL" {
            body["ofTheAccount"] = json!(false);
        }
        if kind == "RETURN" {
            body["returnNumber"] = json!((number + 1_000).to_string());
        }
        body
    }

    async fn told(&self, body: &Value) -> StatusCode {
        let answer = self
            .post(&self.banking, EVIDENCE, body)
            .send()
            .await
            .unwrap();
        let status = answer.status();
        assert_eq!(answer.text().await.unwrap(), "", "{status}");
        status
    }

    pub(super) async fn tell(&self, batch: &Value, kind: &str, number: i64) -> StatusCode {
        let body = self.evidence_body(batch, kind, number).await;
        self.told(&body).await
    }

    pub(super) async fn read(&self, batch: &Value) -> Value {
        let id = batch["batchId"].as_str().unwrap();
        let request = self
            .money
            .client()
            .get(format!(
                "{}/ledger/payout-batches/{id}",
                self.payment.address
            ))
            .headers(self.payment.headers.clone());
        let (status, answer) = self.money.send_once(request).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["batch"].clone()
    }

    pub(super) async fn confirmed(&self) -> i64 {
        self.total("SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'confirmed:payout:%'")
            .await
    }

    pub(super) async fn returned(&self) -> i64 {
        self.total("SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'returned:payout:%'")
            .await
    }

    async fn unresolved(&self) -> i64 {
        self.usage().await.2
    }

    async fn granted_batch(&self, merchant: &str, prices: &[i64]) -> (Vec<Paid>, Value) {
        let mut paid = Vec::new();
        for price in prices {
            paid.push(self.recorded(merchant, *price).await);
        }
        let batch = self.made(merchant).await;
        self.granted(&batch).await;
        (paid, batch)
    }
}

impl Granted {
    async fn start() -> Self {
        let batches = Batches::with_limits(MANY, MANY, MANY).await;
        let merchant = new_member();
        let (paid, batch) = batches
            .granted_batch(&merchant, &[PRICE, 2 * PRICE, 3 * PRICE])
            .await;
        assert_eq!(batches.unresolved().await, 6 * PRICE);
        Self {
            batches,
            merchant,
            paid,
            batch,
        }
    }

    async fn tell(&self, kind: &str, number: i64) -> StatusCode {
        self.batches.tell(&self.batch, kind, number).await
    }

    async fn is_held(&self, reason: &str, told: Value) {
        let read = self.batches.read(&self.batch).await;
        assert_eq!(read["held"]["reason"], reason, "{read}");
        assert_eq!(
            json!([read["held"]["toldKind"], read["held"]["toldNumber"]]),
            told,
            "{read}"
        );
        assert!(read["held"]["since"].is_string(), "{read}");
        assert_eq!(self.batches.unresolved().await, 6 * PRICE);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movement_confirms_every_payout_of_its_batch_once_and_frees_what_was_unresolved() {
    let granted = Granted::start().await;
    let batches = &granted.batches;

    for _ in 0..3 {
        assert_eq!(granted.tell("MOVEMENT", 71).await, StatusCode::OK);
    }

    assert_eq!(batches.confirmed().await, 3);
    assert_eq!(batches.usage().await, (1, 6 * PRICE, 0));
    let read = batches.read(&granted.batch).await;
    assert_eq!(read["state"], "MOVED", "{read}");
    assert_eq!(read["transactionNumber"], "71");
    assert_eq!(read["returnNumber"], json!(null));
    assert_eq!(read["held"], json!(null));
    assert!(read["closedAt"].is_string());
    for paid in &granted.paid {
        let id = &paid.payment_id;
        let kept: (i64, i64, String, String, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM ledger_line WHERE entry_key = c.entry_keys[1]
                       AND account_type = 'BANK' AND amount < 0),
                    (SELECT count(*) FROM ledger_line WHERE entry_key = c.entry_keys[1]
                       AND account_type = 'BANK_TRANSFER_CLEARING'
                       AND account_owner = 'payout:' || c.business_id AND amount > 0),
                    c.result, c.caller,
                    (SELECT count(*) FROM ledger_fact JOIN outlast_outbox ON message_id = event_id
                      WHERE entry_key = c.entry_keys[1] AND key = 'ledger-entry-posted:' || entry_key
                        AND kind = 'ledger-entry-posted' AND payload ->> 'entryKey' = entry_key
                        AND jsonb_array_length(payload -> 'lines') = 2)
             FROM ledger_command c WHERE scope = 'PAYOUT_CONFIRMATION' AND business_id = $1
               AND entry_keys = ARRAY['confirmed:payout:' || $1]::text[]",
        )
        .bind(id)
        .fetch_one(batches.money.database.pool())
        .await
        .unwrap();
        assert_eq!(
            kept,
            (1, 1, "CONFIRMED".into(), "banking-service".into(), 1)
        );
    }
    let (status, ledger) = batches.money.get("/ledger/reconciliation").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ledger["result"], "PASS", "{ledger}");
    assert_eq!(ledger["bankTransferClearing"]["items"], 0, "{ledger}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movement_that_is_ended_before_its_commit_confirms_nothing_and_its_repeat_confirms_all() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let body = batches.evidence_body(&granted.batch, "MOVEMENT", 71).await;
    let request = batches.post(&batches.banking, EVIDENCE, &body);
    let told = tokio::spawn(async move { request.send().await.unwrap().status() });
    let pid = until_waits_for(&batches.money, CHANGE_OF_THE_USAGE).await;

    sqlx::query("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .execute(batches.money.owner.pool())
        .await
        .unwrap();

    assert_eq!(told.await.unwrap(), StatusCode::SERVICE_UNAVAILABLE);
    holder.commit().await.unwrap();
    assert_eq!(batches.confirmed().await, 0);
    assert_eq!(batches.read(&granted.batch).await["state"], "OPEN");
    assert_eq!(batches.unresolved().await, 6 * PRICE);
    assert_eq!(batches.told(&body).await, StatusCode::OK);
    assert_eq!(batches.confirmed().await, 3);
    assert_eq!(batches.unresolved().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_told_the_same_at_once_write_it_once_and_answer_the_same() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let peer = Caller::of(&batches.money, "banking-service").await;
    let number = AtomicUsize::new(0);
    let kinds = [("MOVEMENT", 71), ("RETURN", 71), ("HOLD", 0)];
    for (nth, (kind, bank_number)) in kinds.into_iter().enumerate() {
        let body = batches
            .evidence_body(&granted.batch, kind, bank_number)
            .await;
        let statuses = concurrently(8, || {
            let turn = number.fetch_add(1, Ordering::SeqCst);
            let caller = [&batches.banking, &peer][turn % 2];
            let request = batches.post(caller, EVIDENCE, &body);
            async move { request.send().await.unwrap().status() }
        })
        .await;
        assert_eq!(statuses, [StatusCode::OK; 8], "{kind}");
        assert_eq!(
            batches
                .total("SELECT count(*) FROM payout_batch_evidence")
                .await,
            i64::try_from(nth).unwrap() + 1
        );
    }
    assert_eq!(batches.confirmed().await, 3);
    assert_eq!(batches.returned().await, 3);
    assert_eq!(batches.unresolved().await, 6 * PRICE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_or_cancelled_batch_is_paid_by_the_batch_of_the_next_day_and_not_on_the_same() {
    for kind in ["REFUSAL", "CANCELLATION"] {
        let granted = Granted::start().await;
        let batches = &granted.batches;

        for _ in 0..2 {
            assert_eq!(granted.tell(kind, 71).await, StatusCode::OK);
        }

        assert_eq!(batches.confirmed().await, 0);
        assert_eq!(batches.usage().await, (1, 6 * PRICE, 0), "{kind}");
        let late = batches.recorded(&granted.merchant, PRICE).await;
        let same_day = batches.make(&granted.merchant, ACCOUNT).await;
        assert_eq!(same_day["decision"], "BATCH_OF_THE_DAY", "{same_day}");
        let expected = if kind == "REFUSAL" {
            "REFUSED"
        } else {
            "CANCELLED"
        };
        assert_eq!(same_day["batch"]["state"], expected);
        let (status, again) = batches.dispatch(&granted.batch).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again["decision"], "INQUIRE_ONLY");
        batches.a_day_passes().await;
        let next = batches.made(&granted.merchant).await;
        let mut both: Vec<_> = granted.paid.iter().collect();
        both.push(&late);
        assert_eq!(names(batches.items(&next).await), sorted(&both));
        batches.granted(&next).await;
        assert_eq!(batches.tell(&next, "MOVEMENT", 72).await, StatusCode::OK);
        assert_eq!(batches.confirmed().await, 4);
        assert_eq!(batches.usage().await, (1, 13 * PRICE, 0));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn payouts_refused_for_the_account_wait_for_another_one() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let mut body = batches.evidence_body(&granted.batch, "REFUSAL", 71).await;
    body["ofTheAccount"] = json!(true);
    assert_eq!(batches.told(&body).await, StatusCode::OK);
    batches.a_day_passes().await;

    let waits = batches.make(&granted.merchant, ACCOUNT).await;
    assert_eq!(waits["reason"], "NEW_ACCOUNT_NEEDED", "{waits}");
    let made = batches.make(&granted.merchant, ANOTHER_ACCOUNT).await;

    assert_eq!(made["decision"], "MADE", "{made}");
    assert_eq!(made["batch"]["amount"], 6 * PRICE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_returned_batch_stays_moved_and_its_payouts_join_no_other_batch() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    assert_eq!(granted.tell("MOVEMENT", 71).await, StatusCode::OK);

    for _ in 0..2 {
        assert_eq!(granted.tell("RETURN", 71).await, StatusCode::OK);
    }

    assert_eq!(batches.returned().await, 3);
    assert_eq!(
        batches
            .total(
                "SELECT sum(amount)::bigint FROM ledger_line WHERE account_type = 'BANK'
                   AND (entry_key LIKE 'confirmed:payout:%' OR entry_key LIKE 'returned:payout:%')"
            )
            .await,
        0
    );
    let read = batches.read(&granted.batch).await;
    assert_eq!(read["state"], "MOVED");
    assert_eq!(read["returnNumber"], "1071");
    assert_eq!(batches.unresolved().await, 0);
    batches.a_day_passes().await;
    let next = batches.make(&granted.merchant, ACCOUNT).await;
    assert_eq!(next, json!({"decision": "NOTHING_TO_SEND"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_that_contradicts_a_closed_batch_holds_it_and_changes_nothing_else() {
    for (first, then, number, told) in [
        ("MOVEMENT", "REFUSAL", 71, json!(["REFUSAL", "71"])),
        (
            "MOVEMENT",
            "CANCELLATION",
            72,
            json!(["CANCELLATION", "72"]),
        ),
        ("MOVEMENT", "MOVEMENT", 72, json!(["MOVEMENT", "72"])),
        ("MOVEMENT", "RETURN", 72, json!(["RETURN", "1072"])),
        ("REFUSAL", "MOVEMENT", 71, json!(["MOVEMENT", "71"])),
        ("REFUSAL", "RETURN", 71, json!(["RETURN", "1071"])),
        ("CANCELLATION", "REFUSAL", 71, json!(["REFUSAL", "71"])),
    ] {
        let granted = Granted::start().await;
        let batches = &granted.batches;
        assert_eq!(granted.tell(first, 71).await, StatusCode::OK);
        let before = batches.read(&granted.batch).await;
        let confirmed = batches.confirmed().await;

        for _ in 0..2 {
            assert_eq!(granted.tell(then, number).await, StatusCode::CONFLICT);
        }

        granted.is_held("ANOTHER_OUTCOME", told).await;
        assert_eq!(granted.tell(first, 71).await, StatusCode::OK);
        assert_eq!(granted.tell("HOLD", 0).await, StatusCode::OK);
        let mut after = batches.read(&granted.batch).await;
        after["held"] = json!(null);
        assert_eq!(after, before, "{first} then {then}");
        assert_eq!(batches.confirmed().await, confirmed);
        assert_eq!(batches.returned().await, 0);
        assert_eq!(batches.unresolved().await, 6 * PRICE);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_merchant_gets_no_batch_and_no_grant_and_keeps_its_reason_and_time() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    assert_eq!(granted.tell("REFUSAL", 71).await, StatusCode::OK);
    batches.a_day_passes().await;
    let next = batches.made(&granted.merchant).await;
    let other = new_member();
    batches.recorded(&other, PRICE).await;
    let beside = batches.made(&other).await;

    assert_eq!(granted.tell("HOLD", 0).await, StatusCode::OK);

    granted
        .is_held("TOLD_BY_BANKING", json!(["HOLD", null]))
        .await;
    assert_eq!(batches.dispatch(&next).await.0, StatusCode::CONFLICT);
    batches.granted(&beside).await;
    batches.close(&next, super::NOT_OF_THE_ACCOUNT).await;
    batches.a_day_passes().await;
    let first = batches.make(&granted.merchant, ACCOUNT).await;
    assert_eq!(first["decision"], "WAITS", "{first}");
    assert_eq!(first["reason"], "HELD_BY_EVIDENCE");
    assert_eq!(first["amount"], 6 * PRICE);
    assert_eq!(batches.ready(&granted.merchant, 0).await, first);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_batch_that_is_held_is_only_asked_about_and_takes_no_outcome() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    for _ in 0..2 {
        assert_eq!(granted.tell("HOLD", 0).await, StatusCode::OK);
    }
    granted
        .is_held("TOLD_BY_BANKING", json!(["HOLD", null]))
        .await;

    let (status, answer) = batches.dispatch(&granted.batch).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["decision"], "INQUIRE_ONLY");
    for kind in ["MOVEMENT", "REFUSAL", "CANCELLATION", "RETURN"] {
        assert_eq!(granted.tell(kind, 71).await, StatusCode::CONFLICT);
    }
    assert_eq!(batches.confirmed().await, 0);
    assert_eq!(batches.read(&granted.batch).await["state"], "OPEN");
    batches.a_day_passes().await;
    let next = batches.make(&granted.merchant, ACCOUNT).await;
    assert_eq!(next["decision"], "OPEN_BATCH");
    assert_eq!(next["batch"]["held"]["reason"], "TOLD_BY_BANKING");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_number_of_the_bank_proves_one_batch_only() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let (_, other) = batches.granted_batch(&new_member(), &[PRICE]).await;
    assert_eq!(batches.tell(&other, "MOVEMENT", 71).await, StatusCode::OK);

    assert_eq!(granted.tell("MOVEMENT", 71).await, StatusCode::CONFLICT);

    granted
        .is_held("NUMBER_OF_ANOTHER_EVIDENCE", json!(["MOVEMENT", "71"]))
        .await;
    assert_eq!(batches.read(&other).await["held"], json!(null));
    assert_eq!(batches.confirmed().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_whose_payouts_the_ledger_no_longer_holds_as_recorded_is_held() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let entry = format!("confirmed:payout:{}", granted.paid[0].payment_id);
    batches
        .money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{entry}', now())"
        ))
        .await;

    assert_eq!(granted.tell("MOVEMENT", 71).await, StatusCode::CONFLICT);

    granted
        .is_held("PAYOUTS_DO_NOT_MATCH", json!(["MOVEMENT", "71"]))
        .await;
    assert_eq!(batches.confirmed().await, 1);
    assert_eq!(batches.read(&granted.batch).await["state"], "OPEN");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_lost_a_payment_or_holds_one_already_returned_is_held() {
    let short = Granted::start().await;
    let lost = &short.paid[0].payment_id;
    short
        .batches
        .money
        .execute(&format!(
            "DELETE FROM payout_batch_item WHERE payment_id = {lost}"
        ))
        .await;
    assert_eq!(short.tell("MOVEMENT", 71).await, StatusCode::CONFLICT);
    short
        .is_held("PAYOUTS_DO_NOT_MATCH", json!(["MOVEMENT", "71"]))
        .await;
    assert_eq!(short.batches.confirmed().await, 0);

    let moved = Granted::start().await;
    assert_eq!(moved.tell("MOVEMENT", 71).await, StatusCode::OK);
    let entry = format!("returned:payout:{}", moved.paid[0].payment_id);
    moved
        .batches
        .money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{entry}', now())"
        ))
        .await;
    assert_eq!(moved.tell("RETURN", 71).await, StatusCode::CONFLICT);
    moved
        .is_held("PAYOUTS_DO_NOT_MATCH", json!(["RETURN", "1071"]))
        .await;
    assert_eq!(moved.batches.returned().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_changes_no_usage_of_another_incarnation() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    batches
        .money
        .execute(
            "UPDATE payout_usage SET incarnation = gen_random_uuid(), round_amount = 0,
               unresolved_amount = 0",
        )
        .await;

    assert_eq!(granted.tell("MOVEMENT", 71).await, StatusCode::OK);
    assert_eq!(granted.tell("HOLD", 0).await, StatusCode::OK);

    assert_eq!(batches.unresolved().await, 0);
    assert_eq!(batches.confirmed().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_readers_of_a_payout_and_of_a_merchant_see_what_a_batch_confirmed_and_returned() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let debits: Vec<_> = granted.paid.iter().map(|paid| &paid.debit).collect();
    let read = async || {
        let asked = batches
            .money
            .client()
            .post(format!("{}/ledger/payment-records", batches.money.service))
            .header("x-jaypay-service", "payment-service")
            .json(&json!({"debitRequestIds": debits}));
        let (status, answer) = batches.money.send(asked).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let (status, merchants) = batches.money.get("/ledger/merchants").await;
        assert_eq!(status, StatusCode::OK, "{merchants}");
        let of_it = merchants["merchants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|merchant| merchant["merchantId"] == *granted.merchant)
            .unwrap();
        let mut payouts: Vec<_> = answer["payments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|payment| {
                let payout = &payment["payout"];
                json!([payout["records"], payout["confirmed"], payout["returned"]])
            })
            .collect();
        payouts.dedup();
        assert_eq!(payouts.len(), 1, "{answer}");
        (
            payouts.remove(0),
            json!([of_it["openPayouts"], of_it["confirmedPayouts"]]),
        )
    };
    let all = 6 * PRICE;
    assert_eq!(
        read().await,
        (json!(["KEPT", false, false]), json!([all, 0]))
    );
    assert_eq!(granted.tell("MOVEMENT", 71).await, StatusCode::OK);
    assert_eq!(
        read().await,
        (json!(["KEPT", true, false]), json!([0, all]))
    );
    assert_eq!(granted.tell("RETURN", 71).await, StatusCode::OK);
    assert_eq!(read().await, (json!(["KEPT", true, true]), json!([all, 0])));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_larger_than_one_part_is_confirmed_and_taken_back_whole_or_not_at_all() {
    let payments = 1_001;
    let (first, last) = (9_000_000_000_i64, 9_000_001_000_i64);
    for (spoilt, kind) in [
        (None, ""),
        (Some("confirmed"), "MOVEMENT"),
        (Some("returned"), "RETURN"),
    ] {
        let batches = Batches::with_limits(2 * MANY, 2 * MANY, 2 * MANY).await;
        let merchant = new_member();
        batches.many_recorded(&merchant, first, payments).await;
        let batch = batches.made(&merchant).await;
        batches.granted(&batch).await;
        let spoil = async |told: &str| {
            if let Some(step) = spoilt.filter(|_| told == kind) {
                batches
                    .money
                    .execute(&format!(
                        "INSERT INTO ledger_entry (entry_key, recorded_at) \
                         VALUES ('{step}:payout:{last}', now())"
                    ))
                    .await;
                assert_eq!(batches.tell(&batch, told, 71).await, StatusCode::CONFLICT);
                assert_eq!(
                    batches.read(&batch).await["held"]["reason"],
                    "PAYOUTS_DO_NOT_MATCH"
                );
                return true;
            }
            assert_eq!(batches.tell(&batch, told, 71).await, StatusCode::OK);
            false
        };
        if spoil("MOVEMENT").await {
            assert_eq!(batches.confirmed().await, 1);
            continue;
        }
        assert_eq!(batches.confirmed().await, payments);
        let returned = if spoil("RETURN").await { 1 } else { payments };
        assert_eq!(batches.returned().await, returned);
    }
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Observed {
    ledger: i64,
    payouts: i64,
    other: i64,
    not_confirmed: i64,
    checkpoint_is_the_ledger: bool,
}

#[tokio::test(flavor = "multi_thread")]
async fn the_balance_of_the_bank_and_its_checkpoint_count_what_a_batch_confirmed_and_returned() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let banking = PretendBanking::default();
    let settings = Settings {
        business_zone: business_zone(),
        membership: Url::parse(NOWHERE).unwrap(),
        banking: banking.start().await,
        request_timeout: TEST_TIMEOUT,
        tiers: owner_tiers(),
        approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
        holds_open: true,
        compares_bank_balances: true,
        failpoints: std::sync::Arc::default(),
    };
    let metrics = Metrics::default();
    let balances = money_service::bank_balances(
        batches.money.database.clone(),
        &settings,
        BankBalanceGauges::new(&metrics),
        metrics,
        BALANCE_TIMING,
    )
    .unwrap();
    let mut after = String::new();
    let mut day = batches.today().await;
    let mut observed = Vec::new();
    for told in [None, Some("MOVEMENT"), Some("RETURN")] {
        if let Some(kind) = told {
            assert_eq!(granted.tell(kind, 71).await, StatusCode::OK);
        }
        banking.answer(&after, reconciled(&day.to_string(), 0, [0; 3], [0; 2]));
        balances.compare_due_days().await.unwrap();
        after = day.to_string();
        day = day.next_day().unwrap();
        let seen: Observed = sqlx::query_as(
            "SELECT compared.ledger_balance AS ledger, seen.new_total[3] AS payouts, seen.new_total[4] AS other, \
               seen.payouts_not_confirmed AS not_confirmed, \
               seen.new_total = seen.reference AS checkpoint_is_the_ledger \
             FROM bank_balance_observation seen JOIN bank_balance_comparison compared USING (day) \
             WHERE day::text = $1",
        )
        .bind(&after)
        .fetch_one(batches.money.database.pool())
        .await
        .unwrap();
        observed.push(seen);
    }

    let all = 6 * PRICE;
    let paid_in = observed[0].other;
    let expected =
        [(0, 0, all), (-all, 0, 0), (-all, all, 0)].map(|(payouts, back, not_confirmed)| {
            Observed {
                ledger: paid_in + payouts + back,
                payouts,
                other: paid_in + back,
                not_confirmed,
                checkpoint_is_the_ledger: true,
            }
        });
    assert_eq!(observed, expected);
    for (nth, _) in expected.iter().enumerate().skip(1) {
        banking.answer(&after, reconciled(&day.to_string(), 0, [0; 3], [0; 2]));
        balances.compare_due_days().await.unwrap();
        after = day.to_string();
        day = day.next_day().unwrap();
        assert_eq!(
            balances.verify_sums(VerifyWhen::Now).await,
            Ok(SumsRun::Ended(SumsState::Verified)),
            "{nth}"
        );
    }
    let counted: (i64, i64) = sqlx::query_as(
        "SELECT payouts_counted, other_counted FROM bank_balance_sum_verification \
         ORDER BY verification_id DESC LIMIT 1",
    )
    .fetch_one(batches.money.database.pool())
    .await
    .unwrap();
    assert_eq!(counted, (-all, paid_in + all));
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_of_other_terms_or_without_a_grant_is_refused_and_a_hold_is_taken() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let body = batches.evidence_body(&granted.batch, "MOVEMENT", 71).await;
    for (field, value) in [
        ("amount", json!(6 * PRICE - 1)),
        ("accountId", json!(ANOTHER_ACCOUNT.to_string())),
        ("merchantId", json!(new_member())),
        ("controlRevision", json!(1_000)),
        (
            "controlIncarnation",
            json!(uuid::Uuid::new_v4().to_string()),
        ),
    ] {
        let mut changed = body.clone();
        changed[field] = value;
        assert_eq!(
            batches.told(&changed).await,
            StatusCode::CONFLICT,
            "{field}"
        );
    }
    let other = new_member();
    batches.recorded(&other, PRICE).await;
    let ungranted = batches.made(&other).await;
    let mut of_it = body.clone();
    for field in ["batchId", "merchantId", "amount"] {
        of_it[field] = ungranted[field].clone();
    }
    of_it["attemptKey"] = json!(format!(
        "payout-batch-{}",
        ungranted["batchId"].as_str().unwrap()
    ));
    assert_eq!(batches.told(&of_it).await, StatusCode::CONFLICT);
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_evidence")
            .await,
        0
    );
    of_it["kind"] = json!("HOLD");
    of_it.as_object_mut().unwrap().remove("transactionNumber");
    assert_eq!(batches.told(&of_it).await, StatusCode::OK);
    assert_eq!(batches.dispatch(&ungranted).await.0, StatusCode::CONFLICT);
    assert_eq!(batches.unresolved().await, 6 * PRICE);
    assert_eq!(batches.told(&body).await, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_banking_tells_and_a_request_out_of_form_is_refused() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let body = batches.evidence_body(&granted.batch, "MOVEMENT", 71).await;
    let by_payment = batches.post(&batches.payment, EVIDENCE, &body);
    assert_eq!(
        by_payment.send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let changed = |field: &str, value: Value| {
        let mut changed = body.clone();
        changed[field] = value;
        changed
    };
    for wrong in [
        changed("kind", json!("PAID")),
        changed("kind", json!("HOLD")),
        changed("kind", json!("REFUSAL")),
        changed("kind", json!("RETURN")),
        changed("transactionNumber", json!(null)),
        changed("transactionNumber", json!("0")),
        changed("transactionNumber", json!("071")),
        changed("transactionNumber", json!(71)),
        changed("ofTheAccount", json!(true)),
        changed("returnNumber", json!("72")),
        changed("attemptKey", json!("payout-batch-1")),
        changed("currency", json!("USD")),
        changed("amount", json!(0)),
        changed("other", json!(1)),
    ] {
        assert_eq!(
            batches.told(&wrong).await,
            StatusCode::BAD_REQUEST,
            "{wrong}"
        );
    }
    assert_eq!(batches.read(&granted.batch).await["state"], "OPEN");
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_is_taken_under_a_stop_and_after_the_round_moved() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    batches
        .money
        .execute("UPDATE payout_usage SET round_id = 2, round_amount = 0")
        .await;
    batches.stop().await;

    assert_eq!(granted.tell("MOVEMENT", 71).await, StatusCode::OK);
    assert_eq!(granted.tell("RETURN", 71).await, StatusCode::OK);

    assert_eq!(batches.usage().await, (2, 0, 0));
    assert_eq!(batches.returned().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_asked_for_while_a_refusal_closes_the_last_one_takes_what_it_released() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    batches.a_day_passes().await;
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let body = batches.evidence_body(&granted.batch, "REFUSAL", 71).await;
    let closing = batches.post(&batches.banking, EVIDENCE, &body);
    let closing = tokio::spawn(async move { closing.send().await.unwrap().status() });
    until_waits_for(&batches.money, CHANGE_OF_THE_USAGE).await;
    let body = batches.make_body(&granted.merchant, ACCOUNT).await;
    let making = batches.post(&batches.payment, "/ledger/payout-batches", &body);
    let making = tokio::spawn(async move { making.send().await.unwrap().text().await.unwrap() });
    until_waits_for(&batches.money, "hashtext('payout-batch')").await;

    holder.commit().await.unwrap();

    assert_eq!(closing.await.unwrap(), StatusCode::OK);
    let made: Value = serde_json::from_str(&making.await.unwrap()).unwrap();
    assert_eq!(made["decision"], "MADE", "{made}");
    assert_eq!(
        names(batches.items(&made["batch"]).await),
        sorted(&granted.paid.iter().collect::<Vec<_>>())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movement_that_waits_for_the_usage_keeps_no_refund_no_payout_and_no_other_batch_waiting()
{
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let waiting = batches.paid(&granted.merchant, PRICE).await;
    let other = new_member();
    batches.recorded(&other, PRICE).await;
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let body = batches.evidence_body(&granted.batch, "MOVEMENT", 71).await;
    let telling = batches.post(&batches.banking, EVIDENCE, &body);
    let telling = tokio::spawn(async move { telling.send().await.unwrap().status() });
    let pid = until_waits_for(&batches.money, CHANGE_OF_THE_USAGE).await;
    let refunded = refund_of(&granted.paid[0]);
    let beside = async {
        let refund = batches
            .money
            .post_json("/ledger/refund-decisions", &refunded)
            .await;
        let payout = batches.record(&waiting, PRICE, 0).await;
        let made = batches.make(&other, ACCOUNT).await;
        assert_eq!(refund.0, StatusCode::OK, "{}", refund.1);
        assert_eq!(payout.0, StatusCode::OK, "{}", payout.1);
        assert_eq!(made["decision"], "MADE", "{made}");
    };
    let blocked = async {
        loop {
            let blocked: Vec<String> = sqlx::query_scalar(
                "SELECT query FROM pg_stat_activity WHERE datname = current_database()
                 AND $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(pid)
            .fetch_all(batches.money.owner.pool())
            .await
            .unwrap();
            if !blocked.is_empty() {
                return blocked;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        () = beside => {}
        blocked = blocked => panic!("a waiting movement held up {blocked:?}"),
    }
    holder.commit().await.unwrap();
    telling.await.unwrap();
    assert_eq!(batches.told(&body).await, StatusCode::OK);
    assert_eq!(batches.confirmed().await, 3);
}

fn refund_of(paid: &Paid) -> String {
    json!({
        "paymentId": paid.payment_id, "refundId": new_member(),
        "debitRequestId": paid.debit, "payerId": paid.payer,
        "merchantId": paid.merchant, "amount": 1, "fee": 0, "afterPayout": true,
    })
    .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_of_many_merchants_beside_refunds_grants_and_rounds_never_deadlocks() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let mut granted = Vec::new();
    for _ in 0..4 {
        let merchant = new_member();
        granted.push(batches.granted_batch(&merchant, &[PRICE; 3]).await);
    }
    let telling = async |nth: usize| {
        let (_, batch) = &granted[nth];
        let number = 71 + i64::try_from(nth).unwrap();
        let first = if nth.is_multiple_of(2) {
            "MOVEMENT"
        } else {
            "REFUSAL"
        };
        for kind in [first, first, "HOLD", first] {
            while batches.tell(batch, kind, number).await != StatusCode::OK {}
            let (status, _) = batches.dispatch(batch).await;
            assert_ne!(status, StatusCode::CONFLICT);
        }
    };
    let refunds = async {
        for paid in granted.iter().flat_map(|(paid, _)| paid) {
            let refund = refund_of(paid);
            let (status, answer) = batches
                .money
                .post_json("/ledger/refund-decisions", &refund)
                .await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
    };
    let rounds = async {
        for _ in 0..20 {
            let mut round = batches.money.owner.begin().await.unwrap();
            sqlx::raw_sql(
                "SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'));
                 SELECT pg_advisory_xact_lock(hashtext('payout_control'));
                 SELECT revision FROM payout_control FOR UPDATE;
                 UPDATE payout_usage SET round_id = round_id + 1, round_amount = 0",
            )
            .execute(&mut *round)
            .await
            .unwrap();
            round.commit().await.unwrap();
        }
    };
    tokio::join!(
        telling(0),
        telling(1),
        telling(2),
        telling(3),
        refunds,
        rounds
    );
    let deadlocks: i64 = sqlx::query_scalar(
        "SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()",
    )
    .fetch_one(batches.money.owner.pool())
    .await
    .unwrap();
    assert_eq!(deadlocks, 0);
    assert_eq!(batches.confirmed().await, 6);
    assert_eq!(batches.unresolved().await, 12 * PRICE);
}
