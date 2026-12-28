use super::{ACCOUNT, Batches, PRICE, json, names, new_member, sorted};

const NOTED_BY_0_22_0: &str = "INSERT INTO payout_obligation \
     (payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, sent, fee, provenance, \
      control_incarnation, control_revision) \
     SELECT $1::bigint, $2::varchar, $3::varchar, $4::bigint, $5::bigint, $6::bigint, $7::bigint, \
            $8::bigint, $9::text, control.incarnation, control.revision \
     FROM (SELECT 1) one LEFT JOIN payout_control control ON $9 = 'LIVE' \
     ON CONFLICT DO NOTHING";
const POSTED_BY_0_22_0: [&str; 3] = [
    "INSERT INTO ledger_entry (entry_key, recorded_at) SELECT $1, now() \
     WHERE $2::text IS NOT NULL AND $3::bigint > 0",
    "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
     VALUES ($1, 'MERCHANT_PAYABLES', $2, $3), ($1, 'BANK_TRANSFER_CLEARING', $1, -$3)",
    "UPDATE account_balance SET booked = booked - $3 \
     WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $2 AND $1::text IS NOT NULL",
];
const READ_BY_0_22_0: &str = "SELECT payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, \
     control_incarnation, control_revision FROM payout_obligation WHERE payment_id = $1";
const RESERVED_AS_0_22_0_READS_IT: &str = "SELECT EXISTS (SELECT 1 FROM payout_obligation o \
     WHERE o.entry_key = $1 AND (
         EXISTS (SELECT 1 FROM payout_reservation WHERE payment_id = o.payment_id)
         OR EXISTS (SELECT 1 FROM payout_evidence_hold WHERE payment_id = o.payment_id)))";
const LIMITS_AS_0_22_0_READS_THEM: &str = "SELECT count(*) FROM (
     SELECT min(round_id), count(*) FROM payout_budget_limit
     WHERE currency = 'KRW'
     HAVING count(*) > 1 AND count(*) FILTER (WHERE merchant_id IS NULL) = 1
       AND bool_and(incarnation = (SELECT incarnation FROM payout_control))
       AND min(round_id) = max(round_id) AND max(round_id) < 9223372036854775807) whole";

#[tokio::test(flavor = "multi_thread")]
async fn what_0_22_0_records_and_reads_works_on_this_schema_and_joins_no_batch() {
    let batches = Batches::with_limits(PRICE * 100, PRICE * 100, PRICE * 100).await;
    let merchant = new_member();
    let old = batches.paid(&merchant, PRICE).await;
    let key = format!("payout:{}", old.payment_id);
    let mut posting = batches.money.database.pool().begin().await.unwrap();
    for statement in POSTED_BY_0_22_0 {
        sqlx::query(statement)
            .bind(&key)
            .bind(&merchant)
            .bind(PRICE)
            .execute(&mut *posting)
            .await
            .unwrap();
    }
    let id: i64 = old.payment_id.parse().unwrap();
    let noted = sqlx::query(NOTED_BY_0_22_0)
        .bind(id)
        .bind(&old.debit)
        .bind(&key)
        .bind(merchant.parse::<i64>().unwrap())
        .bind(PRICE)
        .bind(0_i64)
        .bind(PRICE)
        .bind(None::<i64>)
        .bind("LIVE")
        .execute(&mut *posting)
        .await
        .unwrap();
    posting.commit().await.unwrap();
    assert_eq!(noted.rows_affected(), 1);
    let ledger = batches.money.reconciliation().await;
    assert_eq!(ledger["result"], "PASS", "{ledger}");
    assert_eq!(
        batches.make(&merchant, ACCOUNT).await,
        json!({"decision": "NOTHING_TO_SEND"})
    );
    let new = batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    assert_eq!(names(batches.items(&batch).await), sorted(&[&new]));

    for paid in [&old, &new] {
        let read: (
            i64,
            String,
            String,
            i64,
            i64,
            i64,
            Option<uuid::Uuid>,
            Option<i64>,
        ) = sqlx::query_as(READ_BY_0_22_0)
            .bind(paid.payment_id.parse::<i64>().unwrap())
            .fetch_one(batches.money.database.pool())
            .await
            .unwrap();
        assert_eq!((read.1, read.4, read.5), (paid.debit.clone(), PRICE, 0));
        let reserved: bool = sqlx::query_scalar(RESERVED_AS_0_22_0_READS_IT)
            .bind(&read.2)
            .fetch_one(batches.money.database.pool())
            .await
            .unwrap();
        assert!(!reserved);
    }
    assert_eq!(batches.total(LIMITS_AS_0_22_0_READS_THEM).await, 0);
}
