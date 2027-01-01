mod support;

use payment_service::adapter::persistence::{PAYMENT_BOOKS, UNPAID_COUNTED};
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use support::Payment;

const WRITTEN: &str = include_str!("fixtures/answers_of_mixed_payments.json");
const PRICE: i64 = 10_000;
const CHANGES_WITH_THE_CLOCK: [&str; 8] = [
    "createdAt",
    "waitingSeconds",
    "timestamp",
    "expiresAt",
    "lastCheckedAt",
    "concludedAt",
    "publicId",
    "refundId",
];
const MOVED_MONEY: [&str; 4] = [
    "PAID",
    "PAID_DESPITE_REFUSAL",
    "CLOSED_AS_PAID",
    "CLOSED_BUT_PAID",
];

const QUOTED: &str = "payout_started_at = '2026-12-02T00:00Z', payout_owed = 9700, payout_offset = 0, \
     payout_fee = 300, payout_quote = 1";
const RECORDED: &str = "payout_started_at = '2026-12-02T00:00Z', payout_owed = 9700, payout_offset = 0, \
     payout_fee = 300, payout_quote = 1, payout_posted_at = '2026-12-02T00:01Z'";
const ALL_OFFSET: &str = "payout_started_at = '2026-12-02T00:00Z', payout_owed = 9700, payout_offset = 9700, \
     payout_fee = 300, payout_quote = 1, payout_posted_at = '2026-12-02T00:01Z'";
const RECORDED_AFTER_A_REFUND: &str = "payout_started_at = '2026-12-02T00:00Z', payout_owed = 5820, \
     payout_offset = 0, payout_fee = 180, payout_quote = 1, payout_posted_at = '2026-12-02T00:01Z'";

#[derive(Clone, Copy)]
enum Batch {
    Open,
    Refused,
    MovedAndNotSettled,
    Settled,
    ReturnedBeforeItSettled,
    Returned,
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    status: &'static str,
    refunded: i64,
    after_payout: bool,
    payout: Option<&'static str>,
    prepared: bool,
    old_payouts: &'static [&'static str],
    batches: &'static [Batch],
}

const fn of(name: &'static str, status: &'static str) -> Case {
    Case {
        name,
        status,
        refunded: 0,
        after_payout: false,
        payout: None,
        prepared: false,
        old_payouts: &[],
        batches: &[],
    }
}

const fn by_batches(name: &'static str, status: &'static str, batches: &'static [Batch]) -> Case {
    Case {
        payout: Some(RECORDED),
        prepared: true,
        batches,
        ..of(name, status)
    }
}

const fn by_old_payouts(name: &'static str, old_payouts: &'static [&'static str]) -> Case {
    Case {
        payout: Some(RECORDED),
        old_payouts,
        ..of(name, "SETTLED")
    }
}

const CASES: [Case; 26] = [
    of("requested", "REQUESTED"),
    of("failed", "FAILED"),
    of("not-started", "PAID"),
    Case {
        refunded: 4_000,
        ..of("partly-refunded", "PAID")
    },
    Case {
        refunded: PRICE,
        ..of("refunded-whole", "PAID")
    },
    Case {
        payout: Some(QUOTED),
        prepared: true,
        ..of("quoted", "PAID")
    },
    by_batches("recorded", "PAID", &[]),
    Case {
        payout: Some(RECORDED),
        ..of("outside-the-batches", "PAID")
    },
    Case {
        payout: Some(ALL_OFFSET),
        prepared: true,
        ..of("offset-whole", "SETTLED")
    },
    by_batches("in-an-open-batch", "PAID", &[Batch::Open]),
    by_batches(
        "moved-and-not-settled",
        "PAID",
        &[Batch::MovedAndNotSettled],
    ),
    by_batches("paid-out", "SETTLED", &[Batch::Settled]),
    by_batches("returned", "SETTLED", &[Batch::Returned]),
    by_batches(
        "returned-before-it-settled",
        "PAID",
        &[Batch::ReturnedBeforeItSettled],
    ),
    by_batches("paid-again", "SETTLED", &[Batch::Returned, Batch::Settled]),
    by_batches("leaving-again", "SETTLED", &[Batch::Returned, Batch::Open]),
    by_batches(
        "returned-twice",
        "SETTLED",
        &[Batch::Returned, Batch::Returned],
    ),
    by_batches("refused-by-the-bank", "PAID", &[Batch::Refused]),
    by_batches(
        "paid-after-a-refusal",
        "SETTLED",
        &[Batch::Refused, Batch::Settled],
    ),
    by_old_payouts("old-payout", &["PAID"]),
    by_old_payouts("old-payout-after-a-refusal", &["REFUSED", "PAID"]),
    by_old_payouts("old-payout-closed-but-paid", &["CLOSED_BUT_PAID", "PAID"]),
    Case {
        refunded: 4_000,
        payout: Some(RECORDED_AFTER_A_REFUND),
        old_payouts: &["PAID"],
        ..of("old-payout-after-a-refund", "SETTLED")
    },
    Case {
        refunded: 4_000,
        after_payout: true,
        ..by_batches("refunded-after-its-payout", "SETTLED", &[Batch::Settled])
    },
    of("settled-without-a-record", "SETTLED"),
    by_batches("settled-and-in-no-batch", "SETTLED", &[]),
];

fn session(place: usize) -> String {
    format!("cs_{place:032x}")
}

async fn execute(service: &Payment, sql: String) {
    sqlx::raw_sql(AssertSqlSafe(sql.clone()))
        .execute(service.database.pool())
        .await
        .unwrap_or_else(|failed| panic!("{failed}: {sql}"));
}

struct Seeder<'a> {
    service: &'a Payment,
    merchant: &'a str,
    batches: i32,
}

