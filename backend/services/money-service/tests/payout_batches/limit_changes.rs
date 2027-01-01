use std::time::Duration;

use reqwest::RequestBuilder;
use sqlx::{Connection, PgConnection};
use time::OffsetDateTime;

use super::{
    ACCOUNT, Batches, Caller, PRICE, StatusCode, Value,
    grants::scheduler,
    json,
    limits::{APPROVE, REQUEST, approve, refusal, request},
    new_member,
    posting::pace,
    sent, until_waits_for,
};
use crate::support::{Money, Postgres, generated, ledger::backend_pid};

const MANY: i64 = 1_000 * PRICE;
const GRANTS: &str = "/ledger/payout-batches/dispatch-grants";
const THE_LOCK_OF_THE_MERCHANT: &str = "hashtext('payout-batch')";
const THE_LOCK_OF_THE_LIMITS: &str = "hashtext('payout-budget')";
const THE_CHANGE_IS_KEPT: &str = "INSERT INTO payout_merchant_limit_change";
const NO_CHANGE_IS_KEPT: &str =
    "LOCK TABLE payout_merchant_limit_change IN SHARE ROW EXCLUSIVE MODE";
const CHANGES_KEPT: &str = "SELECT count(*) FROM payout_merchant_limit_change";
const RESERVED: &str = "SELECT count(*) FROM payout_batch_reservation";
const ABOVE_A_TOTAL: &str = "SELECT count(*) FROM payout_merchant_limit
    WHERE maximum > (SELECT least(round_amount, unresolved_amount) FROM payout_total_limit)";

fn of(merchant: &str) -> String {
    format!("/ledger/payout-limits/merchants/{merchant}")
}

fn by_kim(mut change: Value) -> Value {
    for (name, value) in [
        ("commandKey", generated(32)),
        ("staff", "kim".to_owned()),
        ("reasonCode", "CUSTOMER_REQUEST".to_owned()),
        ("reason", "The sales of the merchant grew".to_owned()),
        ("reference", "CASE-7".to_owned()),
    ] {
        change[name] = json!(value);
    }
    change
}

fn set_to(maximum: i64, seen: Option<i64>) -> Value {
    by_kim(json!({"maximum": maximum, "expectedMaximum": seen}))
}

fn back_to_the_default(seen: Option<i64>) -> Value {
    by_kim(json!({"toDefault": true, "expectedMaximum": seen}))
}

fn refused_as(answer: &(StatusCode, Value), status: StatusCode, error: &str) {
    assert_eq!(answer.0, status, "{}", answer.1);
    assert_eq!(answer.1["error"], error, "{}", answer.1);
}

async fn until_waits_behind(money: &Money, statement: &str, holder: i32) -> i32 {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let pid = sqlx::query_scalar(
                "SELECT pid FROM pg_stat_activity WHERE datname = current_database()
                 AND wait_event_type = 'Lock' AND strpos(query, $1) > 0
                 AND $2 = ANY(pg_blocking_pids(pid)) LIMIT 1",
            )
            .bind(statement)
            .bind(holder)
            .fetch_optional(money.owner.pool())
            .await
            .unwrap();
            if let Some(pid) = pid {
                return pid;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("nothing waits in {statement} behind {holder}"))
}

impl Batches {
    async fn with_one_person_setting(
        round: i64,
        unresolved: i64,
        default: i64,
        one_person: i64,
    ) -> Self {
        let batches = Self::with_limits(round, unresolved, default).await;
        batches.one_person_may_set(one_person).await;
        batches
    }

    async fn one_person_may_set(&self, largest: i64) {
        self.money
            .execute(&format!(
                "UPDATE payout_total_limit SET largest_by_one_person = {largest}"
            ))
            .await;
    }

    async fn the_default_is(&self, maximum: i64) {
        self.money
            .execute(&format!(
                "UPDATE payout_merchant_limit SET maximum = {maximum} WHERE merchant_id IS NULL"
            ))
            .await;
    }

    async fn another_instance(&self) -> Caller {
        let database = self.money.postgres.database().await;
        Caller::of_an_instance_on(&self.money, "payment-service", database).await
    }

    fn get(&self, caller: &Caller, path: &str) -> RequestBuilder {
        self.money
            .client()
            .get(format!("{}{path}", caller.address))
            .headers(caller.headers.clone())
    }

    async fn change(&self, merchant: &str, change: &Value) -> (StatusCode, Value) {
        self.asked(&of(merchant), change).await
    }

