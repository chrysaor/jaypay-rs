use std::time::Duration;

use jaypay_common::jobs;
use serde_json::Value;
use sqlx::{Postgres, Transaction};

use super::{
    ACCOUNT, Batches, OF_THE_ACCOUNT, PRICE, Paid, StatusCode, TRIES, json,
    making::refunded_after_its_payout, names, new_member, posting::pace, sent, sorted,
    until_waits_for, waits_before_it_is_answered,
};
use crate::support::concurrently;

pub(super) const MANY: i64 = 1_000 * PRICE;
const PUT_IN: &str = "INSERT INTO payout_batch_item";
pub(super) const OPEN_DRAFTS: &str =
    "SELECT count(*) FROM payout_batch_draft WHERE sealed_at IS NULL AND emptied_at IS NULL";
pub(super) const HELD_ITEMS: &str =
    "SELECT count(*) FROM payout_batch_item WHERE released_at IS NULL";
pub(super) const BATCHES: &str = "SELECT count(*) FROM payout_batch";

impl Batches {
    pub(super) async fn three_recorded(&self, merchant: &str) -> Vec<Paid> {
        let mut paid = Vec::new();
        for price in [PRICE, 2 * PRICE, 3 * PRICE] {
            paid.push(self.recorded(merchant, price).await);
        }
        paid
    }

