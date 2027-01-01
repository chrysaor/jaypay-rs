mod support;

use payment_service::application::SettlementRun;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use support::{Payment, Postgres, admission_of, payment, request_id};

const STAFF: &str = "operator-kim";
const LAST_MIGRATION_OF_0_22_0: i64 = 55;
const A_MEMBER_0_22_0_ENROLLED: i64 = 880_022;
const FEE_RATE_OF_BEFORE: i64 = 180;
const ENROLL_OF_0_22_0: &str = "WITH enrolled AS ( \
         INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
         VALUES ($1, $2, 'ACTIVE') ON CONFLICT (merchant_id) DO NOTHING \
         RETURNING merchant_id) \
     INSERT INTO merchant_term_change \
         (merchant_id, term, value_before, value_after, reason_code, reason) \
     SELECT enrolled.merchant_id, change.term, NULL, change.value_after, 'ENROLLED', \
         'Enrolled by its first payment or checkout session at the default fee rate of payment-service' \
     FROM enrolled, unnest(ARRAY['FEE_RATE', 'STATUS'], ARRAY[$2::text, 'ACTIVE']) WITH ORDINALITY \
         AS change(term, value_after, position) \
     ORDER BY change.position";
const A_PAID_PAYMENT_0_22_0_HELD: &str = "INSERT INTO payment (request_id, request_membership_id, \
     franchise_id, request_price, fee_rate_basis_points, fee, payout, payment_status, requested_at, \
     approved_at, settlement_hold, settlement_held_at) \
     VALUES ($1, 7, $2, 10000, $3, 180, 9820, 'PAID', now(), now(), $4, now()) RETURNING payment_id";