    async fn changed(&self, merchant: &str, change: &Value) -> Value {
        let (status, answer) = self.change(merchant, change).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn limit_of(&self, merchant: &str) -> Value {
        let (status, answer) = self
            .money
            .send_once(self.get(&self.payment, &of(merchant)))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn changes(&self, query: &str) -> Value {
        let path = format!("/ledger/payout-limits/changes{query}");
        let (status, answer) = self.money.send_once(self.get(&self.payment, &path)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn own_limit(&self, merchant: &str) -> Option<i64> {
        sqlx::query_scalar("SELECT maximum FROM payout_merchant_limit WHERE merchant_id::text = $1")
            .bind(merchant)
            .fetch_optional(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn stops_and_commands(&self) -> Value {
        sqlx::query_scalar(
            "SELECT jsonb_build_array(
                (SELECT jsonb_build_array(incarnation, revision) FROM payout_control),
                (SELECT count(*) FROM payout_block),
                (SELECT count(*) FROM payout_block_event),
                (SELECT count(*) FROM payout_control_command))",
        )
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn two_people(&self) -> (PgConnection, PgConnection) {
        self.money
            .execute(&format!(
                "CREATE ROLE maker LOGIN;
                 CREATE ROLE checker LOGIN;
                 GRANT CONNECT ON DATABASE money TO maker, checker;
                 GRANT USAGE ON SCHEMA public TO maker, checker;
                 GRANT EXECUTE ON FUNCTION {REQUEST} TO maker;
                 GRANT EXECUTE ON FUNCTION {APPROVE} TO maker, checker"
            ))
            .await;
        let postgres: &Postgres = &self.money.postgres;
        (
            PgConnection::connect(&postgres.url_of("maker"))
                .await
                .unwrap(),
            PgConnection::connect(&postgres.url_of("checker"))
                .await
                .unwrap(),
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_payment_service_reads_and_changes_the_limit_of_a_merchant() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let merchant = new_member();
    let changes = "/ledger/payout-limits/changes";
    for path in [of(&merchant), changes.to_owned()] {
        let (status, answer) = batches
            .money
            .send_once(batches.get(&batches.banking, &path))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path} {answer}");
        let (status, answer) = batches
            .money
            .send_once(batches.get(&batches.payment, &path))
            .await;
        assert_eq!(status, StatusCode::OK, "{path} {answer}");
    }
    let change = set_to(2 * PRICE, None);
    let (status, answer) = batches
        .money
        .send_once(batches.post(&batches.banking, &of(&merchant), &change))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(batches.own_limit(&merchant).await, None);
    assert_eq!(batches.total(CHANGES_KEPT).await, 0);
    batches.changed(&merchant, &change).await;
    assert_eq!(batches.own_limit(&merchant).await, Some(2 * PRICE));
    let mut listed = 0;
    for (service, routes) in jaypay_common::service_identity::callers() {
        for (route, callers) in routes {
            if route.contains("/ledger/payout-limits/") {
                listed += 1;
                assert_eq!(
                    (service.as_str(), callers.as_slice()),
                    ("money-service", &["payment-service".to_owned()][..]),
                    "{route}"
                );
            }
        }
    }
    assert_eq!(listed, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limit_of_a_merchant_is_read_with_the_default_the_totals_and_the_most_of_one_person() {
    let batches =
        Batches::with_one_person_setting(9 * PRICE, 8 * PRICE, 3 * PRICE, 5 * PRICE).await;
    let merchant = new_member();
    assert_eq!(
        batches.limit_of(&merchant).await,
        json!({
            "merchantId": merchant, "currency": "KRW", "applied": 3 * PRICE, "own": null,
            "default": 3 * PRICE, "largestByOnePerson": 5 * PRICE, "smallerTotal": 8 * PRICE,
        })
    );
    batches.changed(&merchant, &set_to(PRICE, None)).await;
    let read = batches.limit_of(&merchant).await;
    assert_eq!(
        json!([read["applied"], read["own"], read["default"]]),
        json!([PRICE, PRICE, 3 * PRICE])
    );
    batches
        .changed(&merchant, &back_to_the_default(Some(PRICE)))
        .await;
    let read = batches.limit_of(&merchant).await;
    assert_eq!(
        json!([read["applied"], read["own"]]),
        json!([3 * PRICE, null])
    );
    for not_a_merchant in ["0", "x", "01", "-1"] {
        let (status, answer) = batches
            .money
            .send_once(batches.get(&batches.payment, &of(not_a_merchant)))
            .await;
        refused_as(
            &(status, answer),
            StatusCode::BAD_REQUEST,
            "INVALID_MEMBERSHIP_ID",
        );
    }
}

struct Beside {
    default_when_granted: i64,
    change_to: i64,
    grant_first: StatusCode,
    change_first: StatusCode,
}

const LOWERED: Beside = Beside {
    default_when_granted: MANY,
    change_to: PRICE - 1,
    grant_first: StatusCode::OK,
    change_first: StatusCode::CONFLICT,
};

const RAISED: Beside = Beside {
    default_when_granted: PRICE - 1,
    change_to: PRICE,
    grant_first: StatusCode::CONFLICT,
    change_first: StatusCode::OK,
};

async fn sealed_before_the_default_became(batches: &Batches, default: i64) -> (String, Value) {
    let merchant = new_member();
    batches.the_default_is(MANY).await;
    batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    batches.the_default_is(default).await;
    (merchant, batch)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_waits_for_a_grant_of_the_merchant_leaves_it_the_limit_before() {
    let batches = Batches::with_one_person_setting(MANY, MANY, MANY, MANY).await;
    let another = batches.another_instance().await;
    for beside in [LOWERED, RAISED] {
        let (merchant, batch) =
            sealed_before_the_default_became(&batches, beside.default_when_granted).await;
        let reserved = batches.total(RESERVED).await;
        let mut holder = batches.money.owner.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
            .execute(&mut *holder)
            .await
            .unwrap();
        let body = batches.dispatch_body(&batch).await;
        let grant = sent(batches.post(&batches.banking, GRANTS, &body));
        let granting = until_waits_for(&batches.money, "FROM payout_usage").await;
        let change = set_to(beside.change_to, None);
        let changing = sent(batches.post(&another, &of(&merchant), &change));
        until_waits_behind(&batches.money, THE_LOCK_OF_THE_MERCHANT, granting).await;
        assert_eq!(batches.own_limit(&merchant).await, None);
        holder.commit().await.unwrap();

        let (granted, answer) = grant.await.unwrap();
        assert_eq!(granted, beside.grant_first, "{answer}");
        let (changed, answer) = changing.await.unwrap();
        assert_eq!(changed, StatusCode::OK, "{answer}");
        assert_eq!(batches.own_limit(&merchant).await, Some(beside.change_to));
        assert_eq!(
            batches.total(RESERVED).await - reserved,
            i64::from(beside.grant_first == StatusCode::OK)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_that_waits_for_a_change_of_the_merchant_is_judged_by_the_limit_after() {
    let batches = Batches::with_one_person_setting(MANY, MANY, MANY, MANY).await;
    let another = batches.another_instance().await;
    for beside in [LOWERED, RAISED] {
        let (merchant, batch) =
            sealed_before_the_default_became(&batches, beside.default_when_granted).await;
        let reserved = batches.total(RESERVED).await;
        let mut holder = batches.money.owner.begin().await.unwrap();
        sqlx::raw_sql(NO_CHANGE_IS_KEPT)
            .execute(&mut *holder)
            .await
            .unwrap();
        let held_by = backend_pid(&mut holder).await;
        let change = set_to(beside.change_to, None);
        let changing = sent(batches.post(&another, &of(&merchant), &change));
        let changer = until_waits_behind(&batches.money, THE_CHANGE_IS_KEPT, held_by).await;
        let body = batches.dispatch_body(&batch).await;
        let grant = sent(batches.post(&batches.banking, GRANTS, &body));
        until_waits_behind(&batches.money, THE_LOCK_OF_THE_MERCHANT, changer).await;
        assert_eq!(batches.own_limit(&merchant).await, None);
        holder.commit().await.unwrap();

        let (changed, answer) = changing.await.unwrap();
        assert_eq!(changed, StatusCode::OK, "{answer}");
        let (granted, answer) = grant.await.unwrap();
        assert_eq!(granted, beside.change_first, "{answer}");
        assert_eq!(batches.own_limit(&merchant).await, Some(beside.change_to));
        assert_eq!(
            batches.total(RESERVED).await - reserved,
            i64::from(beside.change_first == StatusCode::OK)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_over_the_limit_leaves_after_the_raise_and_no_other_merchant_was_stopped() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let (merchant, other) = (new_member(), new_member());
    batches.recorded(&merchant, 2 * PRICE).await;
    batches.recorded(&other, PRICE).await;
    let waits = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(
        json!([waits["decision"], waits["reason"], waits["amount"]]),
        json!(["WAITS", "OVER_THE_MAXIMUM", 2 * PRICE])
    );
    batches.closed(&other).await;
    let before = batches.stops_and_commands().await;

    let changed = batches.changed(&merchant, &set_to(2 * PRICE, None)).await;

    assert_eq!(changed["ownAfter"], 2 * PRICE);
    batches.post_the_payments().await;
    let of_the_other = batches.make(&other, ACCOUNT).await;
    assert_eq!(
        of_the_other["decision"], "BATCH_OF_THE_DAY",
        "{of_the_other}"
    );
    batches.granted(&of_the_other["batch"]).await;
    let batch = batches.made(&merchant).await;
    assert_eq!(batch["amount"], 2 * PRICE);
    batches.granted(&batch).await;
    assert_eq!(batches.total(RESERVED).await, 2);
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_wait")
            .await,
        0
    );
    assert_eq!(batches.stops_and_commands().await, before);
    assert_eq!(batches.own_limit(&other).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_of_another_merchant_does_not_wait_for_a_change_that_holds_its_locks() {
    let batches = Batches::with_one_person_setting(MANY, MANY, MANY, MANY).await;
    let another = batches.another_instance().await;
    let (merchant, other) = (new_member(), new_member());
    batches.recorded(&other, PRICE).await;
    let batch = batches.made(&other).await;
    batches.recorded(&merchant, PRICE).await;
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::raw_sql(NO_CHANGE_IS_KEPT)
        .execute(&mut *holder)
        .await
        .unwrap();
    let held_by = backend_pid(&mut holder).await;
    let change = set_to(PRICE, None);
    let changing = sent(batches.post(&another, &of(&merchant), &change));
    let changer = until_waits_behind(&batches.money, THE_CHANGE_IS_KEPT, held_by).await;

    batches.granted(&batch).await;
    let made = batches.make(&other, ACCOUNT).await;
    assert_eq!(made["decision"], "BATCH_OF_THE_DAY", "{made}");
    let asked = batches.make_body(&merchant, ACCOUNT).await;
    let of_the_merchant = sent(batches.post(&batches.payment, "/ledger/payout-batches", &asked));
    until_waits_behind(&batches.money, THE_LOCK_OF_THE_MERCHANT, changer).await;

    holder.commit().await.unwrap();
    let (changed, answer) = changing.await.unwrap();
    assert_eq!(changed, StatusCode::OK, "{answer}");
    let (status, answer) = of_the_merchant.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["decision"], "MAKING", "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lower_limit_leaves_the_grant_that_was_given_and_refuses_what_comes_above_it() {
    let batches = Batches::with_one_person_setting(MANY, MANY, MANY, MANY).await;
    let (merchant, sealed_only) = (new_member(), new_member());
    batches.recorded(&merchant, 2 * PRICE).await;
    let batch = batches.made(&merchant).await;
    batches.granted(&batch).await;
    batches.recorded(&sealed_only, 2 * PRICE).await;
    let not_granted = batches.made(&sealed_only).await;

    batches.changed(&merchant, &set_to(PRICE, None)).await;
    batches.changed(&sealed_only, &set_to(PRICE, None)).await;

    batches.granted(&batch).await;
    assert_eq!(batches.usage().await, (1, 2 * PRICE, 2 * PRICE));
    let (status, answer) = batches.dispatch(&not_granted).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(batches.total(RESERVED).await, 1);
    batches.close(&batch, "closed_as = 'MOVED'").await;
    batches.a_day_passes().await;
    batches.recorded(&merchant, 2 * PRICE).await;
    let next = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(
        json!([next["decision"], next["reason"], next["amount"]]),
        json!(["WAITS", "OVER_THE_MAXIMUM", 2 * PRICE])
    );
    let still_open = batches.make(&sealed_only, ACCOUNT).await;
    assert_eq!(still_open["decision"], "OPEN_BATCH", "{still_open}");
    batches
        .changed(&sealed_only, &set_to(2 * PRICE, Some(PRICE)))
        .await;
    batches.granted(&still_open["batch"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_changes_of_the_same_page_one_is_kept_and_the_other_refused() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let another = batches.another_instance().await;
    for round in 0..10 {
        let merchant = new_member();
        let (one, other) = (set_to(2 * PRICE, None), set_to(3 * PRICE, None));
        let answers = tokio::join!(
            sent(batches.post(&batches.payment, &of(&merchant), &one)),
            sent(batches.post(&another, &of(&merchant), &other)),
        );
        let answers = [answers.0.unwrap(), answers.1.unwrap()];
        let kept: Vec<_> = answers
            .iter()
            .filter(|(status, _)| *status == StatusCode::OK)
            .collect();
        let refused: Vec<_> = answers
            .iter()
            .filter(|(status, _)| *status == StatusCode::CONFLICT)
            .collect();
        assert_eq!((kept.len(), refused.len()), (1, 1), "{answers:?}");
        assert_eq!(
            refused[0].1["error"], "PAYOUT_LIMIT_CHANGED_MEANWHILE",
            "{answers:?}"
        );
        assert_eq!(
            json!(batches.own_limit(&merchant).await),
            kept[0].1["ownAfter"]
        );
        assert_eq!(batches.total(CHANGES_KEPT).await, round + 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_keeps_its_person_reason_and_both_values_and_one_that_fails_keeps_nothing() {
    let batches = Batches::with_one_person_setting(MANY, MANY, 3 * PRICE, 5 * PRICE).await;
    let merchant = new_member();
    let first = set_to(2 * PRICE, None);

    let changed = batches.changed(&merchant, &first).await;

    let kept: Value = sqlx::query_scalar(
        "SELECT to_jsonb(kept) - 'changed_at' - 'change_number' FROM payout_merchant_limit_change kept",
    )
    .fetch_one(batches.money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        json!({
            "command_key": first["commandKey"], "merchant_id": merchant.parse::<i64>().unwrap(),
            "currency": "KRW", "own_before": null, "own_after": 2 * PRICE, "default_then": 3 * PRICE,
            "staff": "kim", "reason_code": "CUSTOMER_REQUEST",
            "reason": "The sales of the merchant grew", "reference": "CASE-7",
        })
    );
    let changed_at: OffsetDateTime =
        sqlx::query_scalar("SELECT changed_at FROM payout_merchant_limit_change")
            .fetch_one(batches.money.database.pool())
            .await
            .unwrap();
    assert_eq!(
        changed,
        json!({
            "by": "ONE_PERSON", "changeNumber": 1, "commandKey": first["commandKey"],
            "merchantId": merchant, "currency": "KRW", "ownBefore": null, "ownAfter": 2 * PRICE,
            "defaultThen": 3 * PRICE, "staff": "kim", "reasonCode": "CUSTOMER_REQUEST",
            "reason": "The sales of the merchant grew", "reference": "CASE-7",
            "changedAt": jaypay_common::instant::text(changed_at),
        })
    );

    for refused in [
        set_to(5 * PRICE + 1, Some(2 * PRICE)),
        set_to(4 * PRICE, Some(PRICE)),
        set_to(2 * PRICE, Some(2 * PRICE)),
    ] {
        let (status, answer) = batches.change(&merchant, &refused).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    }
    assert_eq!(batches.total(CHANGES_KEPT).await, 1);
    assert_eq!(batches.own_limit(&merchant).await, Some(2 * PRICE));

    let second = set_to(4 * PRICE, Some(2 * PRICE));
    batches
        .money
        .execute("REVOKE INSERT ON payout_merchant_limit_change FROM money_service")
        .await;
    let (status, answer) = batches.change(&merchant, &second).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(batches.total(CHANGES_KEPT).await, 1);
    assert_eq!(batches.own_limit(&merchant).await, Some(2 * PRICE));
    batches
        .money
        .execute("GRANT INSERT ON payout_merchant_limit_change TO money_service")
        .await;
    let later = batches.changed(&merchant, &second).await;
    assert_eq!(
        json!([later["changeNumber"], later["ownBefore"], later["ownAfter"]]),
        json!([2, 2 * PRICE, 4 * PRICE])
    );
    let back = batches
        .changed(&merchant, &back_to_the_default(Some(4 * PRICE)))
        .await;
    assert_eq!(
        json!([back["ownBefore"], back["ownAfter"], back["defaultThen"]]),
        json!([4 * PRICE, null, 3 * PRICE])
    );
    assert_eq!(batches.own_limit(&merchant).await, None);
    assert_eq!(batches.total(CHANGES_KEPT).await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_sent_again_answers_what_was_kept_and_another_content_under_its_key_is_refused() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let merchant = new_member();
    let change = set_to(2 * PRICE, None);
    let changed = batches.changed(&merchant, &change).await;
    batches
        .changed(&merchant, &set_to(3 * PRICE, Some(2 * PRICE)))
        .await;

    assert_eq!(batches.changed(&merchant, &change).await, changed);
    assert_eq!(batches.own_limit(&merchant).await, Some(3 * PRICE));
    assert_eq!(batches.total(CHANGES_KEPT).await, 2);
    let mut others = Vec::new();
    for (field, value) in [
        ("maximum", json!(2 * PRICE + 1)),
        ("expectedMaximum", json!(PRICE)),
        ("staff", json!("lee")),
        ("reasonCode", json!("OTHER")),
        ("reason", json!("Another reason")),
        ("reference", json!("CASE-8")),
    ] {
        let mut other = change.clone();
        other[field] = value;
        others.push((merchant.clone(), other));
    }
    others.push((new_member(), change.clone()));
    let mut to_default = back_to_the_default(None);
    to_default["commandKey"] = change["commandKey"].clone();
    others.push((merchant.clone(), to_default));
    for (merchant, other) in others {
        let answer = batches.change(&merchant, &other).await;
        refused_as(&answer, StatusCode::CONFLICT, "COMMAND_KEY_REUSED");
    }
    assert_eq!(batches.total(CHANGES_KEPT).await, 2);
    assert_eq!(batches.own_limit(&merchant).await, Some(3 * PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_above_a_total_or_above_the_most_of_one_person_is_refused() {
    let batches = Batches::with_one_person_setting(9 * PRICE, 8 * PRICE, PRICE, 5 * PRICE).await;
    let merchant = new_member();
    let above_one_person = "PAYOUT_LIMIT_ABOVE_ONE_PERSON";
    let above_the_total = "PAYOUT_LIMIT_ABOVE_THE_TOTAL";

    let answer = batches
        .change(&merchant, &set_to(5 * PRICE + 1, None))
        .await;
    refused_as(&answer, StatusCode::CONFLICT, above_one_person);
    batches.changed(&merchant, &set_to(5 * PRICE, None)).await;

    batches.one_person_may_set(MANY).await;
    let seen = Some(5 * PRICE);
    let answer = batches
        .change(&merchant, &set_to(8 * PRICE + 1, seen))
        .await;
    refused_as(&answer, StatusCode::CONFLICT, above_the_total);
    batches.changed(&merchant, &set_to(8 * PRICE, seen)).await;
    batches.limits(8 * PRICE, 9 * PRICE, PRICE).await;
    batches.one_person_may_set(MANY).await;
    let seen = Some(8 * PRICE);
    let answer = batches
        .change(&merchant, &set_to(8 * PRICE + 1, seen))
        .await;
    refused_as(&answer, StatusCode::CONFLICT, above_the_total);

    batches.one_person_may_set(0).await;
    for maximum in [1, PRICE, 8 * PRICE - 1] {
        let answer = batches.change(&merchant, &set_to(maximum, seen)).await;
        refused_as(&answer, StatusCode::CONFLICT, above_one_person);
        let answer = batches.change(&new_member(), &set_to(maximum, None)).await;
        refused_as(&answer, StatusCode::CONFLICT, above_one_person);
    }
    assert_eq!(batches.own_limit(&merchant).await, Some(8 * PRICE));
    assert_eq!(batches.total(CHANGES_KEPT).await, 2);
    batches.changed(&merchant, &back_to_the_default(seen)).await;
    assert_eq!(batches.total(ABOVE_A_TOTAL).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_is_not_well_formed_is_refused_and_changes_nothing() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let merchant = new_member();
    let well_formed = set_to(2 * PRICE, None);
    let without = |field: &str| {
        let mut change = well_formed.clone();
        change.as_object_mut().unwrap().remove(field);
        change
    };
    let with = |field: &str, value: Value| {
        let mut change = well_formed.clone();
        change[field] = value;
        change
    };
    let bad_request = StatusCode::BAD_REQUEST;
    for (change, status, error) in [
        (without("maximum"), bad_request, "INVALID_PAYOUT_LIMIT"),
        (
            with("maximum", json!(0)),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with("maximum", json!(-1)),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with("maximum", json!(1.5)),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with("maximum", json!("20000")),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with("toDefault", json!(true)),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with("toDefault", json!("yes")),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with("expectedMaximum", json!("x")),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with("expectedMaximum", json!(-1)),
            bad_request,
            "INVALID_PAYOUT_LIMIT",
        ),
        (without("commandKey"), bad_request, "INVALID_COMMAND_KEY"),
        (
            with("commandKey", json!("a key")),
            bad_request,
            "INVALID_COMMAND_KEY",
        ),
        (without("reason"), bad_request, "REVIEW_REASON_REQUIRED"),
        (
            with("reasonCode", json!("BECAUSE")),
            bad_request,
            "REVIEW_REASON_CODE_UNKNOWN",
        ),
        (without("staff"), StatusCode::FORBIDDEN, "STAFF_NOT_NAMED"),
        (
            with("staff", json!("  ")),
            StatusCode::FORBIDDEN,
            "STAFF_NOT_NAMED",
        ),
    ] {
        let answer = batches.change(&merchant, &change).await;
        assert_eq!(answer.0, status, "{change} {}", answer.1);
        assert_eq!(answer.1["error"], error, "{change} {}", answer.1);
    }
    let answer = batches.change("01", &well_formed).await;
    refused_as(&answer, bad_request, "INVALID_MEMBERSHIP_ID");
    assert_eq!(batches.own_limit(&merchant).await, None);
    assert_eq!(batches.total(CHANGES_KEPT).await, 0);
    let mut alone = back_to_the_default(None);
    alone["toDefault"] = json!(false);
    let answer = batches.change(&merchant, &alone).await;
    refused_as(&answer, bad_request, "INVALID_PAYOUT_LIMIT");
    batches.changed(&merchant, &well_formed).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_is_not_given_its_locks_in_five_seconds_writes_nothing_and_is_sent_again() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let merchant = new_member();
    let change = set_to(2 * PRICE, None);
    for lock in [THE_LOCK_OF_THE_LIMITS, THE_LOCK_OF_THE_MERCHANT] {
        let mut holder = batches.money.owner.begin().await.unwrap();
        let held = if lock == THE_LOCK_OF_THE_LIMITS {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'))")
        } else {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-batch'), hashtext($1))")
                .bind(&merchant)
        };
        held.execute(&mut *holder).await.unwrap();
        let asked = std::time::Instant::now();

        let answer = batches.change(&merchant, &change).await;

        let waited = asked.elapsed();
        refused_as(
            &answer,
            StatusCode::SERVICE_UNAVAILABLE,
            "PAYOUT_LIMIT_NOT_COMMITTED",
        );
        assert!(
            (Duration::from_secs(4)..Duration::from_secs(7)).contains(&waited),
            "{lock} {waited:?}"
        );
        holder.commit().await.unwrap();
        assert_eq!(batches.own_limit(&merchant).await, None);
        assert_eq!(batches.total(CHANGES_KEPT).await, 0);
    }
    batches.changed(&merchant, &change).await;
    assert_eq!(batches.own_limit(&merchant).await, Some(2 * PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_changes_of_one_person_and_of_two_logins_are_listed_the_newest_first() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, 5 * PRICE).await;
    let (merchant, other) = (new_member(), new_member());
    let (mut maker, mut checker) = batches.two_people().await;
    let first = batches.changed(&merchant, &set_to(2 * PRICE, None)).await;
    batches.stop().await;
    let by_two = generated(32);
    let scope = ("MERCHANT", Some(merchant.parse::<i64>().unwrap()));
    request(&mut maker, &by_two, scope, &[9 * PRICE])
        .await
        .unwrap();
    let pending = batches.changes(&format!("?merchantId={merchant}")).await;
    assert_eq!(pending["changes"], json!([first]));
    let receipt = approve(&mut checker, &by_two).await.unwrap();
    let totals = generated(32);
    request(&mut maker, &totals, ("ONE_PERSON", None), &[6 * PRICE])
        .await
        .unwrap();
    approve(&mut checker, &totals).await.unwrap();
    batches.lift().await;
    let of_the_other = batches.changed(&other, &set_to(3 * PRICE, None)).await;
    let back = batches
        .changed(&merchant, &back_to_the_default(Some(9 * PRICE)))
        .await;

    let listed = batches.changes(&format!("?merchantId={merchant}")).await;

    let approved_at: OffsetDateTime = sqlx::query_scalar(
        "SELECT approved_at FROM payout_batch_limit_receipt WHERE request_key = $1",
    )
    .bind(&by_two)
    .fetch_one(batches.money.owner.pool())
    .await
    .unwrap();
    let of_two_logins = json!({
        "by": "TWO_LOGINS", "requestKey": by_two, "version": receipt["version"],
        "merchantId": merchant, "currency": "KRW", "ownBefore": 2 * PRICE, "ownAfter": 9 * PRICE,
        "requestedBy": "maker", "approvedBy": "checker", "reason": "Review exposure",
        "reference": "CASE-1", "changedAt": jaypay_common::instant::text(approved_at),
    });
    assert_eq!(
        listed,
        json!({"changes": [back, of_two_logins, first], "nextBefore": null})
    );
    let of_all = batches.changes("").await;
    assert_eq!(
        of_all["changes"],
        json!([back, of_the_other, of_two_logins, first])
    );
    let newest = batches.changes("?size=3").await;
    assert_eq!(
        newest["changes"],
        json!([back, of_the_other, of_two_logins])
    );
    let older = batches
        .changes(&format!(
            "?size=3&before={}",
            newest["nextBefore"].as_str().unwrap()
        ))
        .await;
    assert_eq!(older, json!({"changes": [first], "nextBefore": null}));
    for refused in [
        "?merchantId=x",
        "?merchantId=1&merchantId=2",
        "?size=0",
        "?before=x",
    ] {
        let path = format!("/ledger/payout-limits/changes{refused}");
        let (status, answer) = batches
            .money
            .send_once(batches.get(&batches.payment, &path))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused} {answer}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_raise_that_waits_for_two_logins_lowering_a_total_is_judged_by_the_total_after() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let another = batches.another_instance().await;
    let merchant = new_member();
    let (mut maker, mut checker) = batches.two_people().await;
    batches.stop().await;
    let lowered = generated(32);
    request(
        &mut maker,
        &lowered,
        ("TOTAL", None),
        &[5 * PRICE, 5 * PRICE],
    )
    .await
    .unwrap();
    let mut approval = checker.begin().await.unwrap();
    approve(&mut approval, &lowered).await.unwrap();
    let approving = backend_pid(&mut approval).await;
    let raise = set_to(8 * PRICE, None);
    let raising = sent(batches.post(&another, &of(&merchant), &raise));
    until_waits_behind(&batches.money, THE_LOCK_OF_THE_LIMITS, approving).await;
    approval.commit().await.unwrap();

    let answer = raising.await.unwrap();

    refused_as(
        &answer,
        StatusCode::CONFLICT,
        "PAYOUT_LIMIT_ABOVE_THE_TOTAL",
    );
    assert_eq!(batches.own_limit(&merchant).await, None);
    assert_eq!(batches.total(ABOVE_A_TOTAL).await, 0);
    assert_eq!(batches.limit_of(&merchant).await["smallerTotal"], 5 * PRICE);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_logins_lowering_a_total_that_wait_for_a_raise_are_refused_by_the_limit_after() {
    let batches = Batches::with_one_person_setting(MANY, MANY, PRICE, MANY).await;
    let another = batches.another_instance().await;
    let merchant = new_member();
    let (mut maker, mut checker) = batches.two_people().await;
    batches.stop().await;
    let lowered = generated(32);
    request(
        &mut maker,
        &lowered,
        ("TOTAL", None),
        &[5 * PRICE, 5 * PRICE],
    )
    .await
    .unwrap();
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::raw_sql(NO_CHANGE_IS_KEPT)
        .execute(&mut *holder)
        .await
        .unwrap();
    let held_by = backend_pid(&mut holder).await;
    let raise = set_to(8 * PRICE, None);
    let raising = sent(batches.post(&another, &of(&merchant), &raise));
    let raiser = until_waits_behind(&batches.money, THE_CHANGE_IS_KEPT, held_by).await;
    let key = lowered.clone();
    let approving = tokio::spawn(async move { approve(&mut checker, &key).await });
    until_waits_behind(&batches.money, "approve_payout_batch_limit", raiser).await;
    holder.commit().await.unwrap();

    let (raised, answer) = raising.await.unwrap();

    assert_eq!(raised, StatusCode::OK, "{answer}");
    assert_eq!(
        refusal(approving.await.unwrap()),
        "A total limit cannot be below the largest batch of a merchant"
    );
    assert_eq!(batches.own_limit(&merchant).await, Some(8 * PRICE));
    assert_eq!(batches.total(ABOVE_A_TOTAL).await, 0);
    assert_eq!(batches.limit_of(&merchant).await["smallerTotal"], MANY);
}

const ROUNDS_AT_RANDOM: usize = 300;
const GRANTED_AT: &str = "SELECT pg_xact_commit_timestamp(xmin) FROM payout_batch_reservation
    WHERE batch_id::text = $1";
const THE_LIMIT_COMMITTED_BEFORE: &str = "SELECT own_after FROM payout_merchant_limit_change
    WHERE merchant_id::text = $1 AND pg_xact_commit_timestamp(xmin) < $2
    ORDER BY pg_xact_commit_timestamp(xmin) DESC LIMIT 1";

#[tokio::test(flavor = "multi_thread")]
async fn changes_and_grants_of_one_merchant_at_random_never_grant_above_the_limit_committed_before()
{
    let postgres =
        Postgres::start_used_before_the_handover_with(&["-c", "track_commit_timestamp=on"]).await;
    let batches = Batches::start_on(postgres).await;
    batches.limits(MANY, MANY, MANY).await;
    batches.one_person_may_set(MANY).await;
    let another = batches.another_instance().await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    let id = batch["batchId"].as_str().unwrap();
    let (below, above) = (PRICE - 1, PRICE);
    batches.changed(&merchant, &set_to(above, None)).await;
    let mut own = above;
    let (mut granted, mut refused) = (0, 0);
    for round in 0..ROUNDS_AT_RANDOM {
        let next = if own == above { below } else { above };
        let change = set_to(next, Some(own));
        let body = batches.dispatch_body(&batch).await;
        let changing = batches.post(&another, &of(&merchant), &change);
        let granting = batches.post(&batches.banking, GRANTS, &body);
        let apart = Duration::from_micros(u64::try_from(round * 37 % 60).unwrap() * 100);
        let (changed, grant) = if round / 2 % 2 == 0 {
            let changed = sent(changing);
            tokio::time::sleep(apart).await;
            (changed, sent(granting))
        } else {
            let grant = sent(granting);
            tokio::time::sleep(apart).await;
            (sent(changing), grant)
        };
        let (changed, grant) = (changed.await.unwrap(), grant.await.unwrap());
        assert_eq!(changed.0, StatusCode::OK, "{round}: {}", changed.1);
        own = next;
        if grant.0 == StatusCode::CONFLICT {
            refused += 1;
            continue;
        }
        assert_eq!(grant.0, StatusCode::OK, "{round}: {}", grant.1);
        granted += 1;
        let granted_at: OffsetDateTime = sqlx::query_scalar(GRANTED_AT)
            .bind(id)
            .fetch_one(batches.money.owner.pool())
            .await
            .unwrap();
        let limit: Option<i64> = sqlx::query_scalar(THE_LIMIT_COMMITTED_BEFORE)
            .bind(&merchant)
            .bind(granted_at)
            .fetch_one(batches.money.owner.pool())
            .await
            .unwrap();
        assert_eq!(
            limit,
            Some(above),
            "round {round} granted {PRICE} under {limit:?}"
        );
        batches
            .money
            .execute(&format!(
                "DELETE FROM payout_batch_reservation WHERE batch_id = '{id}';
                 UPDATE payout_usage SET round_amount = 0, unresolved_amount = 0"
            ))
            .await;
    }
    assert!(
        granted > 0 && refused > 0,
        "{granted} granted, {refused} refused"
    );
    assert_eq!(
        batches.total(CHANGES_KEPT).await,
        i64::try_from(ROUNDS_AT_RANDOM).unwrap() + 1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_grants_seals_approvals_and_reconciliations_at_once_never_deadlock() {
    let batches = Batches::with_one_person_setting(MANY, MANY, 4 * PRICE, MANY).await;
    let another = batches.another_instance().await;
    let (mut maker, mut checker) = batches.two_people().await;
    let merchants = [new_member(), new_member()];
    for merchant in &merchants {
        for _ in 0..4 {
            batches.recorded(merchant, PRICE).await;
        }
    }
    let answered = |status: StatusCode, answer: &Value| {
        assert!(
            [
                StatusCode::OK,
                StatusCode::CONFLICT,
                StatusCode::SERVICE_UNAVAILABLE
            ]
            .contains(&status),
            "{status} {answer}"
        );
    };
    let changing = async |merchant: &str, caller: &Caller| {
        let mut own = None;
        for round in 0..40 {
            let next = 4 * PRICE + round % 2;
            let change = set_to(next, own);
            let (status, answer) = batches
                .money
                .send_once(batches.post(caller, &of(merchant), &change))
                .await;
            answered(status, &answer);
            own = batches.own_limit(merchant).await;
        }
    };
    let sending = async |merchant: &str| {
        let asked = batches.make_body(merchant, ACCOUNT).await;
        for _ in 0..40 {
            let (status, answer) = batches.asked("/ledger/payout-batches", &asked).await;
            answered(status, &answer);
            if answer["decision"] == "MAKING" {
                batches.look(pace(1_000)).await;
            } else if answer["decision"] == "BATCH_OF_THE_DAY" {
                let (status, answer) = batches.dispatch(&answer["batch"]).await;
                answered(status, &answer);
            }
        }
    };
    let approving = async {
        let mut approved = 0;
        for round in 0..10_i64 {
            batches.stop().await;
            for (scope, limits) in [
                (("ONE_PERSON", None), vec![MANY - round]),
                (("TOTAL", None), vec![MANY - round, MANY - round]),
                (
                    ("MERCHANT", Some(merchants[0].parse::<i64>().unwrap())),
                    vec![4 * PRICE + 2],
                ),
            ] {
                let key = generated(32);
                let both = async {
                    request(&mut maker, &key, scope, &limits).await?;
                    approve(&mut checker, &key).await
                };
                approved += i64::from(both.await.is_ok());
            }
            batches.lift().await;
        }
        approved
    };
    let reconciling = async {
        for _ in 0..10 {
            scheduler(&batches).run_slot().await.unwrap();
        }
    };
    let (.., approved, ()) = tokio::join!(
        changing(&merchants[0], &batches.payment),
        changing(&merchants[1], &another),
        sending(&merchants[0]),
        sending(&merchants[1]),
        approving,
        reconciling
    );
    let deadlocks: i64 = sqlx::query_scalar(
        "SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()",
    )
    .fetch_one(batches.money.owner.pool())
    .await
    .unwrap();
    assert_eq!(deadlocks, 0);
    assert!(approved > 0, "no request of two logins was approved");
    assert!(batches.total(CHANGES_KEPT).await > 0);
    assert_eq!(batches.total(ABOVE_A_TOTAL).await, 0);
    let (_, _, unresolved) = batches.usage().await;
    assert_eq!(
        batches
            .total("SELECT coalesce(sum(amount), 0)::bigint FROM payout_batch_reservation")
            .await,
        unresolved
    );
}
