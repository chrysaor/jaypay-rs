use super::{
    ACCOUNT, ANOTHER_ACCOUNT, Batches, NOT_OF_THE_ACCOUNT, OF_THE_ACCOUNT, PRICE, Paid, StatusCode,
    closing, json, names, new_member, sorted, until_waits_for,
};
use crate::support::{business_zone, concurrently, serve};
use money_service::ledger::{Command, FINGERPRINT_VERSION, Operation};
use sqlx::Connection;

const MANY: i64 = 1_000 * PRICE;

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_asked_at_once_make_one_batch_of_every_recorded_payout() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let peer = super::Caller::of(&batches.money, "payment-service").await;
    let merchant = new_member();
    let mut paid = Vec::new();
    for price in [PRICE, 2 * PRICE, 3 * PRICE] {
        paid.push(batches.recorded(&merchant, price).await);
    }
    let body = batches.make_body(&merchant, ACCOUNT).await;
    let turn = std::sync::atomic::AtomicUsize::new(0);
    let answers = concurrently(8, || {
        let turn = turn.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let caller = if turn.is_multiple_of(2) {
            &batches.payment
        } else {
            &peer
        };
        let request = batches.post(caller, "/ledger/payout-batches", &body);
        async move {
            let answer = request.send().await.unwrap();
            assert_eq!(answer.status(), StatusCode::OK);
            serde_json::from_str::<super::Value>(&answer.text().await.unwrap()).unwrap()
        }
    })
    .await;
    let made = answers
        .iter()
        .filter(|answer| answer["decision"] == "MAKING")
        .count();
    assert_eq!(made, 8, "{answers:?}");
    assert!(
        answers.iter().all(|answer| answer == &answers[0]),
        "{answers:?}"
    );
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_draft")
            .await,
        1
    );
    let batch = &batches.made(&merchant).await;
    assert_eq!(batch["amount"], 6 * PRICE);
    assert_eq!(batch["payments"], 3);
    assert_eq!(batch["state"], "OPEN");
    let id: uuid::Uuid = batch["batchId"].as_str().unwrap().parse().unwrap();
    assert_eq!(id.get_version_num(), 7);
    assert_eq!(
        names(batches.items(batch).await),
        sorted(&paid.iter().collect::<Vec<_>>())
    );
    assert_eq!(batches.total("SELECT count(*) FROM payout_batch").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_request_reads_the_same_batch_under_a_stop_and_after_it_was_closed() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let first = batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    let late = batches.recorded(&merchant, PRICE).await;
    batches.stop().await;
    let again = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(again["decision"], "BATCH_OF_THE_DAY", "{again}");
    assert_eq!(again["batch"], batch);
    assert_eq!(names(batches.items(&batch).await), sorted(&[&first]));
    batches.close(&batch, "closed_as = 'MOVED'").await;
    let closed = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(closed["batch"]["batchId"], batch["batchId"]);
    assert_eq!(closed["batch"]["state"], "MOVED");
    batches.lift().await;
    batches.a_day_passes().await;
    let next = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&next).await), sorted(&[&late]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_batch_keeps_the_next_day_from_making_another() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    batches.recorded(&merchant, PRICE).await;
    batches.a_day_passes().await;
    for answer in [
        batches.make(&merchant, ACCOUNT).await,
        batches.ready(&merchant, PRICE).await,
    ] {
        assert_eq!(answer["decision"], "OPEN_BATCH", "{answer}");
        assert_eq!(answer["batch"]["batchId"], batch["batchId"]);
    }
    assert_eq!(batches.total("SELECT count(*) FROM payout_batch").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_asked_for_while_the_last_one_closes_waits_and_takes_what_it_released() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let first = batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    let late = batches.recorded(&merchant, 2 * PRICE).await;
    batches.a_day_passes().await;
    let mut closer = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-batch'), hashtext($1))")
        .bind(&merchant)
        .execute(&mut *closer)
        .await
        .unwrap();
    let body = batches.make_body(&merchant, ACCOUNT).await;
    let request = batches.post(&batches.payment, "/ledger/payout-batches", &body);
    let asked = tokio::spawn(async move { request.send().await.unwrap().text().await.unwrap() });
    until_waits_for(&batches.money, "hashtext('payout-batch')").await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(closing(&batch, NOT_OF_THE_ACCOUNT)))
        .execute(&mut *closer)
        .await
        .unwrap();
    closer.commit().await.unwrap();
    let answer: super::Value = serde_json::from_str(&asked.await.unwrap()).unwrap();
    assert_eq!(answer["decision"], "MAKING", "{answer}");
    assert_eq!(answer["draft"]["ofAmount"], 3 * PRICE);
    let next = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&next).await), sorted(&[&first, &late]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_batch_is_never_taken_again() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    batches.close(&batch, "closed_as = 'MOVED'").await;
    batches.a_day_passes().await;
    let answer = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(answer, json!({"decision": "NOTHING_TO_SEND"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_account_is_not_used_again_and_a_new_one_carries_everything() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let first = batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    batches.granted(&batch).await;
    batches.close(&batch, OF_THE_ACCOUNT).await;
    batches.a_day_passes().await;
    let late = batches.recorded(&merchant, PRICE).await;
    let waits = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(waits["decision"], "WAITS", "{waits}");
    assert_eq!(waits["reason"], "NEW_ACCOUNT_NEEDED");
    assert_eq!(waits["amount"], 2 * PRICE);
    let ready = batches.ready(&merchant, PRICE).await;
    assert_eq!(ready["reason"], "NEW_ACCOUNT_NEEDED", "{ready}");
    assert_eq!(ready["since"], waits["since"]);
    let made = batches.made_to(&merchant, ANOTHER_ACCOUNT).await;
    assert_eq!(names(batches.items(&made).await), sorted(&[&first, &late]));
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_wait")
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_above_the_maximum_waits_whole_with_its_reason_and_start_until_the_limit_is_raised()
{
    let batches = Batches::with_limits(MANY, MANY, PRICE).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    batches.recorded(&merchant, PRICE).await;
    let first = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(first["decision"], "WAITS", "{first}");
    assert_eq!(first["reason"], "OVER_THE_MAXIMUM");
    assert_eq!(first["amount"], 2 * PRICE);
    batches.recorded(&merchant, PRICE).await;
    let second = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(second["reason"], "OVER_THE_MAXIMUM");
    assert_eq!(second["since"], first["since"]);
    assert_eq!(second["amount"], 3 * PRICE);
    let kept: (String, i64, bool) = sqlx::query_as(
        "SELECT reason, amount, since < now() FROM payout_batch_wait WHERE merchant_id::text = $1",
    )
    .bind(&merchant)
    .fetch_one(batches.money.database.pool())
    .await
    .unwrap();
    assert_eq!(kept, ("OVER_THE_MAXIMUM".to_owned(), 3 * PRICE, true));
    assert_eq!(batches.total("SELECT count(*) FROM payout_batch").await, 0);

    batches
        .money
        .execute("DELETE FROM payout_merchant_limit")
        .await;
    let changed = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(changed["reason"], "LIMIT_NOT_APPROVED", "{changed}");
    assert_ne!(changed["since"], first["since"]);

    batches.limits(MANY, MANY, 3 * PRICE).await;
    let batch = batches.made(&merchant).await;
    assert_eq!(batch["amount"], 3 * PRICE);
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_wait")
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_with_its_own_maximum_uses_it_and_every_other_one_the_default() {
    let batches = Batches::with_limits(MANY, MANY, PRICE).await;
    let (own, lower, other) = (new_member(), new_member(), new_member());
    batches
        .money
        .execute(&format!(
            "INSERT INTO payout_merchant_limit VALUES ('KRW', {own}, {}), ('KRW', {lower}, {})",
            2 * PRICE,
            PRICE - 1
        ))
        .await;
    for (merchant, coming, decision) in [
        (&own, 2 * PRICE, "READY"),
        (&own, 2 * PRICE + 1, "WAITS"),
        (&lower, PRICE - 1, "READY"),
        (&lower, PRICE, "WAITS"),
        (&other, PRICE, "READY"),
        (&other, PRICE + 1, "WAITS"),
    ] {
        let answer = batches.ready(merchant, coming).await;
        assert_eq!(answer["decision"], decision, "{merchant} {coming} {answer}");
        assert_eq!(answer["amount"], coming);
    }
}

pub(super) async fn refunded_after_its_payout(
    batches: &Batches,
    merchant: &str,
    paid: &Paid,
    amount: i64,
) {
    refunded(batches, merchant, paid, amount, true).await;
}

pub(super) async fn refunded(
    batches: &Batches,
    merchant: &str,
    paid: &Paid,
    amount: i64,
    after_payout: bool,
) {
    let (status, answer) = batches
        .money
        .post_json(
            "/ledger/refund-decisions",
            &json!({
                "paymentId": paid.payment_id, "refundId": new_member(),
                "debitRequestId": paid.debit, "payerId": paid.payer,
                "merchantId": merchant, "amount": amount, "fee": 0, "afterPayout": after_payout
            })
            .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn owes(batches: &Batches, merchant: &str, amount: i64) {
    let paid = batches.recorded(merchant, amount).await;
    refunded_after_its_payout(batches, merchant, &paid, amount).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_that_owes_more_than_the_batch_waits_and_a_day_offset_in_full_sends_nothing() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    owes(&batches, &merchant, PRICE).await;
    let moved = batches.made(&merchant).await;
    batches.close(&moved, "closed_as = 'MOVED'").await;
    batches.a_day_passes().await;
    batches.recorded(&merchant, PRICE / 2).await;
    let waits = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(waits["reason"], "OWES_MORE", "{waits}");
    assert_eq!(waits["amount"], PRICE / 2);
    let short = batches.ready(&merchant, PRICE / 4).await;
    assert_eq!(short["reason"], "OWES_MORE", "{short}");

    let covered = new_member();
    owes(&batches, &covered, PRICE).await;
    let moved = batches.made(&covered).await;
    batches.close(&moved, "closed_as = 'MOVED'").await;
    batches.a_day_passes().await;
    let ready = batches.ready(&covered, PRICE).await;
    assert_eq!(ready, json!({"decision": "READY", "amount": 0}));
    let paid = batches.paid(&covered, PRICE).await;
    let (status, offset) = batches.record(&paid, PRICE, PRICE).await;
    assert_eq!(status, StatusCode::OK, "{offset}");
    assert_eq!(offset["sent"], 0);
    let nothing = batches.make(&covered, ACCOUNT).await;
    assert_eq!(nothing, json!({"decision": "NOTHING_TO_SEND"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_of_inputs_alone_says_which_payout_is_for_a_batch_whatever_its_old_columns_say() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let alone = batches.paid(&merchant, PRICE).await;
    batches
        .money
        .payout_recorded_as_0_22_0_did(&alone.body(PRICE, 0))
        .await;
    let batched = batches.recorded(&merchant, PRICE).await;
    assert_eq!(
        batches
            .total(
                "SELECT count(*) FROM payout_obligation WHERE for_batch OR batch_order IS NOT NULL"
            )
            .await,
        0
    );
    batches
        .money
        .execute(&format!(
            "UPDATE payout_obligation SET for_batch = true, batch_order = 7 WHERE payment_id = {}",
            alone.payment_id
        ))
        .await;

    let (_, answer) = batches.record(&alone, PRICE, 0).await;
    assert_eq!(answer["error"], "PAYOUT_RECORDED_OTHERWISE");
    let listed: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT payment_id::text, merchant_id::text, batch_order > 0 FROM payout_batch_input",
    )
    .fetch_all(batches.money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        listed,
        [(batched.payment_id.clone(), merchant.clone(), true)]
    );
    let batch = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&batch).await), sorted(&[&batched]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_is_marked_once_and_one_recorded_as_0_22_0_did_is_not_taken_for_a_batch() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let alone = batches.paid(&merchant, PRICE).await;
    batches
        .money
        .payout_recorded_as_0_22_0_did(&alone.body(PRICE, 0))
        .await;
    let (status, answer) = batches.record(&alone, PRICE, 0).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["error"], "PAYOUT_RECORDED_OTHERWISE");
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_input")
            .await,
        0
    );

    let batched = batches.recorded(&merchant, PRICE).await;
    let (status, answer) = batches.record(&batched, PRICE, 0).await;
    assert_eq!(
        (status, &answer["recorded"]),
        (StatusCode::OK, &json!("BEFORE"))
    );
    let batch = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&batch).await), sorted(&[&batched]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_makes_no_batch_and_leaves_no_reason_of_its_own() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    batches.stop().await;
    for answer in [
        batches.make(&merchant, ACCOUNT).await,
        batches.ready(&merchant, PRICE).await,
    ] {
        assert_eq!(answer, json!({"decision": "BLOCKED"}));
    }
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_wait")
            .await,
        0
    );
    batches.lift().await;
    batches.made(&merchant).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn readiness_names_the_wait_that_no_reading_ends_while_the_evidence_is_too_old_and_the_gates_stay_shut()
 {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let others = new_member();
    batches.recorded(&merchant, PRICE).await;
    let sealed = batches.made(&merchant).await;
    let waiting = new_member();
    batches.recorded(&waiting, PRICE).await;
    batches.limits(MANY, MANY, PRICE - 1).await;
    assert_eq!(
        batches.ready(&waiting, 0).await["reason"],
        "OVER_THE_MAXIMUM"
    );
    let waits = async || {
        batches
            .total("SELECT count(*) FROM payout_batch_wait")
            .await
    };
    assert_eq!(waits().await, 1);
    batches
        .money
        .execute(
            "UPDATE ledger_reconciliation_run SET started_at = started_at - interval '301 seconds', \
                 deadline_at = deadline_at - interval '301 seconds', \
                 read_at = read_at - interval '301 seconds', ended_at = ended_at - interval '301 seconds'; \
             UPDATE payout_control SET evidence_max_age_seconds = 300",
        )
        .await;
    let blocked = json!({"decision": "BLOCKED"});

    let told = batches.ready(&waiting, 0).await;
    assert_eq!(told["decision"], "WAITS", "{told}");
    assert_eq!(told["reason"], "OVER_THE_MAXIMUM", "{told}");
    assert_eq!(
        batches.ready(&others, 0).await,
        json!({"decision": "NOTHING_TO_SEND"})
    );
    assert_eq!(batches.make(&waiting, ACCOUNT).await, blocked);
    assert_eq!(batches.make(&others, ACCOUNT).await, blocked);

    batches.limits(MANY, MANY, MANY).await;
    assert_eq!(batches.ready(&waiting, 0).await, blocked);
    assert_eq!(batches.ready(&others, PRICE).await, blocked);
    assert_eq!(waits().await, 1);
    assert_eq!(batches.make(&waiting, ACCOUNT).await, blocked);
    let (_, refused) = batches
        .record(&batches.paid(&others, PRICE).await, PRICE, 0)
        .await;
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    let (_, refused) = batches.dispatch(&sealed).await;
    assert_ne!(refused["decision"], "GRANTED_NOW", "{refused}");
    assert_eq!(batches.usage().await.2, 0);
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_draft WHERE sealed_at IS NULL")
            .await,
        0
    );

    batches.limits(MANY, MANY, PRICE - 1).await;
    batches.stop().await;
    assert_eq!(batches.ready(&waiting, 0).await, blocked);
    assert_eq!(batches.make(&waiting, ACCOUNT).await, blocked);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_today_makes_a_batch() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let today = batches.today().await;
    let mut body = batches.make_body(&merchant, ACCOUNT).await;
    for day in [today.next_day().unwrap(), today.previous_day().unwrap()] {
        body["payoutDay"] = json!(day.to_string());
        let (status, _) = batches.asked("/ledger/payout-batches", &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{day}");
    }
    for wrong in [
        json!({"payoutDay": "2026-13-01"}),
        json!({"payoutDay": "2026-1-1"}),
        json!({"accountId": "0"}),
        json!({"merchantId": "01"}),
        json!({"currency": "USD"}),
        json!({"extra": 1}),
    ] {
        let mut body = batches.make_body(&merchant, ACCOUNT).await;
        body.as_object_mut()
            .unwrap()
            .extend(wrong.as_object().unwrap().clone());
        let (status, _) = batches.asked("/ledger/payout-batches", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(batches.total("SELECT count(*) FROM payout_batch").await, 0);
    batches
        .clock
        .shows(today.next_day().unwrap(), time::macros::time!(00:00:01))
        .await;
    let answer = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(
        answer["decision"], "BLOCKED",
        "the evidence is a day old: {answer}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_does_not_fit_waits_as_above_the_maximum() {
    let batches =
        Batches::with_limits(i64::MAX, i64::MAX, banking_service::PAYOUT_BATCH_AMOUNT_MAX).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let near = batches.recorded(&merchant, PRICE).await;
    batches
        .money
        .execute(&format!(
            "UPDATE payout_obligation SET owed = {0}, sent = {0} WHERE payment_id = {1}",
            i64::MAX,
            near.payment_id
        ))
        .await;
    let answer = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(answer["reason"], "OVER_THE_MAXIMUM", "{answer}");
    assert_eq!(answer["amount"], i64::MAX);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_is_read_with_its_payments_page_by_page() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let mut paid = Vec::new();
    for _ in 0..3 {
        paid.push(batches.recorded(&merchant, PRICE).await);
    }
    let batch = batches.made(&merchant).await;
    let id = batch["batchId"].as_str().unwrap();
    let read = |query: String| {
        batches.money.send_once(
            batches
                .money
                .client()
                .get(format!(
                    "{}/ledger/payout-batches/{id}{query}",
                    batches.payment.address
                ))
                .headers(batches.payment.headers.clone()),
        )
    };
    let ids = sorted(&paid.iter().collect::<Vec<_>>());
    let (status, first) = read("?limit=2".to_owned()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["batch"], batch);
    assert_eq!(
        first["payments"],
        json!([
            {"paymentId": ids[0], "sent": PRICE}, {"paymentId": ids[1], "sent": PRICE}
        ])
    );
    assert_eq!(first["next"], json!(ids[1]));
    let (_, last) = read(format!("?limit=2&after={}", ids[1])).await;
    assert_eq!(
        last["payments"],
        json!([{"paymentId": ids[2], "sent": PRICE}])
    );
    assert_eq!(last["next"], super::Value::Null);
    let (_, whole) = read(String::new()).await;
    assert_eq!(whole["payments"].as_array().unwrap().len(), 3);
    for query in ["?limit=0", "?limit=1001", "?after=x", "?page=1"] {
        assert_eq!(
            read(query.to_owned()).await.0,
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
    let unknown = uuid::Uuid::now_v7();
    let (status, _) = batches
        .money
        .send_once(
            batches
                .money
                .client()
                .get(format!(
                    "{}/ledger/payout-batches/{unknown}",
                    batches.payment.address
                ))
                .headers(batches.payment.headers.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_needs_the_proven_caller() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let paid = batches.recorded(&merchant, PRICE).await;
    let making = batches.make_body(&merchant, ACCOUNT).await;
    let mut asking = making.clone();
    asking["amount"] = json!(PRICE);
    asking["payments"] = json!(1);
    let batch = json!({"batchId": uuid::Uuid::now_v7().to_string(), "merchantId": merchant, "amount": PRICE});
    let dispatching = batches.dispatch_body(&batch).await;
    let recording = paid.alone_in_a_request(PRICE, 0);
    let unproven = serve(money_service::adapter::web::batch_routes(
        batches.money.database.clone(),
        batches.money.ledger.clone(),
        business_zone(),
    ))
    .await;
    for (path, body, stranger) in [
        ("/ledger/payout-batches", &making, &batches.banking),
        (
            "/ledger/payout-batches/readiness",
            &asking,
            &batches.banking,
        ),
        (
            "/ledger/payout-batches/payouts",
            &recording,
            &batches.banking,
        ),
        (
            "/ledger/payout-batches/dispatch-grants",
            &dispatching,
            &batches.payment,
        ),
    ] {
        let (status, _) = batches
            .money
            .send_once(batches.post(stranger, path, body))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        let to = |address| {
            batches
                .money
                .client()
                .post(format!("http://{address}{path}"))
                .header("x-jaypay-service", "payment-service")
                .json(body)
        };
        assert_eq!(
            batches.money.send_once(to(unproven)).await.0,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    let (status, _) = batches
        .money
        .send_once(batches.money.client().get(format!(
            "http://{unproven}/ledger/payout-batches/{}",
            uuid::Uuid::now_v7()
        )))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(batches.total("SELECT count(*) FROM payout_batch").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_ledger_holds_its_older_payouts_with_a_reason() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    batches
        .money
        .execute(
            "WITH restored AS (
                 UPDATE payout_control SET incarnation = gen_random_uuid() RETURNING incarnation)
             UPDATE ledger_reconciliation_run SET observed_incarnation = restored.incarnation
             FROM restored WHERE observed_incarnation IS NOT NULL",
        )
        .await;
    let answer = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(answer["reason"], "OF_ANOTHER_INCARNATION", "{answer}");
    let mut connection = sqlx::PgConnection::connect(&batches.money.postgres.owner_url)
        .await
        .unwrap();
    let made: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_batch")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(made, 0);
}

impl Batches {
    pub(super) async fn many_recorded(&self, merchant: &str, first: i64, payments: i64) {
        self.money
            .execute(&format!(
                "SET statement_timeout = 0; \
                 CREATE TEMP TABLE many AS SELECT {first} + nth AS id, 'payout:' || {first} + nth AS key \
                   FROM generate_series(0, {payments} - 1) nth; \
                 INSERT INTO ledger_entry (entry_key, recorded_at) \
                   SELECT 'payment-' || id || '-decrease', now() FROM many; \
                 INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
                   SELECT 'payment-' || id || '-decrease', side.kind, side.owner, side.amount, 'KRW' \
                   FROM many CROSS JOIN LATERAL (VALUES ('BANK', '', {PRICE}), \
                     ('MERCHANT_PAYABLES', '{merchant}', -{PRICE})) side (kind, owner, amount); \
                 INSERT INTO ledger_entry (entry_key, recorded_at) SELECT key, now() FROM many; \
                 INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
                   SELECT key, side.kind, side.owner, side.amount, 'KRW' FROM many CROSS JOIN LATERAL \
                     (VALUES ('MERCHANT_PAYABLES', '{merchant}', {PRICE}), \
                             ('BANK_TRANSFER_CLEARING', key, -{PRICE})) side (kind, owner, amount); \
                 INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
                     offset_kept, sent, provenance, control_incarnation, control_revision) \
                   SELECT id, 'payment-' || id || '-decrease', key, {merchant}, {PRICE}, 0, {PRICE}, 'LIVE', \
                     incarnation, revision FROM many CROSS JOIN payout_control; \
                 INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order) \
                   SELECT id, {merchant}, nextval('payout_batch_order') FROM many; \
                 DROP TABLE many; RESET statement_timeout; \
                 ANALYZE ledger_entry; ANALYZE ledger_line; ANALYZE payout_obligation"
            ))
            .await;
        let ids: Vec<String> = (first..first + payments).map(|id| id.to_string()).collect();
        let fingerprints: Vec<String> = ids
            .iter()
            .map(|id| {
                let debit = format!("payment-{id}-decrease");
                Command::payout(
                    Some("payment-service"),
                    id,
                    &debit,
                    merchant,
                    PRICE,
                    0,
                    None,
                )
                .fingerprint()
            })
            .collect();
        sqlx::query(
            "INSERT INTO ledger_command (scope, business_id, operation, caller, fingerprint, \
                 fingerprint_version, result, entry_keys) \
             SELECT $1, id, $2, 'payment-service', fingerprint, $3, 'RECORDED', ARRAY['payout:' || id] \
             FROM unnest($4::text[], $5::text[]) AS paid (id, fingerprint)",
        )
        .bind(Operation::Payout.scope().name())
        .bind(Operation::Payout.name())
        .bind(FINGERPRINT_VERSION)
        .bind(ids)
        .bind(fingerprints)
        .execute(self.money.owner.pool())
        .await
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_with_more_payments_than_a_batch_takes_waits_whole_for_its_own_reason() {
    let batches = Batches::with_limits(MANY, MANY, 10_001 * PRICE).await;
    let merchant = new_member();
    batches
        .many_recorded(&merchant, 9_000_000_000, 10_001)
        .await;

    let first = batches.make(&merchant, ACCOUNT).await;
    let second = batches.make(&merchant, ACCOUNT).await;

    assert_eq!(first["decision"], "WAITS", "{first}");
    assert_eq!(first["reason"], "TOO_MANY_PAYMENTS");
    assert_eq!(first["amount"], 10_001 * PRICE);
    assert_eq!(second, first);
    assert_eq!(
        batches.ready(&merchant, PRICE).await["reason"],
        first["reason"]
    );
    assert_eq!(batches.total("SELECT count(*) FROM payout_batch").await, 0);

    batches
        .money
        .execute("DELETE FROM payout_batch_input WHERE payment_id = 9000000000")
        .await;
    assert_eq!(batches.made(&merchant).await["payments"], 10_000);
}
