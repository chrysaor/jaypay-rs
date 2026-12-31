mod support;

use payment_service::{
    adapter::persistence::PgStore,
    application::Exports,
    domain::{PayoutStatus, export::Selected},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::Payment;
use uuid::Uuid;

const OLD_ACCOUNT: (&str, &str) = ("old-bank", "500-1");

async fn refused_by_the_old_sender(service: &Payment, merchant: &str) -> i64 {
    service
        .refused_by_the_old_sender(merchant, OLD_ACCOUNT)
        .await
}

struct Batch {
    id: Uuid,
    payments: Vec<i64>,
}

impl Batch {
    fn request(&self) -> String {
        format!("payout-batch-{}", self.id)
    }
}

async fn batched(service: &Payment, merchant: &str, payments: usize) -> Batch {
    let mut covered = Vec::new();
    for _ in 0..payments {
        covered.push(service.paid(merchant, 9700).await);
    }
    batch_of(service, merchant, covered).await
}

async fn batch_of(service: &Payment, merchant: &str, payments: Vec<i64>) -> Batch {
    let id = Uuid::now_v7();
    let mut together = service.database.begin().await.unwrap();
    for of_the_payments in [
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
             payout_fee = fee, payout_quote = 1, payout_posted_at = now() \
         WHERE payment_id = ANY($1)",
        "INSERT INTO payout_preparation (payment_id, batch_source) \
         SELECT unnest($1::bigint[]), 'QUOTE' ON CONFLICT DO NOTHING",
    ] {
        sqlx::query(of_the_payments)
            .bind(&payments)
            .execute(&mut *together)
            .await
            .unwrap();
    }
    for of_the_batch in [
        "INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, made_at, \
             linked_to, linked_payments, linked_amount, linked_at) \
         SELECT $2, franchise_id, date '2027-01-04' + (SELECT count(*)::int FROM payout_batch), \
             sum(payout), count(*), clock_timestamp(), max(payment_id), count(*), sum(payout), now() \
         FROM payment WHERE payment_id = ANY($1) GROUP BY franchise_id",
        "INSERT INTO payout_batch_payment (batch_id, payment_id) SELECT $2, unnest($1::bigint[])",
    ] {
        sqlx::query(of_the_batch)
            .bind(&payments)
            .bind(id)
            .execute(&mut *together)
            .await
            .unwrap();
    }
    let paid_to: i64 =
        sqlx::query_scalar("SELECT merchant_id FROM payout_batch WHERE batch_id = $1")
            .bind(id)
            .fetch_one(&mut *together)
            .await
            .unwrap();
    assert_eq!(paid_to.to_string(), merchant);
    together.commit().await.unwrap();
    Batch { id, payments }
}

async fn concluded(service: &Payment, batch: &Batch, outcome: &str, transaction: Option<i64>) {
    let moved = outcome == "MOVED";
    sqlx::query(
        "UPDATE payout_batch SET outcome = $2, concluded_at = clock_timestamp(), transaction_number = $3, \
             settled_payments = CASE WHEN $4 THEN payments ELSE 0 END, \
             settled_to = CASE WHEN $4 THEN linked_to END, settled_at = CASE WHEN $4 THEN now() END \
         WHERE batch_id = $1",
    )
    .bind(batch.id)
    .bind(outcome)
    .bind(transaction)
    .bind(moved)
    .execute(service.database.pool())
    .await
    .unwrap();
    if moved {
        sqlx::query(
            "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() \
             WHERE payment_id = ANY($1) AND payment_status = 'PAID'",
        )
        .bind(&batch.payments)
        .execute(service.database.pool())
        .await
        .unwrap();
    }
}

async fn returned(service: &Payment, batch: &Batch, number: i64) {
    let changed = sqlx::query("UPDATE payout_batch SET return_number = $2 WHERE batch_id = $1")
        .bind(batch.id)
        .bind(number)
        .execute(service.database.pool())
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1);
}