async fn reasons(service: &Payment) -> Vec<(i64, String)> {
    let (status, body) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|waiting| {
            (
                waiting["paymentId"].as_i64().unwrap(),
                waiting["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

async fn holds(service: &Payment) -> Vec<(Option<String>, bool)> {
    sqlx::query_as(
        "SELECT settlement_hold, settlement_held_at IS NOT NULL FROM payment ORDER BY payment_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn the_admission_is_gone_as_for_a_merchant_of_0_22_0(service: &Payment, merchant: &str) {
    for table in ["first_payout_account", "merchant_admission"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE merchant_id = $1"
        )))
        .bind(merchant.parse::<i64>().unwrap())
        .execute(service.database.pool())
        .await
        .unwrap();
    }
}

async fn waits(service: &Payment) -> Vec<(String, String)> {
    sqlx::query_as("SELECT merchant_id::text, reason FROM payout_batch_wait ORDER BY merchant_id")
        .fetch_all(service.database.pool())
        .await
        .unwrap()
}

fn account_lookups_of(service: &Payment, merchant: &str) -> usize {
    service.jaypay.with(|ledger| {
        ledger
            .account_lookups
            .iter()
            .filter(|asked| asked.as_str() == merchant)
            .count()
    })
}

#[tokio::test]
async fn a_payment_0_22_0_held_for_the_account_waits_for_the_admission_and_is_paid_at_the_fee_rate_of_before()
 {
    let postgres = Postgres::start().await;
    let mut of_0_22_0 = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(LAST_MIGRATION_OF_0_22_0, &mut of_0_22_0)
        .await
        .unwrap();
    sqlx::query(ENROLL_OF_0_22_0)
        .bind(A_MEMBER_0_22_0_ENROLLED)
        .bind(FEE_RATE_OF_BEFORE)
        .execute(&mut of_0_22_0)
        .await
        .unwrap();
    let mut held = Vec::new();
    for hold in ["NO_BANK_ACCOUNT", "BANK_ACCOUNT_NOT_VALID"] {
        let payment_id: i64 = sqlx::query_scalar(A_PAID_PAYMENT_0_22_0_HELD)
            .bind(request_id())
            .bind(A_MEMBER_0_22_0_ENROLLED)
            .bind(FEE_RATE_OF_BEFORE)
            .bind(hold)
            .fetch_one(&mut of_0_22_0)
            .await
            .unwrap();
        held.push(payment_id);
    }
    of_0_22_0.close().await.unwrap();

    let service = Payment::start_on(postgres).await;

    assert_eq!(holds(&service).await, [(None, false), (None, false)]);
    let member = A_MEMBER_0_22_0_ENROLLED.to_string();
    service.jaypay.with(|ledger| {
        ledger.corporate.insert(member.clone());
    });
    service
        .jaypay
        .registers_account(&member, "Shinhan", "110-of-before");

    service.settle().await;

    assert_eq!(account_lookups_of(&service, &member), 0);
    assert_eq!(service.jaypay.landed(), 0);
    assert_eq!(service.count("SELECT count(*) FROM payout_batch").await, 0);
    assert_eq!(holds(&service).await, [(None, false), (None, false)]);
    assert_eq!(
        reasons(&service).await,
        [
            (held[0], "MERCHANT_SWITCHED_OFF".to_owned()),
            (held[1], "MERCHANT_SWITCHED_OFF".to_owned())
        ]
    );

    sqlx::query(
        "UPDATE payment SET settlement_hold = 'NO_BANK_ACCOUNT', settlement_held_at = now() \
         WHERE payment_id = $1",
    )
    .bind(held[0])
    .execute(service.database.pool())
    .await
    .unwrap();
    service.settle().await;
    assert_eq!(service.jaypay.landed(), 0);
    assert_eq!(
        reasons(&service).await,
        [
            (held[0], "MERCHANT_SWITCHED_OFF".to_owned()),
            (held[1], "MERCHANT_SWITCHED_OFF".to_owned())
        ]
    );

    let (status, admitted) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::OK, "{admitted}");
    assert_eq!(admitted["feeRateBasisPoints"], FEE_RATE_OF_BEFORE);

    service.settle().await;

    for payment_id in held {
        assert_eq!(service.status_of(payment_id).await, "SETTLED");
    }
    assert_eq!(service.jaypay.sent(), ["110-of-before:19640 SUCCEEDED"]);
    assert_eq!(holds(&service).await, [(None, false), (None, false)]);
    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn a_hold_for_the_account_0_22_0_writes_beside_this_release_is_read_as_no_hold_and_the_payment_is_paid()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let mut written = Vec::new();
    for hold in ["NO_BANK_ACCOUNT", "BANK_ACCOUNT_NOT_VALID"] {
        let payment_id = service.paid(&merchant, 9700).await;
        sqlx::query(
            "UPDATE payment SET settlement_hold = $2, settlement_held_at = now() WHERE payment_id = $1",
        )
        .bind(payment_id)
        .bind(hold)
        .execute(service.database.pool())
        .await
        .unwrap();
        written.push(payment_id);
    }

    assert_eq!(
        reasons(&service).await,
        [
            (written[0], "NOT_TRIED".to_owned()),
            (written[1], "NOT_TRIED".to_owned())
        ]
    );
    let (status, listed) = service
        .get(&format!("/merchants/{merchant}/payments"))
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    for shown in listed["payments"].as_array().unwrap() {
        assert_eq!(shown["unpaidReason"], "NOT_TRIED", "{listed}");
    }

    service.settle().await;

    for payment_id in written {
        assert_eq!(service.status_of(payment_id).await, "SETTLED");
    }
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.count("SELECT payments FROM payout_batch").await, 2);
    assert_eq!(holds(&service).await, [(None, false), (None, false)]);
    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn an_account_banking_lost_sets_no_hold_and_the_run_reports_it_until_the_account_is_back() {
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let payment_id = service.paid(&merchant, 9700).await;
    service.the_next_payout_day_begins().await;

    let run = service.run_the_batches().await;

    assert_eq!(run, SettlementRun::AccountsUnanswered);
    assert_eq!(
        waits(&service).await,
        [(merchant.clone(), "ACCOUNT_NOT_REGISTERED".to_owned())]
    );
    assert_eq!(service.jaypay.landed(), 0);
    assert_eq!(service.count("SELECT count(*) FROM payout_batch").await, 0);
    assert_eq!(service.status_of(payment_id).await, "PAID");
    assert_eq!(holds(&service).await, [(None, false)]);
    assert_eq!(
        reasons(&service).await,
        [(payment_id, "NOT_TRIED".to_owned())]
    );

    service
        .jaypay
        .registers_account(&merchant, "Shinhan", "110-back");
    let run = service.settle_today().await;

    assert_eq!(run, SettlementRun::PaidOut);
    assert_eq!(service.status_of(payment_id).await, "SETTLED");
    assert_eq!(service.jaypay.landed_on("110-back").len(), 1);
    assert_eq!(waits(&service).await, []);
    assert_eq!(holds(&service).await, [(None, false)]);
}

#[derive(Clone, Copy, Debug)]
enum NotPaid {
    WithoutAnAdmission,
    SwitchedOff,
}

impl NotPaid {
    const BOTH: [NotPaid; 2] = [NotPaid::WithoutAnAdmission, NotPaid::SwitchedOff];

    async fn switch(service: &Payment, merchant: &str, status: &str) {
        let (answered, body) = service
            .change_merchant(
                &format!("/merchants/{merchant}"),
                &format!(r#"{{"feeRateBasisPoints":300,"merchantStatus":"{status}"}}"#),
            )
            .await;
        assert_eq!(answered, StatusCode::OK, "{body}");
    }

    async fn begins(self, service: &Payment, merchant: &str) {
        match self {
            NotPaid::WithoutAnAdmission => {
                the_admission_is_gone_as_for_a_merchant_of_0_22_0(service, merchant).await
            }
            NotPaid::SwitchedOff => Self::switch(service, merchant, "SUSPENDED").await,
        }
    }

    async fn ends(self, service: &Payment, merchant: &str) {
        match self {
            NotPaid::WithoutAnAdmission => {
                let (status, admitted) = service.admit(merchant, admission_of(merchant)).await;
                assert_eq!(status, StatusCode::OK, "{admitted}");
            }
            NotPaid::SwitchedOff => Self::switch(service, merchant, "ACTIVE").await,
        }
    }
}

struct Sent {
    service: Payment,
    merchant: String,
    payment: i64,
    batch: String,
}

impl Sent {
    async fn to_a_bank_that(sets: impl FnOnce(&mut support::jaypay::Ledger)) -> Self {
        let service = Payment::start().await;
        let merchant = service.merchant_with_account("jaybank", "100-1").await;
        let payment = service.paid(&merchant, 9700).await;
        service.jaypay.with(sets);
        service.settle().await;
        let batch = service.batch_of(payment).await;
        assert_eq!(service.status_of(payment).await, "PAID");
        assert_eq!(service.count("SELECT count(*) FROM payout_batch").await, 1);
        Self {
            service,
            merchant,
            payment,
            batch,
        }
    }

    async fn outcomes(&self) -> Vec<Option<String>> {
        sqlx::query_scalar("SELECT outcome FROM payout_batch ORDER BY made_at, batch_id")
            .fetch_all(self.service.database.pool())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_batch_the_bank_moved_is_settled_while_its_merchant_is_not_paid_and_goes_out_once() {
    for not_paid in NotPaid::BOTH {
        let sent = Sent::to_a_bank_that(|ledger| {
            ledger.processing_accounts.insert("100-1".to_owned());
        })
        .await;
        let service = &sent.service;
        assert_eq!(
            service.jaypay.sent(),
            ["100-1:9700 PENDING"],
            "{not_paid:?}"
        );
        not_paid.begins(service, &sent.merchant).await;
        service
            .jaypay
            .with(|ledger| ledger.the_bank_answers(&sent.batch, "SUCCEEDED"));

        service.settle().await;

        assert_eq!(
            service.status_of(sent.payment).await,
            "SETTLED",
            "{not_paid:?}"
        );
        assert_eq!(
            sent.outcomes().await,
            [Some("MOVED".to_owned())],
            "{not_paid:?}"
        );
        assert_eq!(service.jaypay.sent().len(), 1, "{not_paid:?}");
        assert_eq!(service.jaypay.landed(), 1, "{not_paid:?}");
        assert_eq!(reasons(service).await, [], "{not_paid:?}");
    }
}

#[tokio::test]
async fn a_batch_the_bank_refused_is_not_made_again_while_its_merchant_is_not_paid_and_is_paid_once_it_is()
 {
    for not_paid in NotPaid::BOTH {
        let sent = Sent::to_a_bank_that(|ledger| {
            ledger.refused_accounts.insert("100-1".to_owned());
        })
        .await;
        let service = &sent.service;
        assert_eq!(service.jaypay.sent(), ["100-1:9700 FAILED"], "{not_paid:?}");
        not_paid.begins(service, &sent.merchant).await;
        service
            .jaypay
            .with(|ledger| ledger.refused_accounts.clear());

        service.settle().await;
        service.settle().await;

        assert_eq!(
            sent.outcomes().await,
            [Some("REFUSED".to_owned())],
            "{not_paid:?}"
        );
        assert_eq!(service.jaypay.sent().len(), 1, "{not_paid:?}");
        assert_eq!(service.jaypay.landed(), 0, "{not_paid:?}");
        assert_eq!(
            service.status_of(sent.payment).await,
            "PAID",
            "{not_paid:?}"
        );
        assert_eq!(
            reasons(service).await,
            [(sent.payment, "MERCHANT_SWITCHED_OFF".to_owned())],
            "{not_paid:?}"
        );

        not_paid.ends(service, &sent.merchant).await;
        service.settle().await;

        assert_eq!(
            sent.outcomes().await,
            [Some("REFUSED".to_owned()), Some("MOVED".to_owned())],
            "{not_paid:?}"
        );
        assert_eq!(
            service.jaypay.sent(),
            ["100-1:9700 FAILED", "100-1:9700 SUCCEEDED"],
            "{not_paid:?}"
        );
        assert_eq!(
            service.status_of(sent.payment).await,
            "SETTLED",
            "{not_paid:?}"
        );
        assert_eq!(reasons(service).await, [], "{not_paid:?}");
    }
}

#[tokio::test]
async fn a_batch_the_bank_does_not_answer_is_asked_about_and_its_payment_stays_listed_while_its_merchant_is_not_paid()
 {
    for not_paid in NotPaid::BOTH {
        let sent = Sent::to_a_bank_that(|ledger| {
            ledger.silent_accounts.insert("100-1".to_owned());
        })
        .await;
        let service = &sent.service;
        not_paid.begins(service, &sent.merchant).await;
        let asked_before = service
            .jaypay
            .with(|ledger| ledger.batches_prepared.len() + ledger.batches_inquired.len());

        service.settle_once().await;

        let asked = service
            .jaypay
            .with(|ledger| ledger.batches_prepared.len() + ledger.batches_inquired.len());
        assert!(asked > asked_before, "{not_paid:?}");
        assert_eq!(sent.outcomes().await, [None], "{not_paid:?}");
        assert_eq!(service.jaypay.sent(), Vec::<String>::new(), "{not_paid:?}");
        assert_eq!(
            service.status_of(sent.payment).await,
            "PAID",
            "{not_paid:?}"
        );
        let listed = reasons(service).await;
        assert_eq!(listed.len(), 1, "{not_paid:?}");
        assert_eq!(listed[0].0, sent.payment, "{not_paid:?}");
    }
}

#[tokio::test]
async fn a_payout_whose_record_the_ledger_did_not_answer_keeps_its_permit_without_an_admission_and_is_paid_once_after_it()
 {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("jaybank", "100-1").await;
    let payment_id = service.paid(&merchant, 9700).await;
    service.jaypay.with(|ledger| ledger.records_lost = 1);
    service.the_next_payout_day_begins().await;
    service.run_the_batches().await;
    let permits = "SELECT count(*) FROM payout_effect_permit WHERE closed_at IS NULL";
    let open_before = service.count(permits).await;
    let asked_to_record = service.jaypay.payout_records().len();
    assert_eq!(asked_to_record, 1);
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(open_before, 1);
    the_admission_is_gone_as_for_a_merchant_of_0_22_0(&service, &merchant).await;

    service.settle().await;

    assert_eq!(service.jaypay.payout_records().len(), asked_to_record);
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(service.count(permits).await, open_before);
    assert_eq!(service.status_of(payment_id).await, "PAID");
    assert_eq!(
        reasons(&service).await,
        [(payment_id, "MERCHANT_SWITCHED_OFF".to_owned())]
    );

    let (status, admitted) = service.admit(&merchant, admission_of(&merchant)).await;
    assert_eq!(status, StatusCode::OK, "{admitted}");
    service.settle().await;

    assert_eq!(service.status_of(payment_id).await, "SETTLED");
    assert_eq!(service.jaypay.sent().len(), 1);
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.jaypay.confirmed_payouts(), [payment_id.to_string()]);
    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn a_payment_of_a_merchant_without_an_admission_is_refunded_to_the_payer_as_before() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.merchant().await;
    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "4000"))
        .await;
    assert_eq!(paid["paymentStatus"], "PAID", "{paid}");
    assert_eq!(service.jaypay.balance(&payer), 6_000);
    the_admission_is_gone_as_for_a_merchant_of_0_22_0(&service, &merchant).await;

    let (status, refund) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payments/{}/refunds",
                    service.service, paid["paymentId"]
                ))
                .header("x-jaypay-staff", STAFF)
                .header("Idempotency-Key", request_id())
                .json(&json!({
                    "amount": 4000,
                    "reason": "FRAUDULENT",
                    "memo": "The payer reported the card stolen",
                    "reference": "TICKET-1093"
                })),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["refundStatus"], "SUCCEEDED", "{refund}");
    assert_eq!(service.jaypay.balance(&payer), 10_000);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payment WHERE refunded_amount = request_price")
            .await,
        1
    );
    service.settle().await;
    assert_eq!(service.jaypay.landed(), 0);
}