    async fn keeps_out(&self, draft: &Value, paid: &Paid) -> Transaction<'static, Postgres> {
        let mut holder = self.money.owner.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO payout_batch_item (batch_id, payment_id, sent)
             VALUES ($1::uuid, $2::bigint, 1)",
        )
        .bind(draft["batchId"].as_str().unwrap())
        .bind(paid.payment_id.parse::<i64>().unwrap())
        .execute(&mut *holder)
        .await
        .unwrap();
        holder
    }

    async fn fills_all_but_the_seal(&self, draft: &Value) {
        let mut holder = self.money.owner.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-batch'), hashtext($1))")
            .bind(draft["merchantId"].as_str().unwrap())
            .execute(&mut *holder)
            .await
            .unwrap();
        self.look(pace(1)).await;
        holder.rollback().await.unwrap();
        let (payments, amount): (i64, i64) = sqlx::query_as(
            "SELECT payments, amount FROM payout_batch_draft WHERE batch_id::text = $1 AND sealed_at IS NULL",
        )
        .bind(draft["batchId"].as_str().unwrap())
        .fetch_one(self.money.database.pool())
        .await
        .unwrap();
        assert_eq!(
            (json!(payments), json!(amount)),
            (draft["ofPayments"].clone(), draft["ofAmount"].clone())
        );
    }

    pub(super) async fn dropped_because(&self, draft: &Value) -> Option<String> {
        sqlx::query_scalar(
            "SELECT dropped_because FROM payout_batch_draft WHERE batch_id::text = $1",
        )
        .bind(draft["batchId"].as_str().unwrap())
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn not_a_batch_yet(&self, draft: &Value) {
        let mut asked = draft.clone();
        asked["amount"] = draft["ofAmount"].clone();
        assert_eq!(self.dispatch(&asked).await.0, StatusCode::CONFLICT);
        let id = draft["batchId"].as_str().unwrap();
        let read = self
            .money
            .client()
            .get(format!(
                "{}/ledger/payout-batches/{id}",
                self.payment.address
            ))
            .headers(self.payment.headers.clone());
        assert_eq!(self.money.send_once(read).await.0, StatusCode::NOT_FOUND);
        assert_eq!(self.total(BATCHES).await, 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_recorded_after_the_target_was_closed_waits_for_the_next_day_whatever_its_number()
{
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let mut paid = Vec::new();
    for _ in 0..3 {
        paid.push(batches.paid(&merchant, PRICE).await);
    }
    paid.sort_by_key(|paid| paid.payment_id.parse::<i64>().unwrap());
    for early in [&paid[2], &paid[0]] {
        assert_eq!(batches.record(early, PRICE, 0).await.0, StatusCode::OK);
    }
    let draft = batches.closed(&merchant).await;
    let holder = batches.keeps_out(&draft, &paid[0]).await;
    batches.look(pace(1)).await;
    holder.rollback().await.unwrap();
    assert_eq!(batches.total(HELD_ITEMS).await, 1);

    assert_eq!(batches.record(&paid[1], PRICE, 0).await.0, StatusCode::OK);
    let batch = batches.made(&merchant).await;

    assert_eq!(batch["batchId"], draft["batchId"]);
    assert_eq!(
        names(batches.items(&batch).await),
        sorted(&[&paid[0], &paid[2]])
    );
    batches.close(&batch, "closed_as = 'MOVED'").await;
    batches.a_day_passes().await;
    let next = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&next).await), sorted(&[&paid[1]]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_that_got_its_order_first_is_committed_before_the_target_is_closed() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    for _ in 0..TRIES {
        if closes_after_the_payout_before_it(&batches).await {
            return;
        }
    }
    panic!("no request to close the target waited for the payout that got its order first");
}

async fn closes_after_the_payout_before_it(batches: &Batches) -> bool {
    let merchant = new_member();
    let first = batches.recorded(&merchant, PRICE).await;
    let late = batches.paid(&merchant, PRICE).await;
    let body = batches.make_body(&merchant, ACCOUNT).await;
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM wallet_change WHERE request_id = $1 FOR UPDATE")
        .bind(&late.debit)
        .execute(&mut *holder)
        .await
        .unwrap();
    let recording = sent(batches.post(
        &batches.payment,
        "/ledger/payout-batches/payouts",
        &late.alone_in_a_request(PRICE, 0),
    ));
    until_waits_for(&batches.money, "FROM wallet_change").await;
    let closing = sent(batches.post(&batches.payment, "/ledger/payout-batches", &body));
    if !waits_before_it_is_answered(&batches.money, "hashtext('payout-batch-order')", &recording)
        .await
    {
        return false;
    }

    holder.rollback().await.unwrap();

    let (recorded, closed) = (recording.await.unwrap(), closing.await.unwrap());
    if [recorded.0, closed.0].contains(&StatusCode::SERVICE_UNAVAILABLE) {
        return false;
    }
    assert_eq!(recorded.0, StatusCode::OK, "{}", recorded.1);
    assert_eq!(closed.1["draft"]["ofPayments"], 2, "{}", closed.1);
    let batch = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&batch).await), sorted(&[&first, &late]));
    true
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_is_due_by_the_clock_the_job_reads() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let yesterday = batches.today().await.previous_day().unwrap();
    batches
        .clock
        .shows(yesterday, time::macros::time!(12:00))
        .await;
    let merchant = new_member();
    batches.three_recorded(&merchant).await;
    let draft = batches.closed(&merchant).await;

    let due: bool = sqlx::query_scalar(
        "SELECT queued_at <= clock_timestamp() AND served_at <= clock_timestamp()
         FROM payout_batch_draft WHERE batch_id::text = $1",
    )
    .bind(draft["batchId"].as_str().unwrap())
    .fetch_one(batches.money.database.pool())
    .await
    .unwrap();
    assert!(due, "{draft}");
    assert!(batches.look(pace(3)).await);
    assert_eq!(batches.total(BATCHES).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_is_no_batch_until_all_of_it_is_in_and_the_request_reads_how_far_it_is() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let paid = batches.three_recorded(&merchant).await;
    let draft = batches.closed(&merchant).await;
    assert_eq!(
        json!([
            draft["merchantId"],
            draft["payoutDay"],
            draft["state"],
            draft["payments"],
            draft["amount"],
            draft["ofPayments"],
            draft["ofAmount"],
            draft["droppedBecause"]
        ]),
        json!([
            merchant,
            batches.today().await.to_string(),
            "FILLING",
            0,
            0,
            3,
            6 * PRICE,
            null
        ])
    );
    batches.not_a_batch_yet(&draft).await;

    let holder = batches.keeps_out(&draft, &paid[2]).await;
    assert!(batches.look(pace(1)).await);
    holder.rollback().await.unwrap();

    let part = batches.closed(&merchant).await;
    assert_eq!(
        json!([part["batchId"], part["payments"], part["amount"]]),
        json!([draft["batchId"], 2, 3 * PRICE])
    );
    assert_eq!(batches.ready(&merchant, PRICE).await["draft"], part);
    batches.not_a_batch_yet(&draft).await;

    batches.fills_all_but_the_seal(&draft).await;
    batches.not_a_batch_yet(&draft).await;

    let batch = batches.made(&merchant).await;
    assert_eq!(batch["batchId"], draft["batchId"]);
    assert_eq!(batch["amount"], 6 * PRICE);
    assert_eq!(
        names(batches.items(&batch).await),
        sorted(&paid.iter().collect::<Vec<_>>())
    );
    batches.granted(&batch).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_whose_instance_ended_or_lost_its_lease_goes_on_and_holds_each_payout_once() {
    for lost_its_lease in [false, true] {
        let batches = Batches::with_limits(MANY, MANY, MANY).await;
        let merchant = new_member();
        let paid = batches.three_recorded(&merchant).await;
        let draft = batches.closed(&merchant).await;
        let holder = batches.keeps_out(&draft, &paid[1]).await;
        let posting = batches.posting(pace(1));
        let pool = batches.money.database.pool().clone();
        let looking = tokio::spawn(async move { jobs::look(&pool, &posting).await.map(|_| ()) });
        let pid = until_waits_for(&batches.money, PUT_IN).await;
        if lost_its_lease {
            batches
                .money
                .execute(
                    "UPDATE scheduled_job_run SET lease_id = gen_random_uuid() WHERE ended_at IS NULL",
                )
                .await;
        } else {
            sqlx::query("SELECT pg_terminate_backend($1)")
                .bind(pid)
                .execute(batches.money.owner.pool())
                .await
                .unwrap();
        }
        holder.rollback().await.unwrap();
        looking.await.unwrap().unwrap();
        assert_eq!(batches.total(HELD_ITEMS).await, 1, "{lost_its_lease}");
        assert_eq!(batches.closed(&merchant).await["payments"], 1);
        batches
            .money
            .execute(
                "UPDATE scheduled_job_run SET leased_until = clock_timestamp() WHERE ended_at IS NULL",
            )
            .await;

        let batch = batches.made(&merchant).await;

        assert_eq!(batch["batchId"], draft["batchId"]);
        assert_eq!(
            names(batches.items(&batch).await),
            sorted(&paid.iter().collect::<Vec<_>>())
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_that_look_at_once_seal_one_batch_with_each_payout_once() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchants = [new_member(), new_member()];
    for merchant in &merchants {
        batches.three_recorded(merchant).await;
        batches.closed(merchant).await;
    }

    let looks = concurrently(6, || {
        let (pool, posting) = (
            batches.money.database.pool().clone(),
            batches.posting(pace(1)),
        );
        async move {
            for _ in 0..5 {
                jobs::look(&pool, &posting).await?;
            }
            Ok::<_, sqlx::Error>(())
        }
    })
    .await;
    assert!(looks.iter().all(Result::is_ok), "{looks:?}");
    batches.post_the_payments().await;

    assert_eq!(batches.total(BATCHES).await, 2);
    assert_eq!(batches.total(HELD_ITEMS).await, 6);
    assert_eq!(batches.total(OPEN_DRAFTS).await, 0);
    assert_eq!(
        batches
            .total("SELECT sum(done)::bigint FROM scheduled_job_run")
            .await,
        6
    );
}

struct Change {
    reason: &'static str,
    asked_then: Value,
    happens: &'static str,
    is_undone: &'static str,
}

fn waits(reason: &str) -> Value {
    json!(["WAITS", reason])
}

fn changes() -> Vec<Change> {
    vec![
        Change {
            reason: "BLOCKED",
            asked_then: json!(["BLOCKED", null]),
            happens: "INSERT INTO payout_block (scope, cause, opened_incarnation, opened_at, opened_revision,
                          last_observed_incarnation, last_observed_revision)
                      SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision
                      FROM payout_control",
            is_undone: "UPDATE payout_block SET closed_at = now(), closed_revision = opened_revision + 1,
                            closed_incarnation = opened_incarnation WHERE closed_at IS NULL;
                        UPDATE payout_control SET revision = revision + 1",
        },
        Change {
            reason: "LIMIT_NOT_APPROVED",
            asked_then: waits("LIMIT_NOT_APPROVED"),
            happens: "UPDATE payout_merchant_limit SET maximum = 0",
            is_undone: "UPDATE payout_merchant_limit SET maximum = 10000000",
        },
        Change {
            reason: "OVER_THE_MAXIMUM",
            asked_then: waits("OVER_THE_MAXIMUM"),
            happens: "UPDATE payout_merchant_limit SET maximum = 59999",
            is_undone: "UPDATE payout_merchant_limit SET maximum = 10000000",
        },
        Change {
            reason: "DAY_PASSED",
            asked_then: json!(["MAKING", null]),
            happens: "UPDATE payout_batch_draft SET payout_day = payout_day - 1,
                          day_ends_at = day_ends_at - interval '1 day'",
            is_undone: "SELECT 1",
        },
        Change {
            reason: "OF_ANOTHER_INCARNATION",
            asked_then: waits("OF_ANOTHER_INCARNATION"),
            happens: "WITH restored AS (
                          UPDATE payout_control SET incarnation = gen_random_uuid() RETURNING incarnation)
                      UPDATE ledger_reconciliation_run SET observed_incarnation = restored.incarnation
                      FROM restored WHERE observed_incarnation IS NOT NULL",
            is_undone: "UPDATE payout_obligation SET control_incarnation = incarnation FROM payout_control",
        },
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_is_judged_again_before_it_is_sealed_and_a_dropped_one_leaves_nothing_behind() {
    for change in changes() {
        let reason = change.reason;
        let batches = Batches::with_limits(MANY, MANY, MANY).await;
        let merchant = new_member();
        let paid = batches.three_recorded(&merchant).await;
        let draft = batches.closed(&merchant).await;
        batches.fills_all_but_the_seal(&draft).await;

        batches.money.execute(change.happens).await;
        batches.post_the_payments().await;

        assert_eq!(
            batches.dropped_because(&draft).await.as_deref(),
            Some(reason)
        );
        assert_eq!(batches.total(BATCHES).await, 0, "{reason}");
        assert_eq!(batches.total(HELD_ITEMS).await, 0, "{reason}");
        assert_eq!(batches.total(OPEN_DRAFTS).await, 0, "{reason}");
        let answer = batches.make(&merchant, ACCOUNT).await;
        assert_eq!(
            json!([answer["decision"], answer["reason"]]),
            change.asked_then,
            "{reason}: {answer}"
        );
        if change.asked_then[0] == "WAITS" {
            let kept: i64 = batches
                .total("SELECT amount FROM payout_batch_wait WHERE since < now()")
                .await;
            assert_eq!(kept, 6 * PRICE, "{reason}");
            assert_eq!(batches.total(OPEN_DRAFTS).await, 0, "{reason}");
        }

        batches.money.execute(change.is_undone).await;
        let batch = batches.made(&merchant).await;
        assert_ne!(batch["batchId"], draft["batchId"]);
        assert_eq!(
            names(batches.items(&batch).await),
            sorted(&paid.iter().collect::<Vec<_>>()),
            "{reason}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn refunds_while_a_draft_fills_drop_it_until_later_sales_cover_what_the_merchant_owes() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let (moved, last) = batches.granted_batch(&merchant, &[PRICE]).await;
    assert_eq!(batches.tell(&last, "MOVEMENT", 71).await, StatusCode::OK);
    batches.post_the_payments().await;
    batches.a_day_passes().await;
    let mut paid = batches.three_recorded(&merchant).await;
    let draft = batches.closed(&merchant).await;
    batches.fills_all_but_the_seal(&draft).await;

    for (refunded, price) in moved
        .iter()
        .chain(&paid)
        .zip([PRICE, PRICE, 2 * PRICE, 3 * PRICE])
    {
        refunded_after_its_payout(&batches, &merchant, refunded, price).await;
    }
    batches.post_the_payments().await;

    assert_eq!(
        batches.dropped_because(&draft).await.as_deref(),
        Some("OWES_MORE")
    );
    assert_eq!(batches.total(BATCHES).await, 1);
    let waits = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(
        json!([waits["reason"], waits["amount"]]),
        json!(["OWES_MORE", 6 * PRICE])
    );
    paid.push(batches.recorded(&merchant, PRICE).await);
    let batch = batches.made(&merchant).await;
    assert_eq!(batch["amount"], 7 * PRICE);
    assert_eq!(
        names(batches.items(&batch).await),
        sorted(&paid.iter().collect::<Vec<_>>())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_bank_tells_about_the_last_batch_drops_the_draft_of_the_next_one() {
    for (kind, reason) in [
        ("HOLD", "HELD_BY_EVIDENCE"),
        ("RETURN", "LAST_BATCH_UNFINISHED"),
    ] {
        let batches = Batches::with_limits(MANY, MANY, MANY).await;
        let merchant = new_member();
        let (_, last) = batches.granted_batch(&merchant, &[PRICE]).await;
        assert_eq!(batches.tell(&last, "MOVEMENT", 71).await, StatusCode::OK);
        batches.post_the_payments().await;
        batches.a_day_passes().await;
        batches.three_recorded(&merchant).await;
        let draft = batches.closed(&merchant).await;
        batches.fills_all_but_the_seal(&draft).await;

        assert_eq!(batches.tell(&last, kind, 71).await, StatusCode::OK);
        let put_first = "UPDATE payout_batch_draft SET served_at = served_at - interval '1 day'";
        batches.money.execute(put_first).await;
        batches.post_the_payments().await;

        assert_eq!(
            batches.dropped_because(&draft).await.as_deref(),
            Some(reason)
        );
        assert_eq!(batches.total(BATCHES).await, 1);
        let (held_items, waits_for) = if kind == "RETURN" {
            (0, "RETURN_NOT_ON_THE_STATEMENT")
        } else {
            (1, reason)
        };
        assert_eq!(batches.total(HELD_ITEMS).await, held_items);
        assert_eq!(batches.make(&merchant, ACCOUNT).await["reason"], waits_for);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_registered_while_a_draft_fills_is_the_one_the_batch_leaves_to() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let refused = batches.made(&merchant).await;
    batches.granted(&refused).await;
    batches.close(&refused, OF_THE_ACCOUNT).await;
    batches.a_day_passes().await;
    let answer = batches.make(&merchant, super::ANOTHER_ACCOUNT).await;
    assert_eq!(answer["decision"], "MAKING", "{answer}");

    let again = batches.make(&merchant, 43).await;
    assert_eq!(again, answer);
    batches.post_the_payments().await;

    let sealed = batches.make(&merchant, 43).await;
    assert_eq!(sealed["decision"], "BATCH_OF_THE_DAY", "{sealed}");
    let mut body = batches.dispatch_body(&sealed["batch"]).await;
    body["accountId"] = json!("43");
    assert_eq!(batches.dispatched(&body).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_draft_is_emptied_in_parts_and_nothing_is_closed_until_it_is_empty() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let paid = batches.three_recorded(&merchant).await;
    let draft = batches.closed(&merchant).await;
    batches.fills_all_but_the_seal(&draft).await;
    batches.stop().await;
    let ids = sorted(&paid.iter().collect::<Vec<_>>());
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_batch_item WHERE payment_id = $1 FOR UPDATE")
        .bind(ids[1].parse::<i64>().unwrap())
        .execute(&mut *holder)
        .await
        .unwrap();

    assert!(batches.look(pace(1)).await);

    holder.rollback().await.unwrap();
    batches.lift().await;
    assert_eq!(batches.total(HELD_ITEMS).await, 2);
    let answer = batches.closed(&merchant).await;
    assert_eq!(
        json!([answer["batchId"], answer["state"], answer["droppedBecause"]]),
        json!([draft["batchId"], "EMPTYING", "BLOCKED"])
    );
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_draft")
            .await,
        1
    );

    batches.post_the_payments().await;
    assert_eq!(batches.total(HELD_ITEMS).await, 0);
    let batch = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&batch).await), ids);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_that_differs_from_what_was_recorded_stops_its_draft_for_a_person_and_no_other() {
    for (spoil, because) in [
        (
            "DELETE FROM ledger_command WHERE scope = 'PAYOUT' AND business_id = '{id}'",
            "PAYMENT_DIFFERS",
        ),
        (
            "UPDATE ledger_command SET fingerprint = 'another' WHERE scope = 'PAYOUT' AND business_id = '{id}'",
            "PAYMENT_DIFFERS",
        ),
        (
            "UPDATE payout_obligation SET owed = owed + 1, sent = sent + 1 WHERE payment_id = {id}",
            "PAYMENT_DIFFERS",
        ),
        (
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('confirmed:payout:{id}', now())",
            "PAYMENT_DIFFERS",
        ),
        (
            "UPDATE payout_obligation SET for_batch = false, batch_order = NULL WHERE payment_id = {id}",
            "TOTAL_DIFFERS",
        ),
    ] {
        let batches = Batches::with_limits(MANY, MANY, MANY).await;
        let (merchant, other) = (new_member(), new_member());
        let paid = batches.three_recorded(&merchant).await;
        batches.recorded(&other, PRICE).await;
        let draft = batches.closed(&merchant).await;
        let beside = batches.closed(&other).await;
        batches
            .money
            .execute(&spoil.replace("{id}", &paid[1].payment_id))
            .await;

        batches.post_the_payments().await;

        let stopped: (String, Option<i64>) = sqlx::query_as(
            "SELECT stopped_because, stopped_at_payment FROM payout_batch_draft WHERE batch_id::text = $1",
        )
        .bind(draft["batchId"].as_str().unwrap())
        .fetch_one(batches.money.database.pool())
        .await
        .unwrap();
        let at = (because == "PAYMENT_DIFFERS").then(|| paid[1].payment_id.parse().unwrap());
        assert_eq!(stopped, (because.to_owned(), at), "{spoil}");
        let first = batches.make(&merchant, ACCOUNT).await;
        assert_eq!(first["reason"], "DRAFT_STOPPED", "{first}");
        assert_eq!(first["amount"], 6 * PRICE);
        assert_eq!(batches.make(&merchant, ACCOUNT).await, first);
        assert!(!batches.look(pace(1)).await);
        let (stopped, sealed): (bool, bool) = sqlx::query_as(
            "SELECT stopped_at IS NOT NULL, sealed_at IS NOT NULL FROM payout_batch_draft WHERE batch_id::text = $1",
        )
        .bind(beside["batchId"].as_str().unwrap())
        .fetch_one(batches.money.database.pool())
        .await
        .unwrap();
        let dropped = batches.dropped_because(&beside).await;
        assert!(!stopped && (sealed || dropped.as_deref() == Some("BLOCKED")));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_draft_is_sealed_before_a_large_one_that_was_there_first() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (large, small) = (new_member(), new_member());
    for _ in 0..6 {
        batches.recorded(&large, PRICE).await;
    }
    batches.recorded(&small, PRICE).await;
    batches.closed(&large).await;
    batches.closed(&small).await;

    assert!(batches.look(pace(1)).await);

    let order: Vec<i64> =
        sqlx::query_scalar("SELECT merchant_id FROM payout_batch ORDER BY made_at")
            .fetch_all(batches.money.database.pool())
            .await
            .unwrap();
    assert_eq!(
        order,
        [&small, &large].map(|merchant| merchant.parse::<i64>().unwrap())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_and_the_payments_of_another_batch_take_turns() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (_, moved) = batches.granted_batch(&new_member(), &[PRICE; 6]).await;
    assert_eq!(batches.tell(&moved, "MOVEMENT", 71).await, StatusCode::OK);
    let merchant = new_member();
    batches.three_recorded(&merchant).await;
    batches.closed(&merchant).await;

    assert!(batches.look(pace(1)).await);

    let sealed_first: bool = sqlx::query_scalar(
        "SELECT (SELECT made_at FROM payout_batch WHERE merchant_id::text = $1)
             < (SELECT done_at FROM payout_batch_work)",
    )
    .bind(&merchant)
    .fetch_one(batches.money.database.pool())
    .await
    .unwrap();
    assert!(sealed_first);
    assert_eq!(batches.confirmed().await, 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_job_keeps_the_draft_open_and_the_request_says_so_until_it_is_resumed() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.three_recorded(&merchant).await;
    let draft = batches.closed(&merchant).await;
    let until: time::OffsetDateTime =
        sqlx::query_scalar("SELECT clock_timestamp() + interval '1 hour'")
            .fetch_one(batches.money.database.pool())
            .await
            .unwrap();
    let (status, asked) = batches
        .job_asked(
            "pause",
            json!({
                "requestKey": "pause-1", "reasonCode": "OTHER", "reason": "a look at the drafts",
                "until": jaypay_common::instant::text(until),
            }),
        )
        .await;
    assert!(status.is_success(), "{status} {asked}");

    assert!(!batches.look(pace(1)).await);
    assert_eq!(batches.closed(&merchant).await, draft);

    let (status, asked) = batches
        .job_asked(
            "resume",
            json!({"requestKey": "resume-1", "reasonCode": "OTHER", "reason": "they are fine"}),
        )
        .await;
    assert!(status.is_success(), "{status} {asked}");
    assert_eq!(batches.made(&merchant).await["batchId"], draft["batchId"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn readiness_counts_the_payments_to_come_with_the_ones_recorded() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;

    let most = batches.ready_for(&merchant, 9_999, PRICE).await;
    let over = batches.ready_for(&merchant, 10_000, PRICE).await;

    assert_eq!(most["decision"], "READY", "{most}");
    assert_eq!(over["reason"], "TOO_MANY_PAYMENTS", "{over}");
    let mut body = batches.make_body(&merchant, ACCOUNT).await;
    for (payments, amount) in [(0, PRICE), (1, 0), (-1, PRICE), (1, -1)] {
        body["payments"] = json!(payments);
        body["amount"] = json!(amount);
        let (status, _) = batches
            .asked("/ledger/payout-batches/readiness", &body)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payments} {amount}");
    }
    body.as_object_mut().unwrap().remove("payments");
    let (status, _) = batches
        .asked("/ledger/payout-batches/readiness", &body)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seal_waits_for_a_stop_that_is_being_made_and_then_drops_the_draft() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.three_recorded(&merchant).await;
    let draft = batches.closed(&merchant).await;
    batches.fills_all_but_the_seal(&draft).await;
    let mut stop = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout_control'))")
        .execute(&mut *stop)
        .await
        .unwrap();
    let posting = batches.posting(pace(1_000));
    let pool = batches.money.database.pool().clone();
    let looking = tokio::spawn(async move { jobs::look(&pool, &posting).await.map(|_| ()) });
    until_waits_for(&batches.money, "hashtext('payout_control')").await;
    sqlx::raw_sql(
        "INSERT INTO payout_block (scope, cause, opened_incarnation, opened_at, opened_revision,
             last_observed_incarnation, last_observed_revision)
         SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision FROM payout_control;
         UPDATE payout_control SET revision = revision + 1",
    )
    .execute(&mut *stop)
    .await
    .unwrap();
    stop.commit().await.unwrap();

    tokio::time::timeout(Duration::from_secs(10), looking)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    batches.post_the_payments().await;

    assert_eq!(
        batches.dropped_because(&draft).await.as_deref(),
        Some("BLOCKED")
    );
    assert_eq!(batches.total(BATCHES).await, 0);
}