async fn listed(service: &Payment, query: &str) -> Value {
    let (status, body) = service.get(&format!("/settlement/payouts?{query}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn of_merchant(service: &Payment, merchant: &str, query: &[(&str, &str)]) -> Value {
    let (status, body) = service
        .send(
            service
                .client()
                .get(format!("{}/merchants/{merchant}/payouts", service.service))
                .query(query),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn requests_of(page: &Value) -> Vec<String> {
    page["payouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|payout| payout["requestId"].as_str().unwrap().to_owned())
        .collect()
}

fn of_the_old(payment: i64) -> String {
    format!("settlement-{payment}")
}

#[tokio::test]
async fn staff_see_a_batch_as_one_payout_beside_one_of_the_old_sender_through_its_outcome_and_return()
 {
    let service = Payment::start().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = refused_by_the_old_sender(&service, &merchant).await;
    let batch = batched(&service, &merchant, 3).await;

    let unconfirmed = listed(&service, "status=UNCONFIRMED").await;
    assert_eq!(
        requests_of(&unconfirmed),
        [batch.request()],
        "{unconfirmed}"
    );
    assert_eq!(unconfirmed["nextBefore"], Value::Null);
    let refused = listed(&service, "status=REFUSED").await;
    assert_eq!(requests_of(&refused), [of_the_old(old)], "{refused}");
    let (of_batch, of_old) = (&unconfirmed["payouts"][0], &refused["payouts"][0]);
    for (name, expected) in [
        ("batchId", json!(batch.id.to_string())),
        ("payoutDay", json!("2027-01-04")),
        ("paymentCount", json!(3)),
        ("payoutId", Value::Null),
        ("publicId", Value::Null),
        ("paymentId", Value::Null),
        ("attempt", Value::Null),
        ("merchantId", json!(merchant)),
        ("amount", json!(29100)),
        ("bankName", Value::Null),
        ("bankAccountNumber", Value::Null),
        ("payoutStatus", json!("UNCONFIRMED")),
        ("paymentStatus", Value::Null),
        ("answeredAt", Value::Null),
        ("transactionNumber", Value::Null),
        ("returnNumber", Value::Null),
        ("outcome", Value::Null),
    ] {
        assert_eq!(of_batch[name], expected, "{name} of {of_batch}");
    }
    assert!(of_batch["requestedAt"].is_string(), "{of_batch}");
    assert!(of_batch["waitingSeconds"].is_i64(), "{of_batch}");
    assert!(of_old["payoutId"].is_i64(), "{of_old}");
    assert_eq!(of_old["paymentId"], old);
    assert_eq!(of_old["paymentCount"], 1);
    assert_eq!(of_old["batchId"], Value::Null, "{of_old}");
    assert_eq!(of_old["payoutDay"], Value::Null, "{of_old}");
    assert_eq!(of_old["bankAccountNumber"], OLD_ACCOUNT.1);

    concluded(&service, &batch, "MOVED", Some(101)).await;
    assert_eq!(
        requests_of(&listed(&service, "status=UNCONFIRMED").await),
        Vec::<String>::new()
    );
    assert_eq!(
        requests_of(&listed(&service, "status=REFUSED").await),
        [of_the_old(old)]
    );
    let paid = listed(&service, "status=PAID").await;
    assert_eq!(requests_of(&paid), [batch.request()], "{paid}");
    assert_eq!(paid["payouts"][0]["transactionNumber"], 101);
    assert_eq!(paid["payouts"][0]["returnNumber"], Value::Null);
    assert!(paid["payouts"][0]["answeredAt"].is_string(), "{paid}");

    returned(&service, &batch, 102).await;
    let paid = listed(&service, "status=PAID").await;
    assert_eq!(requests_of(&paid), [batch.request()], "{paid}");
    assert_eq!(paid["payouts"][0]["transactionNumber"], 101);
    assert_eq!(paid["payouts"][0]["returnNumber"], 102);
}

#[tokio::test]
async fn a_batch_that_paid_nothing_is_listed_to_staff_under_what_became_of_it_and_nowhere_else() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let refused = batched(&service, &merchant, 1).await;
    concluded(&service, &refused, "REFUSED", Some(201)).await;
    let not_sent = batched(&service, &merchant, 1).await;
    concluded(&service, &not_sent, "NOT_SENT", None).await;
    let cancelled = batched(&service, &merchant, 1).await;
    concluded(&service, &cancelled, "CANCELLED", None).await;

    for (status, batch, outcome) in [
        ("REFUSED", Some(&refused), Value::Null),
        ("NOT_SENT", Some(&not_sent), Value::Null),
        ("CLOSED_AS_NOT_PAID", Some(&cancelled), json!("BANK_VOIDED")),
        ("UNCONFIRMED", None, Value::Null),
        ("PAID", None, Value::Null),
        ("PAID_DESPITE_REFUSAL", None, Value::Null),
        ("CLOSED_AS_PAID", None, Value::Null),
        ("CLOSED_BUT_PAID", None, Value::Null),
    ] {
        let page = listed(&service, &format!("status={status}")).await;
        let expected: Vec<String> = batch.into_iter().map(Batch::request).collect();
        assert_eq!(requests_of(&page), expected, "{status} {page}");
        if batch.is_some() {
            assert_eq!(page["payouts"][0]["payoutStatus"], status, "{page}");
            assert_eq!(page["payouts"][0]["outcome"], outcome, "{page}");
        }
    }
}

#[tokio::test]
async fn a_merchant_reads_its_batches_beside_the_payouts_of_the_old_sender() {
    let service = Payment::start().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let other = service.merchant_with_account("bank", "500-9").await;
    let old = refused_by_the_old_sender(&service, &merchant).await;
    let waiting = batched(&service, &merchant, 1).await;
    let paid = batched(&service, &merchant, 2).await;
    let of_another = batched(&service, &other, 1).await;
    concluded(&service, &paid, "MOVED", Some(101)).await;

    let page = of_merchant(&service, &merchant, &[]).await;
    assert_eq!(
        requests_of(&page),
        [paid.request(), waiting.request(), of_the_old(old)],
        "{page}"
    );
    assert_eq!(page["nextBefore"], Value::Null);
    let all = page["payouts"].as_array().unwrap();
    for (payout, status, reason, amount, payments, answered) in [
        (&all[0], "PAID", Value::Null, 19400, &paid.payments, true),
        (
            &all[1],
            "UNCONFIRMED",
            Value::from("PAYOUT_UNCONFIRMED"),
            9700,
            &waiting.payments,
            false,
        ),
    ] {
        assert_eq!(payout["payoutId"], Value::Null, "{payout}");
        assert_eq!(payout["publicId"], Value::Null, "{payout}");
        assert_eq!(payout["payoutStatus"], status, "{payout}");
        assert_eq!(payout["notPaidReason"], reason, "{payout}");
        assert_eq!(payout["refusalCode"], Value::Null, "{payout}");
        assert_eq!(payout["amount"], amount, "{payout}");
        assert_eq!(payout["bankName"], Value::Null, "{payout}");
        assert_eq!(payout["bankAccountNumber"], Value::Null, "{payout}");
        assert_eq!(payout["returned"], false, "{payout}");
        assert!(payout["payoutDay"].is_string(), "{payout}");
        assert_eq!(payout["paymentCount"], payments.len(), "{payout}");
        let named: Vec<i64> = payout["payments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|payment| payment["paymentId"].as_i64().unwrap())
            .collect();
        assert_eq!(&named, payments, "{payout}");
        assert!(payout["requestedAt"].is_string(), "{payout}");
        assert_eq!(payout["answeredAt"].is_string(), answered, "{payout}");
    }
    assert!(all[2]["payoutId"].is_i64(), "{}", all[2]);
    assert_eq!(all[2]["bankAccountNumber"], OLD_ACCOUNT.1);
    assert_eq!(all[2]["returned"], false);
    assert_eq!(all[2]["payoutDay"], Value::Null);
    assert_eq!(all[2]["paymentCount"], 1);
    assert_eq!(
        requests_of(&of_merchant(&service, &other, &[]).await),
        [of_another.request()]
    );

    let at = |index: usize| all[index]["requestedAt"].as_str().unwrap().to_owned();
    let only_the_first_batch =
        of_merchant(&service, &merchant, &[("from", &at(1)), ("to", &at(0))]).await;
    assert_eq!(requests_of(&only_the_first_batch), [waiting.request()]);
    let before_any = of_merchant(&service, &merchant, &[("to", &at(2))]).await;
    assert!(requests_of(&before_any).is_empty(), "{before_any}");
}

#[tokio::test]
async fn a_merchant_sees_no_batch_that_was_not_sent_and_counts_money_that_came_back_once() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let not_sent = batched(&service, &merchant, 2).await;
    concluded(&service, &not_sent, "NOT_SENT", None).await;
    let cancelled = batch_of(&service, &merchant, not_sent.payments.clone()).await;
    concluded(&service, &cancelled, "CANCELLED", Some(301)).await;
    assert!(
        requests_of(&of_merchant(&service, &merchant, &[]).await).is_empty(),
        "a payout that was never paid looks like one"
    );

    let refused = batch_of(&service, &merchant, not_sent.payments.clone()).await;
    concluded(&service, &refused, "REFUSED", Some(302)).await;
    let sent_back = batch_of(&service, &merchant, not_sent.payments.clone()).await;
    concluded(&service, &sent_back, "MOVED", Some(303)).await;
    returned(&service, &sent_back, 304).await;
    let again = batch_of(&service, &merchant, not_sent.payments.clone()).await;
    concluded(&service, &again, "MOVED", Some(305)).await;

    let page = of_merchant(&service, &merchant, &[]).await;
    let seen: Vec<(String, &str, bool, &Value)> = page["payouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|payout| {
            (
                payout["requestId"].as_str().unwrap().to_owned(),
                payout["payoutStatus"].as_str().unwrap(),
                payout["returned"].as_bool().unwrap(),
                &payout["notPaidReason"],
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (again.request(), "PAID", false, &Value::Null),
            (sent_back.request(), "PAID", true, &Value::Null),
            (
                refused.request(),
                "REFUSED",
                false,
                &Value::from("PAYOUT_REFUSED")
            ),
        ],
        "{page}"
    );
    let received: i64 = page["payouts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|payout| payout["payoutStatus"] == "PAID" && payout["returned"] == false)
        .map(|payout| payout["amount"].as_i64().unwrap())
        .sum();
    assert_eq!(received, 19400, "{page}");
}

#[tokio::test]
async fn a_large_batch_names_its_first_hundred_payments_and_counts_them_all() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let batch = batched(&service, &merchant, 103).await;

    let page = of_merchant(&service, &merchant, &[]).await;
    let payout = &page["payouts"][0];
    assert_eq!(payout["paymentCount"], 103);
    let named = payout["payments"].as_array().unwrap();
    assert_eq!(named.len(), 100);
    assert_eq!(named[0]["paymentId"], batch.payments[0]);
    assert_eq!(named[99]["paymentId"], batch.payments[99]);
}

#[tokio::test]
async fn a_payment_that_was_kept_whole_for_what_the_merchant_owes_is_in_no_list_of_payouts() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let kept = service.paid(&merchant, 9700).await;
    sqlx::query(
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = payout, \
             payout_fee = fee, payout_quote = 1, payout_posted_at = now(), \
             payment_status = 'SETTLED', settled_at = now() WHERE payment_id = $1",
    )
    .bind(kept)
    .execute(service.database.pool())
    .await
    .unwrap();

    assert!(requests_of(&of_merchant(&service, &merchant, &[]).await).is_empty());
    for status in PayoutStatus::ALL {
        let page = listed(&service, &format!("status={}", status.as_str())).await;
        assert!(requests_of(&page).is_empty(), "{page}");
    }
}

async fn every_page(service: &Payment, path: &str, size: usize) -> Vec<String> {
    let mut read = Vec::new();
    let mut before: Option<String> = None;
    for _ in 0..20 {
        let mut query = vec![("size".to_owned(), size.to_string())];
        if let Some(mark) = &before {
            query.push(("before".to_owned(), mark.clone()));
        }
        let (status, page) = service
            .send(
                service
                    .client()
                    .get(format!("{}{path}", service.service))
                    .query(&query),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let requests = requests_of(&page);
        assert!(requests.len() <= size, "{page}");
        read.extend(requests);
        match &page["nextBefore"] {
            Value::Null => return read,
            Value::String(mark) => {
                assert!(mark.starts_with("batch-"), "{page}");
                before = Some(mark.clone());
            }
            Value::Number(payout) => before = Some(payout.to_string()),
            other => panic!("nextBefore is no mark: {other}"),
        }
    }
    panic!("the pages of {path} never end: {read:?}");
}

#[tokio::test]
async fn the_pages_of_both_lists_name_every_payout_once_whatever_their_size() {
    let service = Payment::start().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let mut old = Vec::new();
    for _ in 0..3 {
        old.push(refused_by_the_old_sender(&service, &merchant).await);
    }
    sqlx::query("INSERT INTO payout_preparation (payment_id) VALUES ($1)")
        .bind(old[0])
        .execute(service.database.pool())
        .await
        .unwrap();
    let mut new = Vec::new();
    for _ in 0..3 {
        let batch = batched(&service, &merchant, 2).await;
        concluded(&service, &batch, "REFUSED", None).await;
        new.push(batch);
    }
    let expected: Vec<String> = new
        .iter()
        .rev()
        .map(Batch::request)
        .chain(old.iter().rev().copied().map(of_the_old))
        .collect();

    for size in 1..=7 {
        assert_eq!(
            every_page(&service, "/settlement/payouts?status=REFUSED", size).await,
            expected,
            "pages of {size}"
        );
        assert_eq!(
            every_page(&service, &format!("/merchants/{merchant}/payouts"), size).await,
            expected,
            "pages of {size}"
        );
    }
    let first = listed(&service, "status=REFUSED&size=2").await;
    assert_eq!(first["nextBefore"], format!("batch-{}", new[1].id));
    let across = listed(&service, "status=REFUSED&size=4").await;
    assert!(across["nextBefore"].is_i64(), "{across}");
    assert_eq!(across["nextBefore"], across["payouts"][3]["payoutId"]);
    let exactly = listed(&service, "status=REFUSED&size=6").await;
    assert_eq!(exactly["nextBefore"], Value::Null);

    for mark in [
        "batch-",
        "batch-0",
        "batch-x",
        "0",
        "-3",
        "01",
        "prepared-1",
        "x",
    ] {
        for path in [
            "/settlement/payouts?status=REFUSED&before=".to_owned(),
            format!("/merchants/{merchant}/payouts?before="),
        ] {
            let (status, body) = service.get(&format!("{path}{mark}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{mark} {body}");
            assert_eq!(body["error"], "INVALID_PAGE", "{mark} {body}");
        }
    }
    let (status, body) = service
        .get("/settlement/payouts?status=REFUSED&size=201")
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn the_unpaid_payments_tell_a_payment_of_a_batch_from_one_of_no_batch_and_name_no_payout_of_the_old_sender()
 {
    let service = Payment::start().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = refused_by_the_old_sender(&service, &merchant).await;
    let new = service.paid(&merchant, 9700).await;
    service.in_a_batch(new, None).await;
    let untried = service.paid(&merchant, 9700).await;

    let (status, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{unpaid}");
    let of = |payment: i64| {
        unpaid["payments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|waiting| waiting["paymentId"] == payment)
            .unwrap_or_else(|| panic!("payment {payment} is not listed: {unpaid}"))
            .clone()
    };
    for (payment, reason, prepared) in [
        (new, "PAYOUT_UNCONFIRMED", true),
        (old, "NOT_TRIED", false),
        (untried, "NOT_TRIED", false),
    ] {
        let waiting = of(payment);
        assert_eq!(waiting["reason"], reason, "{waiting}");
        assert_eq!(waiting["payoutPrepared"], prepared, "{waiting}");
        assert!(waiting.get("payoutId").is_none(), "{waiting}");
        assert!(waiting.get("payoutStatus").is_none(), "{waiting}");
    }
}

#[tokio::test]
async fn an_export_of_the_payouts_holds_a_batch_once_beside_those_of_the_old_sender() {
    let service = Payment::start().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = refused_by_the_old_sender(&service, &merchant).await;
    let batch = batched(&service, &merchant, 2).await;
    concluded(&service, &batch, "REFUSED", None).await;

    let response = service
        .client()
        .get(format!(
            "{}/settlement/payouts/export?status=REFUSED",
            service.service
        ))
        .header("x-jaypay-staff", "manager-kim")
        .header("x-jaypay-staff-roles", "settlement-manager")
        .header("x-jaypay-staff-groups", "finance,merchant-operations,risk")
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{text}");
    let table: Vec<Vec<&str>> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.split(',').map(|cell| cell.trim_matches('"')).collect())
        .collect();
    let column = |name: &str| {
        table[0]
            .iter()
            .position(|each| *each == name)
            .unwrap_or_else(|| panic!("no column {name}: {text}"))
    };
    assert_eq!(table.len(), 3, "{text}");
    for (name, expected) in [
        ("batchId", batch.id.to_string()),
        ("payoutDay", "2027-01-04".to_owned()),
        ("paymentCount", "2".to_owned()),
        ("amount", "19400".to_owned()),
        ("requestId", batch.request()),
        ("paymentId", String::new()),
        ("payoutId", String::new()),
        ("bankAccountLast4", String::new()),
    ] {
        assert_eq!(table[1][column(name)], expected, "{name}");
    }
    assert_eq!(table[2][column("paymentId")], old.to_string());
    assert_eq!(table[2][column("batchId")], "");
    assert_eq!(table[2][column("paymentCount")], "1");
    assert_eq!(table[2][column("bankAccountLast4")], "00-1");
}

#[tokio::test]
async fn the_count_of_an_export_counts_a_payout_of_either_sender_once() {
    let service = Payment::start().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = refused_by_the_old_sender(&service, &merchant).await;
    sqlx::query("INSERT INTO payout_preparation (payment_id) VALUES ($1)")
        .bind(old)
        .execute(service.database.pool())
        .await
        .unwrap();
    batched(&service, &merchant, 2).await;
    for (outcome, transaction) in [
        ("MOVED", Some(101)),
        ("REFUSED", Some(102)),
        ("NOT_SENT", None),
        ("CANCELLED", None),
    ] {
        let batch = batched(&service, &merchant, 2).await;
        concluded(&service, &batch, outcome, transaction).await;
    }
    let store = PgStore::new(
        service.database.clone(),
        Default::default(),
        Default::default(),
        Default::default(),
        support::batches::tokyo(),
    );

    for (status, payouts) in [
        (PayoutStatus::Unconfirmed, 1),
        (PayoutStatus::Paid, 1),
        (PayoutStatus::Refused, 2),
        (PayoutStatus::NotSent, 1),
        (PayoutStatus::ClosedAsNotPaid, 1),
        (PayoutStatus::ClosedAsPaid, 0),
    ] {
        assert_eq!(
            store
                .rows_selected(Selected::Payouts(status))
                .await
                .unwrap(),
            payouts,
            "{status:?}"
        );
        let listed = listed(&service, &format!("status={}", status.as_str())).await;
        assert_eq!(
            i64::try_from(requests_of(&listed).len()).unwrap(),
            payouts,
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn without_a_batch_the_lists_answer_as_before_with_new_fields_only() {
    let service = Payment::start().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let first = refused_by_the_old_sender(&service, &merchant).await;
    let second = refused_by_the_old_sender(&service, &merchant).await;
    let (payout, requested_at): (i64, String) = sqlx::query_as(
        "SELECT payout_id, \
             to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         FROM old_payout WHERE payment_id = $1",
    )
    .bind(second)
    .fetch_one(service.database.pool())
    .await
    .unwrap();

    let staff = listed(&service, "status=REFUSED&size=1").await;
    assert_eq!(requests_of(&staff), [of_the_old(second)], "{staff}");
    assert_eq!(staff["nextBefore"], json!(payout), "{staff}");
    let row = staff["payouts"][0].as_object().unwrap();
    let mut names: Vec<&str> = row.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "acknowledgedAt",
            "amount",
            "answeredAt",
            "attempt",
            "bankAccountNumber",
            "bankName",
            "batchId",
            "lastAttempt",
            "merchantId",
            "outcome",
            "paymentCount",
            "paymentId",
            "paymentStatus",
            "payoutDay",
            "payoutId",
            "payoutStatus",
            "publicId",
            "refusalCode",
            "refusalMessage",
            "requestId",
            "requestedAt",
            "returnNumber",
            "transactionNumber",
            "waitingSeconds",
        ],
        "{staff}"
    );
    for (name, expected) in [
        ("payoutId", json!(payout)),
        ("paymentId", json!(second)),
        ("attempt", json!(1)),
        ("merchantId", json!(merchant)),
        ("amount", json!(9700)),
        ("bankName", json!(OLD_ACCOUNT.0)),
        ("bankAccountNumber", json!(OLD_ACCOUNT.1)),
        ("payoutStatus", json!("REFUSED")),
        ("paymentStatus", json!("PAID")),
        ("lastAttempt", json!(true)),
        ("refusalCode", json!("ACCOUNT_CLOSED")),
        ("batchId", Value::Null),
        ("payoutDay", Value::Null),
        ("paymentCount", json!(1)),
        ("transactionNumber", Value::Null),
        ("returnNumber", Value::Null),
    ] {
        assert_eq!(row[name], expected, "{name} of {staff}");
    }
    assert_eq!(row["requestId"], format!("settlement-{second}"), "{staff}");
    assert_eq!(row["requestedAt"], requested_at.as_str(), "{staff}");
    assert!(row["publicId"].is_string(), "{staff}");
    let older = listed(&service, &format!("status=REFUSED&size=1&before={payout}")).await;
    assert_eq!(requests_of(&older), [of_the_old(first)], "{older}");
    assert_eq!(older["nextBefore"], Value::Null, "{older}");

    let own = of_merchant(&service, &merchant, &[("size", "1")]).await;
    assert_eq!(own["nextBefore"], json!(payout), "{own}");
    assert_eq!(
        own["payouts"][0],
        json!({
            "payoutId": payout,
            "publicId": row["publicId"],
            "requestId": format!("settlement-{second}"),
            "amount": 9700,
            "bankName": OLD_ACCOUNT.0,
            "bankAccountNumber": OLD_ACCOUNT.1,
            "payoutStatus": "REFUSED",
            "notPaidReason": "PAYOUT_REFUSED",
            "returned": false,
            "refusalCode": "ACCOUNT_CLOSED",
            "requestedAt": requested_at,
            "answeredAt": row["answeredAt"],
            "payoutDay": null,
            "paymentCount": 1,
            "payments": [{"paymentId": second, "publicId": null, "attempt": 1}],
        }),
        "{own}"
    );

    let (status, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{unpaid}");
    for waiting in unpaid["payments"].as_array().unwrap() {
        assert_eq!(waiting["payoutPrepared"], false, "{waiting}");
        assert_eq!(waiting["reason"], "NOT_TRIED", "{waiting}");
    }
    assert!(row["answeredAt"].is_string(), "{staff}");
    assert_eq!(unpaid["payments"].as_array().unwrap().len(), 2, "{unpaid}");
}
