mod support;

use payment_service::adapter::payment_reads;
use serde_json::Value;
use sqlx::{AssertSqlSafe, Connection, PgConnection};

use support::{Postgres, old_payouts as old};

const LAST_MIGRATION_OF_0_23_0: i64 = 84;
const READ_OF_0_23_0: &str =
    include_str!("fixtures/reads_before_the_handover_table_went/these_payments.sql");
const THE_CHECK_OF_THE_OLD_WORK: &str =
    include_str!("../migrations/0085_old_payouts_ended_before_0_24_0.sql");
const THE_METHOD_AND_THE_CURRENCY: &str =
    include_str!("../migrations/0087_payment_method_and_currency.sql");
const WITHOUT_ITS_MARK: &str = "OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK";
const HANDOVER_NOT_ENDED: &str = "OLD_PAYOUT_HANDOVER_NOT_ENDED";
const MOVED_MONEY: [&str; 4] = [
    "PAID",
    "PAID_DESPITE_REFUSAL",
    "CLOSED_AS_PAID",
    "CLOSED_BUT_PAID",
];
const KEPT: &str = "\
INSERT INTO old_payout \
SELECT kept.* FROM payout JOIN payout_payment USING (payout_id), \
  jsonb_populate_record(NULL::old_payout, to_jsonb(payout) \
    || jsonb_build_object('payment_id', payout_payment.payment_id, 'attempt', payout_payment.attempt)) kept \
WHERE payout_payment.payment_id = $1";
const CLAIMED_BY_0_22_0: &str = "\
INSERT INTO payout_preparation (payment_id, claimed_at, account_id, control_incarnation, obligation_revision) \
VALUES ($1, now(), 1, gen_random_uuid(), 1)";
const STARTED_BY_0_22_0: &str = "INSERT INTO payout_preparation (payment_id) VALUES ($1)";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Handover {
    None,
    Asked,
    Refused,
    Taken,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Prepared {
    Not,
    WithoutASource,
    ClaimedWithoutASource,
    As(&'static str),
}

async fn read(connection: &mut PgConnection, statement: &'static str, payment: i64) -> Value {
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT to_jsonb(read) FROM ({statement}) read"
    )))
    .bind(vec![payment])
    .bind(MOVED_MONEY)
    .fetch_one(connection)
    .await
    .unwrap()
}

fn of_the_columns_of_0_23_0(read: &Value) -> Value {
    let mut read = read.as_object().unwrap().clone();
    let in_the_ledger = read.remove("payout_in_the_ledger").unwrap() == Value::Bool(true);
    let recorded = in_the_ledger || read["payment_status"] == "SETTLED";
    read.insert("payout_recorded".to_owned(), Value::Bool(recorded));
    for added in ["in_a_batch", "batch_moved", "payment_method", "currency"] {
        assert!(read.remove(added).is_some(), "{added}");
    }
    Value::Object(read)
}

#[tokio::test]
async fn the_read_without_the_handover_table_answers_as_the_read_of_0_23_0_wherever_the_migration_passes()
 {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_OF_0_23_0).await;
    sqlx::raw_sql(THE_METHOD_AND_THE_CURRENCY)
        .execute(&mut connection)
        .await
        .unwrap();
    let mut accepted = Vec::new();

    for tried in [false, true] {
        for handover in [
            Handover::None,
            Handover::Asked,
            Handover::Refused,
            Handover::Taken,
        ] {
            for prepared in [
                Prepared::Not,
                Prepared::WithoutASource,
                Prepared::ClaimedWithoutASource,
                Prepared::As("QUOTE"),
                Prepared::As("RAISE"),
                Prepared::As("HANDOVER"),
            ] {
                let case = format!("tried {tried}, {handover:?}, {prepared:?}");
                let mut seeded = connection.begin().await.unwrap();
                let payment = old::payment(&mut seeded, 41, "PAID", old::Payout::WHOLE).await;
                if tried {
                    old::attempt(&mut seeded, payment, 1, "REFUSED").await;
                    sqlx::query(KEPT)
                        .bind(payment)
                        .execute(&mut *seeded)
                        .await
                        .unwrap();
                }
                match handover {
                    Handover::None => {}
                    Handover::Asked => old::handed_over(&mut seeded, payment, false, false).await,
                    Handover::Refused => old::handed_over(&mut seeded, payment, false, true).await,
                    Handover::Taken => old::handed_over(&mut seeded, payment, true, false).await,
                }
                match prepared {
                    Prepared::Not => {}
                    Prepared::WithoutASource | Prepared::ClaimedWithoutASource => {
                        sqlx::query(if prepared == Prepared::WithoutASource {
                            STARTED_BY_0_22_0
                        } else {
                            CLAIMED_BY_0_22_0
                        })
                        .bind(payment)
                        .execute(&mut *seeded)
                        .await
                        .unwrap();
                    }
                    Prepared::As(source) => old::prepared(&mut seeded, payment, source).await,
                }

                let of_0_23_0 = read(&mut seeded, READ_OF_0_23_0, payment).await;
                let of_this_release = of_the_columns_of_0_23_0(
                    &read(&mut seeded, payment_reads::THESE, payment).await,
                );
                let refused = sqlx::raw_sql(THE_CHECK_OF_THE_OLD_WORK)
                    .execute(&mut *seeded)
                    .await
                    .err()
                    .map(|refused| refused.to_string());
                seeded.rollback().await.unwrap();

                let taken = handover == Handover::Taken;
                let marked = prepared == Prepared::As("HANDOVER");
                let differs = tried && taken != marked;
                let not_ended = matches!(handover, Handover::Asked | Handover::Refused);
                assert_eq!(of_0_23_0 != of_this_release, differs, "{case}");
                match &refused {
                    Some(refused) => {
                        assert!(differs || not_ended, "{case}: {refused}");
                        assert_eq!(
                            refused.contains(WITHOUT_ITS_MARK),
                            differs,
                            "{case}: {refused}"
                        );
                        assert_eq!(
                            refused.contains(HANDOVER_NOT_ENDED),
                            not_ended,
                            "{case}: {refused}"
                        );
                    }
                    None => {
                        assert!(!differs && !not_ended, "{case}");
                        assert_eq!(of_0_23_0, of_this_release, "{case}");
                        accepted.push((tried, taken, of_this_release["payout_attempted"].clone()));
                    }
                }
            }
        }
    }

    assert_eq!(accepted.len(), 18, "{accepted:?}");
    for (tried, taken, attempted) in accepted {
        assert_eq!(attempted, Value::Bool(tried && !taken));
    }
}