impl Seeder<'_> {
    async fn seed(&mut self, place: usize, case: &Case) -> i64 {
        let Self {
            service, merchant, ..
        } = self;
        let (name, status) = (case.name, case.status);
        let session = session(place);
        let received = matches!(status, "PAID" | "SETTLED");
        let id: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
               fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, settled_at) \
             SELECT '{session}', 7, {merchant}, {PRICE}, 300, 300, 9700, '{status}', asked, \
               CASE WHEN {received} THEN asked + interval '1 second' END, \
               CASE WHEN '{status}' = 'SETTLED' THEN asked + interval '2 days' END \
             FROM (SELECT '2026-12-01T00:00Z'::timestamptz + interval '1 hour' * {place} AS asked) at \
             RETURNING payment_id"
        )))
        .fetch_one(service.database.pool())
        .await
        .unwrap();
        execute(
            service,
            format!(
                "INSERT INTO checkout_session (session_id, merchant_id, order_id, order_name, amount, \
                   return_url, created_at, expires_at) \
                 VALUES ('{session}', {merchant}, 'order-{name}', 'Coffee', {PRICE}, \
                   'https://shop.example/done', now(), now() + interval '1 hour'); \
                 UPDATE payment SET order_id = 'order-{name}' WHERE payment_id = {id}"
            ),
        )
        .await;
        if case.refunded > 0 {
            let (amount, after) = (case.refunded, case.after_payout);
            execute(
                service,
                format!(
                    "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
                       merchant_share, reason, requester_kind, requester, refund_status, requested_at, \
                       concluded_at, ledger_attempts, line_mode, asked_after_payout, after_payout, ledger_entry_key) \
                     VALUES ({id}, {merchant}, 7, 'refund-{name}', {amount}, {amount} * 3 / 100, \
                       {amount} - {amount} * 3 / 100, 'DUPLICATE', 'STAFF', 'kim', 'SUCCEEDED', \
                       '2026-12-05T00:00Z', '2026-12-05T00:01Z', 1, 'LEDGER', {after}, {after}, 'refund-{name}'); \
                     UPDATE payment SET refunded_amount = {amount}, refunded_fee = {amount} * 3 / 100, \
                       refund_count = 1 WHERE payment_id = {id}"
                ),
            )
            .await;
        }
        if let Some(payout) = case.payout {
            execute(
                service,
                format!("UPDATE payment SET {payout} WHERE payment_id = {id}"),
            )
            .await;
        }
        if case.prepared {
            execute(
                service,
                format!(
                    "INSERT INTO payout_preparation (payment_id, batch_source) VALUES ({id}, 'QUOTE')"
                ),
            )
            .await;
        }
        for (attempt, became) in case.old_payouts.iter().enumerate() {
            let attempt = attempt + 1;
            execute(
                service,
                format!(
                    "INSERT INTO old_payout (payout_id, public_id, request_id, payment_id, attempt, merchant_id, \
                       amount, bank_name, bank_account_number, payout_status, requested_at, answered_at, \
                       acknowledged_at, closed_without_the_bank) \
                     SELECT {id} * 10 + {attempt}, ('01920000-0000-7000-9000-' || lpad(({id} * 10 + {attempt})::text, 12, '0'))::uuid, 'settlement-{name}-{attempt}', {id}, {attempt}, \
                       {merchant}, payout_owed, 'KB', '110-1', '{became}', \
                       '2026-12-02T00:00Z'::timestamptz + interval '1 minute' * {id}, \
                       '2026-12-02T12:00Z', '2026-12-02T13:00Z', false \
                     FROM payment WHERE payment_id = {id}"
                ),
            )
            .await;
        }
        for batch in case.batches {
            self.batch(id, *batch).await;
        }
        id
    }

    async fn batch(&mut self, payment: i64, batch: Batch) {
        self.batches += 1;
        let number = self.batches;
        let merchant = self.merchant;
        execute(
            self.service,
            format!(
                "WITH made AS (INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, \
                   made_at, linked_to, linked_payments, linked_amount, linked_at) \
                 SELECT '01920000-0000-7000-8000-{number:012}', {merchant}, date '2026-11-01' + {number}, \
                   payout_owed - payout_offset, 1, '2026-12-03T00:00Z'::timestamptz + interval '1 minute' * {number}, \
                   payment_id, 1, payout_owed - payout_offset, '2026-12-03T01:00Z' \
                 FROM payment WHERE payment_id = {payment} RETURNING batch_id) \
                 INSERT INTO payout_batch_payment (batch_id, payment_id) SELECT batch_id, {payment} FROM made"
            ),
        )
        .await;
        let moved = format!(
            "outcome = 'MOVED', concluded_at = '2026-12-03T02:00Z', transaction_number = {number} * 10"
        );
        let settled = format!(
            "settled_to = {payment}, settled_payments = 1, settled_at = '2026-12-03T03:00Z'"
        );
        let returned = format!("return_number = {number} * 10 + 1");
        let became = match batch {
            Batch::Open => return,
            Batch::Refused => "outcome = 'REFUSED', concluded_at = '2026-12-03T02:00Z'".to_owned(),
            Batch::MovedAndNotSettled => moved,
            Batch::Settled => format!("{moved}, {settled}"),
            Batch::ReturnedBeforeItSettled => format!("{moved}, {returned}"),
            Batch::Returned => format!("{moved}, {settled}, {returned}"),
        };
        execute(
            self.service,
            format!(
                "UPDATE payout_batch SET {became} WHERE batch_id = '01920000-0000-7000-8000-{number:012}'"
            ),
        )
        .await;
    }
}

