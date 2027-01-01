mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use support::{Money, Postgres};

const THE_RELEASE_BEFORE_THE_CHECK: i64 = 116;
const THE_CHECK_OF_THE_OBLIGATIONS: i64 = 117;
const REFUSED_AS: &str = "OLD_PAYOUT_WITHOUT_AN_OBLIGATION";
const RUNBOOK_OF_0_23_0: &str = "https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/payout-obligation-unproven.md";
const APPLIED: &str = "SELECT max(version) FROM _sqlx_migrations WHERE success";
const KEPT: &str = "SELECT jsonb_build_array( \
     (SELECT coalesce(jsonb_agg(to_jsonb(entry) ORDER BY entry_key), '[]') FROM ledger_entry entry), \
     (SELECT coalesce(jsonb_agg(to_jsonb(obligation) ORDER BY entry_key), '[]') FROM payout_obligation obligation), \
     (SELECT coalesce(jsonb_agg(to_jsonb(unproven) ORDER BY entry_key), '[]') FROM payout_obligation_unproven unproven))::text";
const A_PAYOUT_WITH_ITS_OBLIGATION: &str = "\
    INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:71', now()); \
    INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
      offset_kept, sent, provenance) \
    VALUES (71, 'payment-71-decrease', 'payout:71', 5, 3000, 0, 3000, 'VERIFIED_LEGACY')";
const A_PAYOUT_WITHOUT_AN_OBLIGATION: &str =
    "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:72', now())";
const A_PAYOUT_KEPT_APART: &str = "\
    INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:not-a-number', now()); \
    INSERT INTO payout_obligation_unproven (entry_key, reason) \
    VALUES ('payout:not-a-number', 'KEY_NOT_OF_A_PAYMENT')";

async fn of_the_release_before(held: &[&'static str]) -> (Postgres, PgConnection) {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE_THE_CHECK, &mut connection)
        .await
        .unwrap();
    for rows in held {
        sqlx::raw_sql(*rows).execute(&mut connection).await.unwrap();
    }
    (postgres, connection)
}

async fn read(connection: &mut PgConnection, query: &'static str) -> String {
    sqlx::query_scalar(query)
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn applied(connection: &mut PgConnection) -> i64 {
    sqlx::query_scalar(APPLIED)
        .fetch_one(connection)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_with_a_payout_that_has_no_obligation_is_refused_and_left_as_it_is() {
    for (held, counted) in [
        (A_PAYOUT_WITHOUT_AN_OBLIGATION, "1 payouts"),
        (A_PAYOUT_KEPT_APART, "1 payouts"),
    ] {
        let (postgres, mut connection) =
            of_the_release_before(&[A_PAYOUT_WITH_ITS_OBLIGATION, held]).await;
        let before = read(&mut connection, KEPT).await;

        let refused = postgres
            .migrations()
            .run(&mut connection)
            .await
            .expect_err("a payout without an obligation was taken")
            .to_string();

        assert!(refused.contains(REFUSED_AS), "{refused}");
        assert!(refused.contains(counted), "{refused}");
        assert!(refused.contains("Nothing was changed"), "{refused}");
        assert!(refused.contains(RUNBOOK_OF_0_23_0), "{refused}");
        assert_eq!(read(&mut connection, KEPT).await, before, "{held}");
        assert_eq!(applied(&mut connection).await, THE_RELEASE_BEFORE_THE_CHECK);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_whose_payouts_all_have_an_obligation_passes_and_keeps_the_table_0_23_0_reads() {
    let (postgres, mut connection) = of_the_release_before(&[A_PAYOUT_WITH_ITS_OBLIGATION]).await;
    let before = read(&mut connection, KEPT).await;

    postgres.migrations().run(&mut connection).await.unwrap();

    assert!(applied(&mut connection).await >= THE_CHECK_OF_THE_OBLIGATIONS);
    assert_eq!(read(&mut connection, KEPT).await, before);
    sqlx::raw_sql(
        "INSERT INTO refund_line_unproven (entry_key, payment_id, reason) VALUES \
           ('refund:71:1', 71, 'PAYOUT_WITHOUT_AN_OBLIGATION'), \
           ('refund:71:2', 71, 'COMMAND_RECORDED_OTHERWISE')",
    )
    .execute(&mut connection)
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_second_transfer_of_a_payout_is_claimed_and_no_payout_is_counted_as_unproven() {
    let money = Money::start().await;

    let (status, answer) = money
        .post_json(
            "/ledger/bank-claims/paid-twice",
            &json!({"requestId": "payout-a", "paymentId": "71", "merchantId": "5", "amount": 3000})
                .to_string(),
        )
        .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    let metrics = jaypay_common::metrics::Metrics::default();
    money_service::adapter::metrics::GaveUpGauges::new(&metrics)
        .read(money.database.pool())
        .await
        .unwrap();
    let text = metrics.encode();
    assert!(text.contains("jaypay_refund_lines_unproven"), "{text}");
    assert!(
        !text.contains("jaypay_payout_obligations_unproven"),
        "{text}"
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_command WHERE operation = $1",
                "BANK_CLAIM_PAID_TWICE"
            )
            .await,
        0
    );
}
