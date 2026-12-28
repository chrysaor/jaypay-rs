mod support;

use payment_service::{
    Policy,
    adapter::persistence::PgStore,
    application::Exports,
    domain::{PayoutStatus, export::Selected},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres, test_policy};

const OLD_ACCOUNT: (&str, &str) = ("old-bank", "500-1");

fn preparing() -> Policy {
    let mut policy = test_policy();
    policy.payouts.prepare_only = true;
    policy
}

async fn started() -> Payment {
    let service = Payment::start_with(Postgres::start().await, preparing()).await;
    let (incarnation, revision): (String, i64) =
        sqlx::query_as("SELECT incarnation::text, revision FROM payout_control")
            .fetch_one(service.money().database.pool())
            .await
            .unwrap();
    service.jaypay.with(|ledger| {
        ledger.payout_control = Some((incarnation, revision));
        ledger.preparation_status = Some(StatusCode::ACCEPTED);
    });
    service
}

async fn sent_by_the_old_sender(service: &Payment, merchant: &str) -> i64 {
    let payment = service.paid(merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(OLD_ACCOUNT.1.to_owned()));
    service
        .instance(test_policy())
        .settle_paid_payments()
        .await
        .unwrap();
    payment
}

async fn prepared(service: &Payment, merchant: &str) -> i64 {
    let payment = service.paid(merchant, 9700).await;
    service.settle().await;
    assert_eq!(
        claimed(service, payment).await,
        1,
        "payment {payment} is not claimed"
    );
    payment
}

async fn claimed(service: &Payment, payment: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM payout_preparation WHERE payment_id = $1 AND claimed_at IS NOT NULL",
    )
    .bind(payment)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

fn proof_of(service: &Payment, payment: i64, number: &str) -> Value {
    let id = payment.to_string();
    let mut proof = service.jaypay.with(|ledger| {
        ledger
            .preparations
            .iter()
            .find(|asked| asked["paymentId"] == id.as_str())
            .unwrap()
            .clone()
    });
    proof.as_object_mut().unwrap().remove("controlRevision");
    proof["accountId"] = json!("1");
    proof["transactionNumber"] = json!(number);
    proof["outcome"] = json!("CONFIRMED");
    proof
}

async fn the_ledger_answers(service: &Payment, proof: Value) {
    service
        .jaypay
        .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, proof)));
    service.settle().await;
    service.jaypay.with(|ledger| ledger.prepared_outcome = None);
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

fn payments_of(page: &Value) -> Vec<i64> {
    page["payouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|payout| {
            payout["paymentId"]
                .as_i64()
                .unwrap_or_else(|| payout["payments"][0]["paymentId"].as_i64().unwrap())
        })
        .collect()
}