fn without_what_changes(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for name in CHANGES_WITH_THE_CLOCK {
                if let Some(changing) = fields.get_mut(name).filter(|value| !value.is_null()) {
                    *changing = json!(format!("{{{name}}}"));
                }
            }
            fields.values_mut().for_each(without_what_changes);
        }
        Value::Array(items) => items.iter_mut().for_each(without_what_changes),
        _ => {}
    }
}

fn file_without_what_changes(text: &str) -> Value {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.split(',').collect::<Vec<_>>());
    let names = lines.next().unwrap();
    let changing: Vec<bool> = names
        .iter()
        .map(|name| CHANGES_WITH_THE_CLOCK.contains(&name.trim_matches('"')))
        .collect();
    let rows = lines.map(|cells| {
        assert_eq!(cells.len(), names.len(), "{cells:?}");
        cells
            .iter()
            .zip(&changing)
            .filter(|(_, changing)| !**changing)
            .map(|(cell, _)| *cell)
            .collect::<Vec<_>>()
            .join(",")
    });
    json!(
        std::iter::once(names.join(","))
            .chain(rows)
            .collect::<Vec<_>>()
    )
}

async fn answer(service: &Payment, path: &str) -> Value {
    let response = service
        .client()
        .get(format!("{}{path}", service.service))
        .header("x-jaypay-staff", "manager-kim")
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let text = response.text().await.unwrap();
    let body = match serde_json::from_str::<Value>(&text) {
        Ok(mut body) => {
            without_what_changes(&mut body);
            body
        }
        Err(_) => file_without_what_changes(&text),
    };
    json!({"ask": path, "status": status, "body": body})
}

