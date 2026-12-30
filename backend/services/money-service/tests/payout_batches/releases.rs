use jaypay_business_zone::banking_day_after;
use money_service::failpoints::APPROVAL_BEFORE_CARRY_OUT;
use serde_json::Value;
use time::Date;

use super::{
    ACCOUNT, Batches, PRICE, StatusCode, TRIES, evidence::Granted, json, names, new_member,
    rechecks::LOCK_OF_THE_MERCHANT, sent, sorted, until_waits_for, waits_before_it_is_answered,
};
use crate::support::{business_zone, concurrently};

pub(super) const ALL: i64 = 6 * PRICE;
pub(super) const PROGRESS: &str = "/ledger/payout-progress/batches";
const ASKED: &str = "SELECT count(*) FROM payout_batch_hold_release";
const APPROVALS: &str = "SELECT count(*) FROM approval_request";
const BATCHES: &str = "SELECT count(*) FROM payout_batch";
pub(super) const GRANTS: &str = "SELECT count(*) FROM payout_batch_reservation";
const MOVEMENT: i64 = 71;
const RETURN: i64 = 1071;
pub(super) const REQUESTER: &str = "ops-1";
pub(super) const APPROVER: &str = "ops-2";

pub(super) fn because(key: &str) -> Value {
    json!({
        "requestKey": key, "reasonCode": "OTHER",
        "reason": "The statement shows the transfer, and the other word of the bank is a mistake",
        "reference": "T-7",
    })
}

fn key_of(batch: &Value) -> String {
    format!("payout-batch-{}", batch["batchId"].as_str().unwrap())
}

fn decision() -> Value {
    json!({"reasonCode": "OTHER", "reason": "Checked the statement"})
}

impl Batches {
    pub(super) async fn release_as(
        &self,
        staff: &str,
        batch: &Value,
        body: &Value,
    ) -> (StatusCode, Value) {
        let id = batch["batchId"].as_str().unwrap();
        let asked = self
            .money
            .client()
            .post(format!(
                "{}{PROGRESS}/{id}/hold-release",
                self.money.service
            ))
            .header("x-jaypay-staff", staff)
            .json(body);
        self.money.send_once(asked).await
    }