async fn registration_of(service: &Payment, payment: i64) -> i64 {
    sqlx::query_scalar("SELECT account_id FROM payout_preparation WHERE payment_id = $1")
        .bind(payment)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn staff_see_a_prepared_payout_beside_one_of_the_old_sender_through_its_outcome_and_return() {
    let service = started().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = sent_by_the_old_sender(&service, &merchant).await;
    let new = prepared(&service, &merchant).await;

    let unconfirmed = listed(&service, "status=UNCONFIRMED").await;
    assert_eq!(payments_of(&unconfirmed), [new, old], "{unconfirmed}");
    assert_eq!(unconfirmed["nextBefore"], Value::Null);
    let (of_new, of_old) = (&unconfirmed["payouts"][0], &unconfirmed["payouts"][1]);
    assert_eq!(of_new["prepared"], true, "{of_new}");
    assert_eq!(of_new["payoutId"], Value::Null);
    assert_eq!(of_new["publicId"], Value::Null);
    assert_eq!(of_new["requestId"], format!("settlement-{new}"));
    assert_eq!(of_new["attempt"], 1);
    assert_eq!(of_new["merchantId"], merchant.as_str());
    assert_eq!(of_new["amount"], 9700);
    assert_eq!(of_new["bankName"], Value::Null);
    assert_eq!(of_new["bankAccountNumber"], Value::Null);
    assert_eq!(
        of_new["accountRegistration"],
        registration_of(&service, new).await
    );
    assert_eq!(of_new["payoutStatus"], "UNCONFIRMED");
    assert_eq!(of_new["paymentStatus"], "PAID");
    assert_eq!(of_new["lastAttempt"], true);
    assert!(of_new["requestedAt"].is_string(), "{of_new}");
    assert_eq!(of_new["answeredAt"], Value::Null);
    assert_eq!(of_new["transactionNumber"], Value::Null);
    assert_eq!(of_new["returnNumber"], Value::Null);
    assert!(of_new["waitingSeconds"].is_i64(), "{of_new}");
    assert_eq!(of_old["prepared"], false, "{of_old}");
    assert!(of_old["payoutId"].is_i64(), "{of_old}");
    assert_eq!(of_old["bankAccountNumber"], OLD_ACCOUNT.1);
    assert_eq!(of_old["accountRegistration"], Value::Null);
    assert_eq!(of_old["transactionNumber"], Value::Null);
    assert!(payments_of(&listed(&service, "status=PAID").await).is_empty());

    let confirmed = proof_of(&service, new, "101");
    the_ledger_answers(&service, confirmed.clone()).await;
    assert_eq!(
        payments_of(&listed(&service, "status=UNCONFIRMED").await),
        [old]
    );
    let paid = listed(&service, "status=PAID").await;
    assert_eq!(payments_of(&paid), [new], "{paid}");
    let of_new = &paid["payouts"][0];
    assert_eq!(of_new["payoutStatus"], "PAID");
    assert_eq!(of_new["paymentStatus"], "SETTLED");
    assert_eq!(of_new["transactionNumber"], 101);
    assert_eq!(of_new["returnNumber"], Value::Null);
    assert!(of_new["answeredAt"].is_string(), "{of_new}");

    let mut returned = confirmed;
    returned["outcome"] = json!("RETURNED");
    returned["returnNumber"] = json!("102");
    service.jaypay.with(|ledger| {
        ledger.prepared_outcome = Some((StatusCode::OK, returned));
        ledger.journals_the_return_of(new);
    });
    let mut returns_only = test_policy();
    returns_only.payouts.unanswered_inquiries = std::time::Duration::ZERO;
    service
        .instance(returns_only)
        .settle_paid_payments()
        .await
        .unwrap();
    let paid = listed(&service, "status=PAID").await;
    assert_eq!(payments_of(&paid), [new], "{paid}");
    assert_eq!(paid["payouts"][0]["transactionNumber"], 101);
    assert_eq!(paid["payouts"][0]["returnNumber"], 102);
    for status in [
        "PROCESSING",
        "NOT_SENT",
        "REFUSED",
        "PAID_DESPITE_REFUSAL",
        "NEEDS_REVIEW",
        "CLOSED_AS_PAID",
        "CLOSED_AS_NOT_PAID",
        "CLOSED_BUT_PAID",
    ] {
        let none = listed(&service, &format!("status={status}")).await;
        assert!(payments_of(&none).is_empty(), "{status} {none}");
    }
}

#[tokio::test]
async fn a_merchant_reads_its_prepared_payouts_beside_those_of_the_old_sender() {
    let service = started().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let other = service.merchant_with_account("bank", "500-9").await;
    let old = sent_by_the_old_sender(&service, &merchant).await;
    let waiting = prepared(&service, &merchant).await;
    let paid = prepared(&service, &merchant).await;
    let of_another = prepared(&service, &other).await;
    let confirmed = proof_of(&service, paid, "101");
    the_ledger_answers(&service, confirmed.clone()).await;

    let page = of_merchant(&service, &merchant, &[]).await;
    assert_eq!(payments_of(&page), [paid, waiting, old], "{page}");
    assert_eq!(page["nextBefore"], Value::Null);
    let all = page["payouts"].as_array().unwrap();
    for (payout, status, reason, answered) in [
        (&all[0], "PAID", Value::Null, true),
        (
            &all[1],
            "UNCONFIRMED",
            Value::from("PAYOUT_UNCONFIRMED"),
            false,
        ),
    ] {
        assert_eq!(payout["payoutId"], Value::Null, "{payout}");
        assert_eq!(payout["publicId"], Value::Null, "{payout}");
        assert_eq!(payout["payoutStatus"], status, "{payout}");
        assert_eq!(payout["notPaidReason"], reason, "{payout}");
        assert_eq!(payout["refusalCode"], Value::Null, "{payout}");
        assert_eq!(payout["amount"], 9700, "{payout}");
        assert_eq!(payout["bankName"], Value::Null, "{payout}");
        assert_eq!(payout["bankAccountNumber"], Value::Null, "{payout}");
        assert_eq!(payout["returned"], false, "{payout}");
        assert_eq!(payout["payments"].as_array().unwrap().len(), 1, "{payout}");
        assert_eq!(payout["payments"][0]["attempt"], 1, "{payout}");
        assert!(payout["requestedAt"].is_string(), "{payout}");
        assert_eq!(payout["answeredAt"].is_string(), answered, "{payout}");
    }
    assert_eq!(all[0]["requestId"], format!("settlement-{paid}"));
    assert!(all[2]["payoutId"].is_i64(), "{}", all[2]);
    assert_eq!(all[2]["bankAccountNumber"], OLD_ACCOUNT.1);
    assert_eq!(all[2]["returned"], false);
    assert_eq!(
        payments_of(&of_merchant(&service, &other, &[]).await),
        [of_another]
    );

    let mut returned = confirmed;
    returned["outcome"] = json!("RETURNED");
    returned["returnNumber"] = json!("102");
    service.jaypay.with(|ledger| {
        ledger.prepared_outcome = Some((StatusCode::OK, returned));
        ledger.journals_the_return_of(paid);
    });
    let mut returns_only = test_policy();
    returns_only.payouts.unanswered_inquiries = std::time::Duration::ZERO;
    service
        .instance(returns_only)
        .settle_paid_payments()
        .await
        .unwrap();
    let page = of_merchant(&service, &merchant, &[]).await;
    assert_eq!(page["payouts"][0]["payoutStatus"], "PAID", "{page}");
    assert_eq!(page["payouts"][0]["returned"], true, "{page}");
    assert_eq!(page["payouts"][0]["notPaidReason"], Value::Null, "{page}");

    let at = |index: usize| all[index]["requestedAt"].as_str().unwrap().to_owned();
    let only_the_first_claim =
        of_merchant(&service, &merchant, &[("from", &at(1)), ("to", &at(0))]).await;
    assert_eq!(payments_of(&only_the_first_claim), [waiting]);
    let before_any = of_merchant(&service, &merchant, &[("to", &at(2))]).await;
    assert!(payments_of(&before_any).is_empty(), "{before_any}");
}

async fn every_page(service: &Payment, path: &str, size: usize) -> Vec<i64> {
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
        let payments = payments_of(&page);
        assert!(payments.len() <= size, "{page}");
        read.extend(payments);
        match &page["nextBefore"] {
            Value::Null => return read,
            Value::String(mark) => {
                assert!(mark.starts_with("prepared-"), "{page}");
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
    let service = started().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let mut old = Vec::new();
    for _ in 0..3 {
        old.push(sent_by_the_old_sender(&service, &merchant).await);
    }
    sqlx::query("INSERT INTO payout_preparation (payment_id) VALUES ($1)")
        .bind(old[0])
        .execute(service.database.pool())
        .await
        .unwrap();
    let mut new = Vec::new();
    for _ in 0..3 {
        new.push(prepared(&service, &merchant).await);
    }
    let expected: Vec<i64> = new.iter().rev().chain(old.iter().rev()).copied().collect();

    for size in 1..=7 {
        assert_eq!(
            every_page(&service, "/settlement/payouts?status=UNCONFIRMED", size).await,
            expected,
            "pages of {size}"
        );
        assert_eq!(
            every_page(&service, &format!("/merchants/{merchant}/payouts"), size).await,
            expected,
            "pages of {size}"
        );
    }
    let first = listed(&service, "status=UNCONFIRMED&size=2").await;
    assert_eq!(first["nextBefore"], format!("prepared-{}", new[1]));
    let across = listed(&service, "status=UNCONFIRMED&size=4").await;
    assert!(across["nextBefore"].is_i64(), "{across}");
    assert_eq!(across["nextBefore"], across["payouts"][3]["payoutId"]);
    let exactly = listed(&service, "status=UNCONFIRMED&size=6").await;
    assert_eq!(exactly["nextBefore"], Value::Null);

    for mark in [
        "prepared-",
        "prepared-0",
        "prepared-x",
        "0",
        "-3",
        "01",
        "prepared-01",
        "x",
    ] {
        for path in [
            "/settlement/payouts?status=UNCONFIRMED&before=".to_owned(),
            format!("/merchants/{merchant}/payouts?before="),
        ] {
            let (status, body) = service.get(&format!("{path}{mark}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{mark} {body}");
            assert_eq!(body["error"], "INVALID_PAGE", "{mark} {body}");
        }
    }
    let (status, body) = service
        .get("/settlement/payouts?status=UNCONFIRMED&size=201")
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn the_unpaid_payments_tell_a_prepared_payout_from_no_payout_and_from_one_of_the_old_sender()
{
    let service = started().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = sent_by_the_old_sender(&service, &merchant).await;
    let new = prepared(&service, &merchant).await;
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
    let of_new = of(new);
    assert_eq!(of_new["reason"], "PAYOUT_UNCONFIRMED", "{of_new}");
    assert_eq!(of_new["payoutPrepared"], true, "{of_new}");
    assert_eq!(of_new["payoutId"], Value::Null, "{of_new}");
    assert_eq!(of_new["payoutStatus"], Value::Null, "{of_new}");
    let of_old = of(old);
    assert_eq!(of_old["reason"], "PAYOUT_UNCONFIRMED", "{of_old}");
    assert_eq!(of_old["payoutPrepared"], false, "{of_old}");
    assert!(of_old["payoutId"].is_i64(), "{of_old}");
    let of_untried = of(untried);
    assert_eq!(of_untried["reason"], "NOT_TRIED", "{of_untried}");
    assert_eq!(of_untried["payoutPrepared"], false, "{of_untried}");
}

#[tokio::test]
async fn an_export_of_the_payouts_holds_the_prepared_ones_once_beside_those_of_the_old_sender() {
    let service = started().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = sent_by_the_old_sender(&service, &merchant).await;
    let new = prepared(&service, &merchant).await;

    let response = service
        .client()
        .get(format!(
            "{}/settlement/payouts/export?status=UNCONFIRMED",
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
    assert_eq!(table[1][column("paymentId")], new.to_string());
    assert_eq!(table[1][column("prepared")], "true");
    assert_eq!(table[1][column("payoutId")], "");
    assert_eq!(table[1][column("requestId")], format!("settlement-{new}"));
    assert_eq!(table[1][column("bankAccountLast4")], "");
    assert_eq!(
        table[1][column("accountRegistration")],
        registration_of(&service, new).await.to_string()
    );
    assert_eq!(table[2][column("paymentId")], old.to_string());
    assert_eq!(table[2][column("prepared")], "false");
    assert_eq!(table[2][column("bankAccountLast4")], "00-1");
}

#[tokio::test]
async fn the_count_of_an_export_counts_a_payment_of_either_sender_once() {
    let service = started().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let old = sent_by_the_old_sender(&service, &merchant).await;
    sqlx::query("INSERT INTO payout_preparation (payment_id) VALUES ($1)")
        .bind(old)
        .execute(service.database.pool())
        .await
        .unwrap();
    prepared(&service, &merchant).await;
    let paid = prepared(&service, &merchant).await;
    the_ledger_answers(&service, proof_of(&service, paid, "101")).await;
    let store = PgStore::new(
        service.database.clone(),
        Default::default(),
        Default::default(),
        Default::default(),
    );

    for (status, payouts) in [
        (PayoutStatus::Unconfirmed, 2),
        (PayoutStatus::Paid, 1),
        (PayoutStatus::Refused, 0),
        (PayoutStatus::NeedsReview, 0),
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
            i64::try_from(payments_of(&listed).len()).unwrap(),
            payouts,
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn without_a_prepared_payout_the_lists_answer_as_before_with_new_fields_only() {
    let service = started().await;
    let merchant = service
        .merchant_with_account(OLD_ACCOUNT.0, OLD_ACCOUNT.1)
        .await;
    let first = sent_by_the_old_sender(&service, &merchant).await;
    let second = sent_by_the_old_sender(&service, &merchant).await;
    let (payout, requested_at): (i64, String) = sqlx::query_as(
        "SELECT payout.payout_id, \
             to_char(payout.requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         FROM payout JOIN payout_payment USING (payout_id) WHERE payment_id = $1",
    )
    .bind(second)
    .fetch_one(service.database.pool())
    .await
    .unwrap();

    let staff = listed(&service, "status=UNCONFIRMED&size=1").await;
    assert_eq!(payments_of(&staff), [second], "{staff}");
    assert_eq!(staff["nextBefore"], json!(payout), "{staff}");
    let row = staff["payouts"][0].as_object().unwrap();
    let mut names: Vec<&str> = row.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "accountRegistration",
            "acknowledgedAt",
            "amount",
            "answeredAt",
            "attempt",
            "bankAccountNumber",
            "bankName",
            "lastAttempt",
            "merchantId",
            "outcome",
            "paymentId",
            "paymentStatus",
            "payoutId",
            "payoutStatus",
            "prepared",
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
        ("payoutStatus", json!("UNCONFIRMED")),
        ("paymentStatus", json!("PAID")),
        ("lastAttempt", json!(true)),
        ("answeredAt", Value::Null),
        ("prepared", json!(false)),
        ("accountRegistration", Value::Null),
        ("transactionNumber", Value::Null),
        ("returnNumber", Value::Null),
    ] {
        assert_eq!(row[name], expected, "{name} of {staff}");
    }
    assert_eq!(row["requestId"], format!("settlement-{second}"), "{staff}");
    assert_eq!(row["requestedAt"], requested_at.as_str(), "{staff}");
    assert!(row["publicId"].is_string(), "{staff}");
    let older = listed(
        &service,
        &format!("status=UNCONFIRMED&size=1&before={payout}"),
    )
    .await;
    assert_eq!(payments_of(&older), [first], "{older}");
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
            "payoutStatus": "UNCONFIRMED",
            "notPaidReason": "PAYOUT_UNCONFIRMED",
            "returned": false,
            "refusalCode": null,
            "requestedAt": requested_at,
            "answeredAt": null,
            "payments": [{"paymentId": second, "publicId": null, "attempt": 1}],
        }),
        "{own}"
    );

    let (status, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{unpaid}");
    for waiting in unpaid["payments"].as_array().unwrap() {
        assert_eq!(waiting["payoutPrepared"], false, "{waiting}");
        assert!(waiting["payoutId"].is_i64(), "{waiting}");
        assert_eq!(waiting["payoutStatus"], "UNCONFIRMED", "{waiting}");
    }
    assert_eq!(unpaid["payments"].as_array().unwrap().len(), 2, "{unpaid}");
}