async fn whole_refund(service: &Payment, name: &str, payment: i64) -> Value {
    let (status, mut body) = service
        .send(
            service
                .client()
                .post(format!("{}/payments/{payment}/refunds", service.service))
                .header("x-jaypay-staff", "manager-kim")
                .header("idempotency-key", format!("whole-{name}"))
                .json(&json!({"reason": "REQUESTED_BY_CUSTOMER", "memo": "Asked for by the payer", "reference": "CASE-1"})),
        )
        .await;
    without_what_changes(&mut body);
    json!({"ask": format!("refund what is left of {name}"), "status": status.as_u16(), "refundStatus": body["refundStatus"],
           "error": body["error"], "afterPayout": body["afterPayout"], "amount": body["amount"]})
}

async fn rows(service: &Payment, name: &str, sql: &str) -> Value {
    let mut read: Vec<Value> = {
        let query = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT to_jsonb(read) FROM ({sql}) read"
        )));
        let query = if name == "books" {
            query.bind(MOVED_MONEY).bind(5_i32)
        } else {
            query
        };
        query.fetch_all(service.database.pool()).await.unwrap()
    };
    read.sort_by_key(Value::to_string);
    json!({"ask": name, "rows": read})
}

#[tokio::test(flavor = "multi_thread")]
async fn payments_of_every_kind_side_by_side_are_answered_listed_and_added_up_as_written() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("jaybank", "100-1").await;
    let mut seeder = Seeder {
        service: &service,
        merchant: &merchant,
        batches: 0,
    };
    let mut payments = Vec::new();
    for (place, case) in CASES.iter().enumerate() {
        payments.push((case.name, seeder.seed(place, case).await));
    }

    let of_the_merchant = format!("/merchants/{merchant}");
    let period = "from=2026-12-01T00:00:00Z&to=2026-12-08T00:00:00Z";
    let mut asks = vec![
        format!("{of_the_merchant}/payments"),
        format!("{of_the_merchant}/payments/summary"),
        format!("{of_the_merchant}/payments/summary?{period}"),
        format!("{of_the_merchant}/statistics?{period}&unit=DAY"),
        format!("{of_the_merchant}/statement?{period}"),
        format!("{of_the_merchant}/payouts"),
        format!("{of_the_merchant}/reconciliation"),
        format!("{of_the_merchant}/refunds"),
        "/payment/history/7".to_owned(),
        "/payment/normal-status".to_owned(),
        "/settlement/unpaid-payments".to_owned(),
        "/settlement/unpaid-payments/export".to_owned(),
        "/settlement/negative-balances".to_owned(),
    ];
    for status in ["REQUESTED", "PAID", "FAILED", "SETTLED"] {
        asks.push(format!("{of_the_merchant}/payments?status={status}"));
    }
    for status in ["UNCONFIRMED", "PAID", "REFUSED", "CLOSED_BUT_PAID"] {
        asks.push(format!("/settlement/payouts?status={status}"));
        asks.push(format!("/settlement/payouts/export?status={status}"));
    }
    asks.extend(
        CASES
            .iter()
            .enumerate()
            .map(|(place, _)| format!("/payment/checkout/{}", session(place))),
    );

    let mut answers = Vec::new();
    for ask in &asks {
        answers.push(answer(&service, ask).await);
    }
    answers.push(rows(&service, "books", PAYMENT_BOOKS).await);
    answers.push(rows(&service, "unpaid", UNPAID_COUNTED).await);
    for (name, payment) in &payments {
        answers.push(whole_refund(&service, name, *payment).await);
    }

    if let Ok(path) = std::env::var("WRITE_ANSWERS") {
        std::fs::write(path, serde_json::to_string_pretty(&answers).unwrap() + "\n").unwrap();
        return;
    }
    let written: Vec<Value> = serde_json::from_str(WRITTEN).unwrap();
    for (answer, written) in answers.iter().zip(&written) {
        assert_eq!(answer, written);
    }
    assert_eq!(answers.len(), written.len());
}