    pub(super) async fn asks_to_release(&self, batch: &Value, key: &str) -> Value {
        let (status, answer) = self.release_as(REQUESTER, batch, &because(key)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
        answer["release"].clone()
    }

    pub(super) fn approval(&self, staff: &str, approval: &Value) -> reqwest::RequestBuilder {
        self.money
            .client()
            .post(format!(
                "{}/money/approvals/{approval}/approve",
                self.money.service
            ))
            .header("x-jaypay-staff", staff)
            .json(&decision())
    }

    pub(super) async fn approves(&self, staff: &str, approval: &Value) -> (StatusCode, Value) {
        self.money.send_once(self.approval(staff, approval)).await
    }

    pub(super) async fn releases(&self, batch: &Value, key: &str) -> Value {
        let asked = self.asks_to_release(batch, key).await;
        let (status, carried) = self.approves(APPROVER, &asked["approvalId"]).await;
        assert_eq!(status, StatusCode::OK, "{carried}");
        assert_eq!(carried["status"], "CARRIED_OUT", "{carried}");
        asked
    }

    async fn holds(&self, batch: &Value) -> Vec<Value> {
        let id = batch["batchId"].as_str().unwrap();
        let read = self
            .money
            .client()
            .get(format!("{}{PROGRESS}/{id}/holds", self.money.service))
            .header("x-jaypay-staff", APPROVER);
        let (status, answer) = self.money.send_once(read).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["holds"].as_array().unwrap().clone()
    }

    pub(super) async fn ended(&self, batch: &Value) -> Vec<Value> {
        let mut holds: Vec<Value> = self
            .holds(batch)
            .await
            .iter()
            .map(|hold| json!([hold["number"], hold["reason"], hold["endedBecause"]]))
            .collect();
        holds.reverse();
        holds
    }

    pub(super) async fn releasable(&self, batch: &Value) -> Value {
        let id = batch["batchId"].as_str().unwrap();
        let (status, answer) = self.money.get(&format!("{PROGRESS}/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["release"].clone()
    }

    pub(super) async fn unmet(&self, batch: &Value) -> Value {
        let unmet = self.releasable(batch).await["unmet"].clone();
        if unmet != json!([]) {
            let (status, answer) = self.release_as(REQUESTER, batch, &because("never")).await;
            assert_eq!(status, StatusCode::CONFLICT, "{answer}");
            assert_eq!(answer["error"], "PAYOUT_HOLD_NOT_RELEASABLE", "{answer}");
            assert_eq!(answer["unmet"], unmet);
        }
        unmet
    }

    pub(super) async fn in_the_statements(&self, sql: &str) {
        self.money
            .execute(&format!(
                "SET session_replication_role = replica; \
                 INSERT INTO cash_genesis (account, currency, source, statement_day, revision, document, digest, \
                   bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, ledger_balance, walk_from) \
                 VALUES ('jaypay', 'KRW', 'STATEMENT', '2020-01-01', 1, 'd', decode(repeat('00', 32), 'hex'), 0, \
                   now(), 1, now(), '1', 0, '1') ON CONFLICT DO NOTHING; \
                 {sql}; \
                 SET session_replication_role = origin"
            ))
            .await;
    }

    async fn is_allocated(&self, request_id: &str) {
        self.in_the_statements(&format!(
            "INSERT INTO cash_allocation (account, currency, request_id, statement_day, revision, ledger_day) \
             VALUES ('jaypay', 'KRW', '{request_id}', '2026-01-02', 1, '2026-01-02')"
        ))
        .await;
    }

    async fn has_the_line(&self, request_id: &str, number: i64) {
        self.in_the_statements(&format!(
            "INSERT INTO cash_allocation_bank (account, currency, request_id, transaction_number, amount, \
               booked_second, booked_nanosecond) \
             VALUES ('jaypay', 'KRW', '{request_id}', {number}, -5, 0, 0)"
        ))
        .await;
    }

    pub(super) async fn matches_a_line(&self, request_id: &str, number: i64) {
        self.is_allocated(request_id).await;
        self.has_the_line(request_id, number).await;
    }

    pub(super) async fn movement_matches_a_line(&self, batch: &Value) {
        self.matches_a_line(&key_of(batch), MOVEMENT).await;
    }

    pub(super) async fn the_bank_changes_the_line(
        &self,
        number: i64,
        request_id: &str,
        detail: &str,
    ) {
        self.in_the_statements(&format!(
            "INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
               statement_revision, request_id, amount, occurred_at, first_day, state, detail) \
             VALUES ('jaypay', 'KRW', 'BANK', {number}, '2026-01-02', 2, '{request_id}', -5, now(), \
               '2026-01-02', 'AMBIGUOUS', '{detail}')"
        ))
        .await;
    }

    pub(super) async fn statements_end_on(&self) -> Date {
        let last_word: Date = sqlx::query_scalar(
            "SELECT greatest( \
               (SELECT (max(recorded_at) AT TIME ZONE $1)::date FROM payout_batch_reservation), \
               (SELECT (max(recorded_at) AT TIME ZONE $1)::date FROM payout_batch_evidence \
                WHERE kind = 'HOLD'))",
        )
        .bind(business_zone().name())
        .fetch_one(self.money.database.pool())
        .await
        .unwrap();
        banking_day_after(last_word, 2).unwrap()
    }

    pub(super) async fn statements_are_taken_through(&self, last: Date) {
        self.in_the_statements(&format!(
            "WITH days AS (SELECT day::date AS day FROM generate_series( \
               (SELECT (min(recorded_at) AT TIME ZONE '{zone}')::date FROM payout_batch_reservation), \
               '{last}'::date, interval '1 day') AS day), \
             pinned AS (INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, \
                 document, digest, opening_balance, closing_balance, line_count, listed_at) \
               SELECT 'jaypay', 'KRW', day, 1, 'STATEMENT', 'of-' || day, decode(repeat('00', 32), 'hex'), \
                 0, 0, 0, now() FROM days ON CONFLICT DO NOTHING RETURNING statement_day) \
             INSERT INTO cash_statement_taken (account, currency, statement_day, revision) \
             SELECT 'jaypay', 'KRW', day, 1 FROM days ON CONFLICT DO NOTHING",
            zone = business_zone().name()
        ))
        .await;
    }

    pub(super) async fn every_statement_is_taken(&self) {
        self.statements_are_taken_through(self.statements_end_on().await)
            .await;
    }
}

impl Granted {
    async fn closed_and_held(first: &str, then: &str) -> Self {
        let granted = Self::start().await;
        granted.told(first, 71).await;
        granted.batches.post_the_payments().await;
        granted.contradicted_by(then, 72).await;
        assert_eq!(granted.batches.unresolved().await, ALL);
        granted
    }

    async fn moved_and_held() -> Self {
        let granted = Self::closed_and_held("MOVEMENT", "CANCELLATION").await;
        granted
            .batches
            .movement_matches_a_line(&granted.batch)
            .await;
        granted
    }

    async fn refused_and_held() -> Self {
        let granted = Self::closed_and_held("REFUSAL", "MOVEMENT").await;
        granted.batches.every_statement_is_taken().await;
        granted
    }

    pub(super) async fn contradicted_by(&self, kind: &str, number: i64) {
        assert_eq!(
            self.batches.tell(&self.batch, kind, number).await,
            StatusCode::CONFLICT
        );
    }

    pub(super) async fn stays_held(&self, holds: Value) {
        assert_eq!(json!(self.batches.ended(&self.batch).await), holds);
        assert!(self.batches.read(&self.batch).await["held"].is_object());
        assert_eq!(self.batches.unresolved().await, ALL);
        self.waits().await;
    }

    pub(super) async fn waits(&self) {
        self.batches.a_day_passes().await;
        let next = self.batches.ready(&self.merchant, PRICE).await;
        assert_eq!(
            json!([next["decision"], next["reason"]]),
            json!(["WAITS", "HELD_BY_EVIDENCE"]),
            "{next}"
        );
    }

    pub(super) async fn is_released(&self, holds: Value) {
        assert_eq!(json!(self.batches.ended(&self.batch).await), holds);
        assert_eq!(self.batches.read(&self.batch).await["held"], json!(null));
        assert_eq!(self.batches.unresolved().await, 0);
        assert_eq!(self.batches.releasable(&self.batch).await, json!(null));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_asks_and_another_approves_and_the_merchant_is_paid_again_by_the_next_batch() {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    assert_eq!(
        batches.releasable(&granted.batch).await,
        json!({"holds": 1, "throughHold": 1, "unmet": [], "closesAs": null, "statementsThrough": null, "asked": null})
    );

    let asked = batches.asks_to_release(&granted.batch, "release-1").await;

    assert_eq!(asked["throughHold"], 1, "{asked}");
    granted
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;
    let waiting = batches.releasable(&granted.batch).await["asked"].clone();
    assert_eq!(
        json!([
            waiting["approvalId"],
            waiting["throughHold"],
            waiting["status"]
        ]),
        json!([asked["approvalId"], 1, "WAITING"])
    );
    let (status, own) = batches.approves(REQUESTER, &asked["approvalId"]).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{own}");
    assert_eq!(own["error"], "APPROVAL_OF_OWN_REQUEST", "{own}");
    granted
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;

    let (status, carried) = batches.approves(APPROVER, &asked["approvalId"]).await;

    assert_eq!(status, StatusCode::OK, "{carried}");
    assert_eq!(
        json!([
            carried["status"],
            carried["action"],
            carried["needed"],
            carried["amount"]
        ]),
        json!(["CARRIED_OUT", "PAYOUT_HOLD_RELEASE", "SECOND_PERSON", ALL]),
        "{carried}"
    );
    assert_eq!(carried["detail"]["throughHold"], 1, "{carried}");
    granted
        .is_released(json!([[1, "ANOTHER_OUTCOME", "RELEASED"]]))
        .await;
    let kept = &batches.holds(&granted.batch).await[0];
    assert_eq!(
        json!([
            kept["release"]["approvalId"],
            kept["release"]["throughHold"],
            kept["release"]["requestedBy"],
            kept["release"]["approvedBy"],
            kept["toldKind"],
            kept["toldNumber"]
        ]),
        json!([
            asked["approvalId"],
            1,
            REQUESTER,
            APPROVER,
            "CANCELLATION",
            "72"
        ]),
        "{kept}"
    );
    assert!(kept["endedAt"].is_string(), "{kept}");
    assert_eq!(
        (batches.total(BATCHES).await, batches.total(GRANTS).await),
        (1, 1)
    );
    assert_eq!(batches.confirmed().await, 3);

    batches.a_day_passes().await;
    let more = batches.recorded(&granted.merchant, PRICE).await;
    let next = batches.made(&granted.merchant).await;
    assert_eq!(names(batches.items(&next).await), sorted(&[&more]));
    assert_eq!(batches.total(GRANTS).await, 1);
    batches.granted(&next).await;
    assert_eq!(batches.unresolved().await, PRICE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_is_asked_for_once_by_its_key_and_once_at_a_time_for_a_batch() {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    let no_staff = batches
        .money
        .client()
        .post(format!(
            "{}{PROGRESS}/{}/hold-release",
            batches.money.service,
            granted.batch["batchId"].as_str().unwrap()
        ))
        .json(&because("release-1"));
    let (status, refused) = batches.money.send_once(no_staff).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "STAFF_NOT_NAMED", "{refused}");
    let mut keyless = because("release-1");
    keyless["requestKey"] = json!("");
    let (status, refused) = batches
        .release_as(REQUESTER, &granted.batch, &keyless)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_REQUEST_KEY", "{refused}");
    assert_eq!(batches.total(APPROVALS).await, 0);

    let first = batches.asks_to_release(&granted.batch, "release-1").await;
    let again = batches.asks_to_release(&granted.batch, "release-1").await;

    assert_eq!(first, again);
    assert_eq!(
        (batches.total(ASKED).await, batches.total(APPROVALS).await),
        (1, 1)
    );
    let (status, another) = batches
        .release_as("ops-3", &granted.batch, &because("release-1"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{another}");
    assert_eq!(another["error"], "REQUEST_KEY_REUSED", "{another}");
    let (status, open) = batches
        .release_as("ops-3", &granted.batch, &because("release-2"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{open}");
    assert_eq!(open["error"], "APPROVAL_ALREADY_OPEN", "{open}");
    let unknown = json!({"batchId": uuid::Uuid::new_v4().to_string()});
    let (status, missing) = batches
        .release_as(REQUESTER, &unknown, &because("release-1"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");

    let (status, _) = batches.approves(APPROVER, &first["approvalId"]).await;
    assert_eq!(status, StatusCode::OK);
    let after = batches.asks_to_release(&granted.batch, "release-1").await;
    assert_eq!(after, first);
    let (status, free) = batches
        .release_as(REQUESTER, &granted.batch, &because("release-3"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{free}");
    assert_eq!(free["error"], "PAYOUT_BATCH_NOT_HELD", "{free}");
    assert_eq!(batches.total(APPROVALS).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_released_while_the_ledger_cannot_prove_the_outcome_on_the_statements() {
    let open = Granted::start().await;
    open.told("HOLD", 1).await;
    assert_eq!(
        open.batches.unmet(&open.batch).await,
        json!(["OUTCOME_NOT_PROVEN"])
    );

    let moved = Granted::closed_and_held("MOVEMENT", "CANCELLATION").await;
    let batches = &moved.batches;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["MOVEMENT_NOT_ON_THE_STATEMENT"])
    );
    let key = key_of(&moved.batch);
    batches.is_allocated(&key).await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["MOVEMENT_NOT_ON_THE_STATEMENT"])
    );
    batches.has_the_line(&key, MOVEMENT).await;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));
    for (request_id, detail) in [
        (key.as_str(), "ALLOCATED_LINE_CHANGED"),
        ("of-another-request", "ALLOCATED_LINE_CHANGED"),
        ("of-another-request", "ALLOCATED_LINE_WITHDRAWN"),
    ] {
        batches
            .the_bank_changes_the_line(MOVEMENT, request_id, detail)
            .await;
        for closed in ["NULL", "now()"] {
            batches
                .money
                .execute(&format!("UPDATE cash_item SET closed_at = {closed}"))
                .await;
            assert_eq!(
                batches.unmet(&moved.batch).await,
                json!(["MOVEMENT_NOT_ON_THE_STATEMENT"]),
                "{request_id} {detail} {closed}"
            );
        }
        batches.money.execute("DELETE FROM cash_item").await;
    }
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));
    moved.told("RETURN", 71).await;
    batches.post_the_payments().await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["RETURN_NOT_ON_THE_STATEMENT"])
    );
    batches
        .in_the_statements(
            "INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
               statement_revision, request_id, amount, occurred_at, first_day, state) \
             VALUES ('jaypay', 'KRW', 'BANK', 2071, '2026-01-03', 1, 'return-71', 5, now(), '2026-01-03', \
               'AMOUNT_MISMATCH')",
        )
        .await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["RETURN_NOT_ON_THE_STATEMENT"])
    );
    batches
        .money
        .execute("DELETE FROM cash_item WHERE request_id = 'return-71'")
        .await;
    batches.matches_a_line("return-71", RETURN).await;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));
    batches
        .the_bank_changes_the_line(RETURN, "of-another-request", "ALLOCATED_LINE_CHANGED")
        .await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["RETURN_NOT_ON_THE_STATEMENT"])
    );
    batches.money.execute("DELETE FROM cash_item").await;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));
    batches
        .money
        .execute(
            "UPDATE payout_batch_work SET done_at = NULL, stopped_at = now(), \
               stopped_because = 'PAYMENT_DIFFERS', stopped_at_payment = 1 WHERE kind = 'REVERSAL'",
        )
        .await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["PAYMENTS_STOPPED"])
    );
    assert_eq!(batches.total(APPROVALS).await, 0);
    moved
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_did_not_move_is_released_only_with_every_statement_and_none_that_names_it() {
    let refused = Granted::closed_and_held("REFUSAL", "MOVEMENT").await;
    let batches = &refused.batches;
    let last = batches.statements_end_on().await;
    assert_eq!(
        batches.unmet(&refused.batch).await,
        json!(["STATEMENT_NOT_COMPLETE"])
    );
    assert_eq!(
        batches.releasable(&refused.batch).await["statementsThrough"],
        json!(last.to_string())
    );
    batches
        .statements_are_taken_through(last.previous_day().unwrap())
        .await;
    assert_eq!(
        batches.unmet(&refused.batch).await,
        json!(["STATEMENT_NOT_COMPLETE"])
    );
    batches.every_statement_is_taken().await;
    assert_eq!(batches.unmet(&refused.batch).await, json!([]));

    batches
        .money
        .execute(
            "DELETE FROM cash_statement_taken WHERE statement_day = (SELECT max(statement_day) FROM cash_statement_taken)",
        )
        .await;
    assert_eq!(
        batches.unmet(&refused.batch).await,
        json!(["STATEMENT_NOT_COMPLETE"])
    );
    batches.every_statement_is_taken().await;
    batches
        .in_the_statements(
            "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, document, \
               digest, opening_balance, closing_balance, line_count, listed_at) \
             SELECT account, currency, statement_day, 2, source, document || '-2', digest, 0, 0, 0, now() \
             FROM cash_statement_pin ORDER BY statement_day LIMIT 1",
        )
        .await;
    assert_eq!(
        batches.unmet(&refused.batch).await,
        json!(["STATEMENT_NOT_COMPLETE"])
    );
    batches
        .in_the_statements(
            "INSERT INTO cash_statement_taken (account, currency, statement_day, revision) \
             SELECT account, currency, statement_day, revision FROM cash_statement_pin ON CONFLICT DO NOTHING",
        )
        .await;
    assert_eq!(batches.unmet(&refused.batch).await, json!([]));

    let id = refused.batch["batchId"].as_str().unwrap();
    for line in [
        format!("'payout-batch-{id}', 900"),
        "'of-another-request', 71".to_owned(),
    ] {
        batches
            .in_the_statements(&format!(
                "INSERT INTO cash_item (account, currency, side, request_id, transaction_number, statement_day, \
                   statement_revision, amount, occurred_at, first_day, state, closed_at) \
                 VALUES ('jaypay', 'KRW', 'BANK', {line}, '2026-01-03', 1, -5, now(), '2026-01-03', \
                   'UNMATCHED', now())"
            ))
            .await;
        assert_eq!(
            batches.unmet(&refused.batch).await,
            json!(["REQUEST_ON_THE_STATEMENT"])
        );
        batches.money.execute("DELETE FROM cash_item").await;
    }
    refused
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;

    batches.releases(&refused.batch, "release-1").await;

    refused
        .is_released(json!([[1, "ANOTHER_OUTCOME", "RELEASED"]]))
        .await;
    assert_eq!(batches.total(GRANTS).await, 1);
    batches.a_day_passes().await;
    let again = batches.made(&refused.merchant).await;
    assert_eq!(
        names(batches.items(&again).await),
        sorted(&refused.paid.iter().collect::<Vec<_>>())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_did_not_move_stays_held_while_the_bank_holidays_after_its_hold_are_not_listed()
 {
    let refused = Granted::refused_and_held().await;
    let batches = &refused.batches;
    assert_eq!(batches.unmet(&refused.batch).await, json!([]));

    batches
        .money
        .execute(
            "SET session_replication_role = replica; \
             UPDATE payout_batch_evidence SET recorded_at = '2098-12-30 03:00:00+00' WHERE kind = 'HOLD'; \
             SET session_replication_role = origin",
        )
        .await;

    assert_eq!(
        batches.unmet(&refused.batch).await,
        json!(["BANK_HOLIDAYS_NOT_LISTED"])
    );
    assert_eq!(
        batches.releasable(&refused.batch).await["statementsThrough"],
        json!(null)
    );
    refused
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;
}

const RETURN_REQUEST: &str = "return-71";

impl Granted {
    async fn banking_holds(&self, number: i64, sent_back: &str) {
        let mut held = self
            .batches
            .evidence_body(&self.batch, "HOLD", number)
            .await;
        held["sentBack"] = json!(sent_back);
        assert_eq!(self.batches.told(&held).await, StatusCode::OK);
    }

    async fn return_is_booked_and_on_a_statement(&self) {
        self.told("RETURN", MOVEMENT).await;
        self.batches.matches_a_line(RETURN_REQUEST, 1071).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_whose_last_hold_of_banking_awaits_a_return_is_not_released_without_the_return() {
    let moved = Granted::moved_and_held().await;
    let batches = &moved.batches;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));

    moved.banking_holds(1, "AWAITS_RETURN").await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["RETURN_NOT_PROVEN"])
    );
    moved.banking_holds(2, "NOTHING").await;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));
    moved.banking_holds(3, "AWAITS_RETURN").await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["RETURN_NOT_PROVEN"])
    );
    moved
        .stays_held(json!([
            [1, "ANOTHER_OUTCOME", null],
            [2, "TOLD_BY_BANKING", null],
            [3, "TOLD_BY_BANKING", null],
            [4, "TOLD_BY_BANKING", null]
        ]))
        .await;

    moved.told("RETURN", MOVEMENT).await;
    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["RETURN_NOT_ON_THE_STATEMENT"])
    );
    batches.matches_a_line(RETURN_REQUEST, 1071).await;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_banking_last_said_was_sent_back_decides_the_same_whichever_of_hold_and_return_came_first()
 {
    for (sent_back, unmet) in [
        ("NOTHING", json!([])),
        ("AWAITS_RETURN", json!([])),
        ("BEYOND_THE_RETURN", json!(["RETURN_NOT_PROVEN"])),
    ] {
        for hold_first in [true, false] {
            let moved = Granted::moved_and_held().await;
            if hold_first {
                moved.banking_holds(1, sent_back).await;
                moved.return_is_booked_and_on_a_statement().await;
            } else {
                moved.return_is_booked_and_on_a_statement().await;
                moved.banking_holds(1, sent_back).await;
            }
            assert_eq!(
                moved.batches.unmet(&moved.batch).await,
                unmet,
                "{sent_back}, the hold first: {hold_first}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn money_sent_back_beyond_the_return_keeps_the_batch_held_though_the_return_is_booked() {
    let moved = Granted::moved_and_held().await;
    let batches = &moved.batches;
    moved.return_is_booked_and_on_a_statement().await;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));

    moved.banking_holds(1, "BEYOND_THE_RETURN").await;

    assert_eq!(
        batches.unmet(&moved.batch).await,
        json!(["RETURN_NOT_PROVEN"])
    );
    assert_eq!(
        json!(batches.ended(&moved.batch).await),
        json!([[1, "ANOTHER_OUTCOME", null], [2, "TOLD_BY_BANKING", null]])
    );
    moved.banking_holds(2, "AWAITS_RETURN").await;
    assert_eq!(batches.unmet(&moved.batch).await, json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_line_that_names_the_request_open_or_withdrawn_keeps_a_moved_batch_held() {
    let moved = Granted::moved_and_held().await;
    let batches = &moved.batches;
    let key = key_of(&moved.batch);
    for (state, detail, closed_at) in [
        ("UNMATCHED", "NULL", "NULL"),
        ("UNMATCHED", "'LINE_WITHDRAWN'", "now()"),
    ] {
        assert_eq!(batches.unmet(&moved.batch).await, json!([]));
        batches
            .in_the_statements(&format!(
                "INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
                   statement_revision, request_id, amount, occurred_at, first_day, state, detail, closed_at) \
                 VALUES ('jaypay', 'KRW', 'BANK', 900, '2026-01-03', 1, '{key}', -5, now(), '2026-01-03', \
                   '{state}', {detail}, {closed_at})"
            ))
            .await;
        assert_eq!(
            batches.unmet(&moved.batch).await,
            json!(["MOVEMENT_NOT_ON_THE_STATEMENT"]),
            "{detail}"
        );
        batches.money.execute("DELETE FROM cash_item").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_statements_of_a_request_are_found_by_an_index_among_many_thousands_of_lines() {
    use money_service::adapter::payout_batch::release::{MATCHES_ITS_LINES, NAMES_THE_REQUEST};

    let batches = Batches::start().await;
    batches
        .in_the_statements(
            "INSERT INTO cash_allocation (account, currency, request_id, statement_day, revision, ledger_day) \
             SELECT 'jaypay', 'KRW', 'request-' || n, '2026-01-02', 1, '2026-01-02' \
             FROM generate_series(1, 30000) n; \
             INSERT INTO cash_allocation_bank (account, currency, request_id, transaction_number, amount, \
               booked_second, booked_nanosecond) \
             SELECT 'jaypay', 'KRW', 'request-' || n, n, -5, 0, 0 FROM generate_series(1, 30000) n; \
             INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
               statement_revision, request_id, amount, occurred_at, first_day, state, detail, closed_at) \
             SELECT 'jaypay', 'KRW', 'BANK', n, '2026-01-02', 1, 'request-' || n, -5, now(), '2026-01-02', \
               'UNMATCHED', CASE WHEN n % 1000 = 0 THEN 'LINE_WITHDRAWN' END, \
               CASE WHEN n % 500 <> 1 THEN now() END \
             FROM generate_series(1, 30000) n; \
             INSERT INTO cash_item (account, currency, side, line_id, entry_key, ledger_xid, request_id, amount, \
               occurred_at, first_day, state, closed_at) \
             SELECT 'jaypay', 'KRW', 'LEDGER', n, 'entry-' || n, '1', 'request-' || n, 5, now(), \
               '2026-01-02', 'UNMATCHED', CASE WHEN n % 500 <> 1 THEN now() END \
             FROM generate_series(1, 30000) n; \
             ANALYZE cash_genesis; ANALYZE cash_allocation; ANALYZE cash_allocation_bank; ANALYZE cash_item",
        )
        .await;

    for mode in ["force_custom_plan", "force_generic_plan"] {
        for (sql, binds) in [
            (MATCHES_ITS_LINES, "'KRW', 'request-7'"),
            (MATCHES_ITS_LINES, "'KRW', 'request-501'"),
            (MATCHES_ITS_LINES, "'KRW', 'request-of-no-line'"),
            (NAMES_THE_REQUEST, "'KRW', 'request-7', 7"),
            (NAMES_THE_REQUEST, "'KRW', 'request-of-no-line', 7"),
            (NAMES_THE_REQUEST, "'KRW', 'request-of-no-line', 40000"),
        ] {
            let plan = batches.plan_in(mode, sql, binds).await;
            println!("{mode} {binds}\n{plan}\n");
            for table in ["cash_item", "cash_allocation", "cash_allocation_bank"] {
                assert!(
                    !plan.lines().any(|line| line.contains("Seq Scan")
                        && line.contains(&format!("on {table} "))
                        && !line.contains("never executed")),
                    "{mode} {binds}\n{plan}"
                );
            }
            let most = plan
                .lines()
                .filter_map(|line| line.split("rows=").nth(1))
                .filter_map(|rest| rest.split([' ', '.', ')']).next()?.parse::<i64>().ok())
                .max()
                .unwrap();
            assert!(most <= 2, "{most} rows\n{mode} {binds}\n{plan}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_without_an_open_hold_is_read_without_the_statements() {
    use money_service::adapter::payout_batch::release::Releases;

    let granted = Granted::start().await;
    let batches = &granted.batches;
    let id = uuid::Uuid::parse_str(granted.batch["batchId"].as_str().unwrap()).unwrap();
    let releases = Releases::new(batches.money.database.clone(), business_zone());
    granted.told("MOVEMENT", 71).await;
    batches
        .money
        .execute("REVOKE SELECT ON cash_genesis FROM money_service")
        .await;

    let read = releases.releasable(id).await.unwrap().unwrap();
    assert_eq!((read.open_holds, read.unmet), (0, vec![]));

    granted.contradicted_by("CANCELLATION", 72).await;
    assert!(releases.releasable(id).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contradiction_between_the_request_and_the_approval_overtakes_it_and_the_hold_stays() {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    let asked = batches.asks_to_release(&granted.batch, "release-1").await;

    granted.contradicted_by("REFUSAL", 73).await;
    let (status, overtaken) = batches.approves(APPROVER, &asked["approvalId"]).await;

    assert_eq!(status, StatusCode::OK, "{overtaken}");
    assert_eq!(
        json!([overtaken["status"], overtaken["outcome"]]),
        json!(["OVERTAKEN", "NEW_CONTRADICTION"]),
        "{overtaken}"
    );
    let both_open = json!([[1, "ANOTHER_OUTCOME", null], [2, "ANOTHER_OUTCOME", null]]);
    granted.stays_held(both_open.clone()).await;
    assert_eq!(
        batches.releasable(&granted.batch).await,
        json!({"holds": 2, "throughHold": 2, "unmet": [], "closesAs": null, "statementsThrough": null, "asked": null})
    );

    let waiting = batches.asks_to_release(&granted.batch, "release-2").await;
    assert_eq!(waiting["throughHold"], 2, "{waiting}");
    granted.told("HOLD", 1).await;
    batches.money.approvals.sweep().await.unwrap();

    let (_, swept) = batches.money.get("/money/approvals?status=OVERTAKEN").await;
    assert_eq!(
        swept["approvals"][0]["approvalId"], waiting["approvalId"],
        "{swept}"
    );
    let (status, late) = batches.approves(APPROVER, &waiting["approvalId"]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{late}");
    assert_eq!(batches.unresolved().await, ALL);

    let last = batches.releases(&granted.batch, "release-3").await;
    assert_eq!(last["throughHold"], 3, "{last}");
    granted
        .is_released(json!([
            [1, "ANOTHER_OUTCOME", "RELEASED"],
            [2, "ANOTHER_OUTCOME", "RELEASED"],
            [3, "TOLD_BY_BANKING", "RELEASED"]
        ]))
        .await;
    for hold in batches.holds(&granted.batch).await {
        assert_eq!(hold["release"]["approvalId"], last["approvalId"], "{hold}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_the_bank_changes_to_another_request_before_the_approval_overtakes_it() {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    let asked = batches.asks_to_release(&granted.batch, "release-1").await;
    batches
        .the_bank_changes_the_line(MOVEMENT, "of-another-request", "ALLOCATED_LINE_CHANGED")
        .await;

    let (status, overtaken) = batches.approves(APPROVER, &asked["approvalId"]).await;

    assert_eq!(status, StatusCode::OK, "{overtaken}");
    assert_eq!(
        json!([overtaken["status"], overtaken["outcome"]]),
        json!(["OVERTAKEN", "MOVEMENT_NOT_ON_THE_STATEMENT"]),
        "{overtaken}"
    );
    granted
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_contradiction_after_a_release_holds_the_batch_again_and_what_was_seen_does_not() {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    granted.told("HOLD", 1).await;
    batches.releases(&granted.batch, "release-1").await;
    let seen = json!([
        [1, "ANOTHER_OUTCOME", "RELEASED"],
        [2, "TOLD_BY_BANKING", "RELEASED"]
    ]);
    granted.is_released(seen.clone()).await;

    granted.contradicted_by("CANCELLATION", 72).await;
    granted.told("HOLD", 1).await;
    granted.is_released(seen).await;
    batches.a_day_passes().await;
    batches.recorded(&granted.merchant, PRICE).await;
    let next = batches.made(&granted.merchant).await;

    granted.told("HOLD", 2).await;

    assert_eq!(
        json!(batches.ended(&granted.batch).await),
        json!([
            [1, "ANOTHER_OUTCOME", "RELEASED"],
            [2, "TOLD_BY_BANKING", "RELEASED"],
            [3, "TOLD_BY_BANKING", null]
        ])
    );
    assert_eq!(batches.unresolved().await, ALL);
    let held = batches.read(&granted.batch).await["held"].clone();
    assert_eq!(
        json!([held["number"], held["reason"]]),
        json!([3, "TOLD_BY_BANKING"])
    );
    assert_eq!(batches.dispatch(&next).await.0, StatusCode::CONFLICT);
    assert_eq!(batches.total(GRANTS).await, 1);

    batches.releases(&granted.batch, "release-2").await;
    batches.granted(&next).await;
    assert_eq!(batches.unresolved().await, PRICE);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_approvals_and_a_sweep_at_once_release_a_batch_once() {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    let asked = batches.asks_to_release(&granted.batch, "release-1").await;
    let next = std::sync::atomic::AtomicUsize::new(0);

    let approving = concurrently(2, || {
        let staff = [APPROVER, "ops-3"][next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)];
        let approval = batches.approval(staff, &asked["approvalId"]);
        async move { approval.send().await.unwrap().status().as_u16() }
    });
    let (mut statuses, swept) = tokio::join!(approving, batches.money.approvals.sweep());

    swept.unwrap();
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409]);
    batches.money.approvals.sweep().await.unwrap();
    granted
        .is_released(json!([[1, "ANOTHER_OUTCOME", "RELEASED"]]))
        .await;
    assert_eq!(
        batches
            .total("SELECT count(*) FROM approval_decision WHERE decision = 'CARRIED_OUT'")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_and_a_new_contradiction_at_once_leave_the_batch_held_either_way() {
    for round in 0..4 {
        let granted = Granted::moved_and_held().await;
        let batches = &granted.batches;
        let asked = batches.asks_to_release(&granted.batch, "release-1").await;
        let body = batches.evidence_body(&granted.batch, "REFUSAL", 73).await;

        let ((status, decided), told) = tokio::join!(
            batches.approves(APPROVER, &asked["approvalId"]),
            batches.told(&body)
        );

        assert_eq!(status, StatusCode::OK, "{decided}");
        assert_eq!(told, StatusCode::CONFLICT);
        let holds = json!(batches.ended(&granted.batch).await);
        match decided["status"].as_str() {
            Some("CARRIED_OUT") => assert_eq!(
                holds,
                json!([
                    [1, "ANOTHER_OUTCOME", "RELEASED"],
                    [2, "ANOTHER_OUTCOME", null]
                ])
            ),
            Some("OVERTAKEN") => assert_eq!(
                holds,
                json!([[1, "ANOTHER_OUTCOME", null], [2, "ANOTHER_OUTCOME", null]])
            ),
            _ => panic!("round {round} {decided}"),
        }
        assert_eq!(batches.unresolved().await, ALL, "round {round} {decided}");
        granted.waits().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_asked_for_while_a_release_is_carried_out_waits_for_it_and_is_made() {
    for _ in 0..TRIES {
        if is_made_after_the_release().await {
            return;
        }
    }
    panic!("no request for a batch waited for the release of the hold of its merchant");
}

async fn is_made_after_the_release() -> bool {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    let asked = batches.asks_to_release(&granted.batch, "release-1").await;
    batches.a_day_passes().await;
    batches.recorded(&granted.merchant, PRICE).await;
    let make = batches.make_body(&granted.merchant, ACCOUNT).await;
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let releasing = sent(batches.approval(APPROVER, &asked["approvalId"]));
    until_waits_for(&batches.money, "UPDATE payout_usage").await;
    let making = sent(batches.post(&batches.payment, "/ledger/payout-batches", &make));
    if !waits_before_it_is_answered(&batches.money, "hashtext('payout-batch')", &releasing).await {
        return false;
    }

    holder.commit().await.unwrap();

    let ((released, carried), (status, answer)) = (releasing.await.unwrap(), making.await.unwrap());
    if status == StatusCode::SERVICE_UNAVAILABLE || carried["status"] != "CARRIED_OUT" {
        return false;
    }
    assert_eq!(released, StatusCode::OK, "{carried}");
    assert_eq!(answer["decision"], "MAKING", "{answer}");
    assert_eq!(batches.unresolved().await, 0);
    batches.post_the_payments().await;
    let next = batches.make(&granted.merchant, ACCOUNT).await["batch"].clone();
    batches.granted(&next).await;
    assert_eq!(batches.unresolved().await, PRICE);
    true
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_and_a_grant_of_the_next_batch_at_once_count_what_is_unresolved_once() {
    for round in 0..4 {
        let granted = Granted::refused_and_held().await;
        let batches = &granted.batches;
        batches.releases(&granted.batch, "release-1").await;
        batches.a_day_passes().await;
        let next = batches.made(&granted.merchant).await;
        granted.told("HOLD", 1).await;
        assert_eq!(batches.unresolved().await, ALL);
        batches.every_statement_is_taken().await;
        let asked = batches.asks_to_release(&granted.batch, "release-2").await;
        let dispatch = batches.dispatch_body(&next).await;

        let ((status, carried), (answered, grant)) = tokio::join!(
            batches.approves(APPROVER, &asked["approvalId"]),
            batches.dispatched(&dispatch)
        );

        assert_eq!(status, StatusCode::OK, "{carried}");
        assert_eq!(carried["status"], "CARRIED_OUT", "round {round} {carried}");
        let was_granted = answered == StatusCode::OK && grant["decision"] == "GRANTED_NOW";
        assert!(
            was_granted || answered == StatusCode::CONFLICT,
            "round {round} {answered} {grant}"
        );
        assert_eq!(
            (batches.unresolved().await, batches.total(GRANTS).await),
            if was_granted { (ALL, 2) } else { (0, 1) },
            "round {round}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_ends_around_a_commit_of_a_release_leaves_it_whole_and_the_next_ends_it() {
    let granted = Granted::moved_and_held().await;
    let batches = &granted.batches;
    let money = &batches.money;
    let holder = batches
        .keeps("LOCK TABLE payout_batch_hold_release IN ACCESS EXCLUSIVE MODE")
        .await;
    let asking = sent(
        money
            .client()
            .post(format!(
                "{}{PROGRESS}/{}/hold-release",
                money.service,
                granted.batch["batchId"].as_str().unwrap()
            ))
            .header("x-jaypay-staff", REQUESTER)
            .json(&because("release-1")),
    );
    batches.ends_waiting("payout_batch_hold_release").await;
    let (status, lost) = asking.await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{lost}");
    assert_eq!(lost["error"], "PAYOUT_HOLD_RELEASE_NOT_KEPT", "{lost}");
    holder.rollback().await.unwrap();
    assert_eq!(
        (batches.total(ASKED).await, batches.total(APPROVALS).await),
        (0, 0)
    );
    let asked = batches.asks_to_release(&granted.batch, "release-1").await;

    fail_parallel::cfg(
        money.settings.failpoints.clone(),
        APPROVAL_BEFORE_CARRY_OUT,
        "panic",
    )
    .unwrap();
    let died = batches
        .approval(APPROVER, &asked["approvalId"])
        .send()
        .await;
    assert!(died.is_err(), "{died:?}");
    fail_parallel::remove(money.settings.failpoints.clone(), APPROVAL_BEFORE_CARRY_OUT);
    let (_, approved) = money.get("/money/approvals?status=APPROVED").await;
    assert_eq!(
        approved["approvals"][0]["approvalId"], asked["approvalId"],
        "{approved}"
    );
    granted
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;

    let holder = batches
        .keeps(&LOCK_OF_THE_MERCHANT.replace("{merchant}", &granted.merchant))
        .await;
    let usage = batches.keeps("SELECT 1 FROM payout_usage FOR UPDATE").await;
    let sweeping = {
        let approvals = money.approvals.clone();
        tokio::spawn(async move { approvals.sweep().await })
    };
    until_waits_for(money, "hashtext('payout-batch')").await;
    holder.rollback().await.unwrap();
    batches.ends_waiting("UPDATE payout_usage").await;
    sweeping.await.unwrap().unwrap();
    usage.rollback().await.unwrap();
    let (_, approved) = money.get("/money/approvals?status=APPROVED").await;
    assert_eq!(
        approved["approvals"][0]["approvalId"], asked["approvalId"],
        "{approved}"
    );
    granted
        .stays_held(json!([[1, "ANOTHER_OUTCOME", null]]))
        .await;

    money.approvals.sweep().await.unwrap();

    granted
        .is_released(json!([[1, "ANOTHER_OUTCOME", "RELEASED"]]))
        .await;
    let id = asked["approvalId"].as_i64().unwrap();
    let carried = money.approvals.book.find(id).await.unwrap().unwrap();
    for _ in 0..2 {
        money.approvals.carry_out(&carried).await;
        money.approvals.sweep().await.unwrap();
    }
    granted
        .is_released(json!([[1, "ANOTHER_OUTCOME", "RELEASED"]]))
        .await;
    assert_eq!(
        batches
            .total("SELECT count(*) FROM approval_decision WHERE decision = 'CARRIED_OUT'")
            .await,
        1
    );
    assert_eq!(
        batches.asks_to_release(&granted.batch, "release-1").await,
        asked
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_with_two_held_batches_waits_until_both_are_released() {
    let granted = Granted::refused_and_held().await;
    let batches = &granted.batches;
    batches.releases(&granted.batch, "release-1").await;
    batches.a_day_passes().await;
    let second = batches.made(&granted.merchant).await;
    batches.granted(&second).await;
    assert_eq!(batches.tell(&second, "REFUSAL", 81).await, StatusCode::OK);
    batches.post_the_payments().await;
    assert_eq!(
        batches.tell(&second, "MOVEMENT", 82).await,
        StatusCode::CONFLICT
    );
    granted.told("HOLD", 1).await;
    batches.every_statement_is_taken().await;
    assert_eq!(batches.unresolved().await, 2 * ALL);

    batches.releases(&granted.batch, "release-2").await;

    assert_eq!(batches.unresolved().await, ALL);
    granted.waits().await;
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_wait WHERE reason = 'HELD_BY_EVIDENCE'")
            .await,
        1
    );
    batches.releases(&second, "release-1").await;
    assert_eq!(batches.unresolved().await, 0);
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_wait")
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_for_stopped_payments_is_not_released_and_keeps_its_recheck() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("MOVEMENT", 71).await;
    batches.movement_matches_a_line(&granted.batch).await;
    batches
        .money
        .execute(&format!(
            "UPDATE payout_obligation SET control_revision = control_revision + 1000000 WHERE payment_id = {}",
            granted.paid[1].payment_id
        ))
        .await;
    batches.look(super::posting::pace(1)).await;
    assert_eq!(
        batches.read(&granted.batch).await["held"]["reason"],
        "PAYOUTS_DO_NOT_MATCH"
    );

    let (status, refused) = batches
        .release_as(REQUESTER, &granted.batch, &because("release-1"))
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_BATCH_NOT_HELD", "{refused}");
    assert_eq!(batches.releasable(&granted.batch).await, json!(null));
    assert_eq!(batches.total(APPROVALS).await, 0);
    let other = new_member();
    batches.recorded(&other, PRICE).await;
    assert_eq!(batches.made(&other).await["merchantId"], other);
}
