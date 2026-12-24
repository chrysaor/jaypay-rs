use crate::support::Postgres;
use money_service::{
    adapter::cash_allocation::{Evidence, Recorded, allocate},
    domain::{
        cash_match::{Batch, Expected, match_request},
        statement::{
            Anchor, Controls, ExpectedIssue, Issued, Line, PriorClose, Statement, StatementId,
            verify_chain,
        },
    },
};
use sqlx::{Connection, PgConnection, PgPool};
use time::{Date, Month};

const A_START_WITHOUT_ITS_BASIS: &str = "\
SET session_replication_role = replica; \
INSERT INTO cash_genesis (generation, account, currency, source, statement_day, revision, document, \
  digest, bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, ledger_balance, walk_from) \
VALUES (1, 'settlement', 'KRW', 'bank', '2025-12-31', 1, 'prior-close', sha256('prior-close'), 0, \
  now(), 1, now(), '5'::xid8, 0, '5'::xid8); \
SET session_replication_role = origin";

async fn started() -> Postgres {
    let postgres = Postgres::start().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::raw_sql(A_START_WITHOUT_ITS_BASIS)
        .execute(&mut owner)
        .await
        .unwrap();
    postgres
}

async fn posting(pool: &PgPool, key: &str, amount: i64) -> Expected {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, '2026-01-01T00:00Z')",
    )
    .bind(key)
    .execute(&mut *tx)
    .await
    .unwrap();
    let lines: Vec<(String, i64)> = sqlx::query_as(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ($1, 'BANK', '', $2::bigint), ($1, 'WALLET', '7', -$2::bigint) \
         RETURNING account_type, line_id",
    )
    .bind(key)
    .bind(amount)
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Expected {
        movement: format!("movement-{key}"),
        account: "settlement".into(),
        currency: "KRW".into(),
        request_id: "payment".into(),
        line_id: lines.iter().find(|(kind, _)| kind == "BANK").unwrap().1,
        entry_key: key.into(),
        amount,
    }
}

async fn record(pool: &PgPool, number: i64, revision: i32, expected: &[Expected]) -> Recorded {
    let amount: i64 = expected.iter().map(|item| item.amount).sum();
    record_lines(pool, &[(number, amount)], revision, expected).await
}

async fn record_lines(
    pool: &PgPool,
    lines: &[(i64, i64)],
    revision: i32,
    expected: &[Expected],
) -> Recorded {
    let day = Date::from_calendar_date(2026, Month::January, 1).unwrap();
    let id = || StatementId {
        account: "settlement".into(),
        currency: "KRW".into(),
        day,
        revision,
    };
    let request = &expected[0].request_id;
    let amount: i64 = lines.iter().map(|(_, amount)| amount).sum();
    let controls = Controls {
        id: id(),
        count: lines.len(),
        credits: i128::from(amount).max(0),
        debits: (-i128::from(amount)).max(0),
    };
    let prior = PriorClose {
        account: id().account,
        currency: id().currency,
        day: day.previous_day().unwrap(),
        balance: 0,
    };
    let statement = Statement {
        id: id(),
        opening: 0,
        closing: amount,
        lines: lines
            .iter()
            .map(|&(transaction_number, amount)| Line {
                source: id(),
                transaction_number,
                request_id: request.clone(),
                amount,
                booked_at: day.midnight().assume_utc(),
            })
            .collect(),
    };
    let batch = (expected.len() > 1 || lines.len() > 1).then(|| Batch {
        id: format!("batch-{request}"),
        transactions: lines.iter().map(|&(number, _)| number).collect(),
        movements: expected.iter().map(|item| item.movement.clone()).collect(),
    });
    let anchor = Anchor {
        source: "bank".into(),
        reference: "prior-close".into(),
        close: prior,
    };
    let issued = [Issued {
        source: "bank".into(),
        document: format!("statement-{revision}"),
        controls,
        statement,
    }];
    let expected_issue = ExpectedIssue {
        id: id(),
        document: format!("statement-{revision}"),
        digest: issued[0].digest(),
    };
    let verified = verify_chain("bank", &id(), Some(&anchor), &[expected_issue], &issued);
    let allocation = match_request(verified, request, expected, batch.as_ref()).unwrap();
    let evidence = Evidence {
        digest: pinned(pool, &issued[0]).await,
        ledger_day: day,
        items: &[],
    };
    let transaction = pool.begin().await.unwrap();
    allocate(transaction, &allocation, &evidence).await.unwrap()
}

async fn pinned(pool: &PgPool, issued: &Issued) -> [u8; 32] {
    let id = &issued.statement.id;
    sqlx::query(
        "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, document, \
         digest, opening_balance, closing_balance, line_count, listed_at, generation) \
         VALUES ($1, $2, $3, $4, 'bank', $5, $6, $7, $8, $9, now(), 1) ON CONFLICT DO NOTHING",
    )
    .bind(&id.account)
    .bind(&id.currency)
    .bind(id.day)
    .bind(id.revision)
    .bind(&issued.document)
    .bind(issued.digest().as_slice())
    .bind(issued.statement.opening)
    .bind(issued.statement.closing)
    .bind(i64::try_from(issued.statement.lines.len()).unwrap())
    .execute(pool)
    .await
    .unwrap();
    let digest: Vec<u8> = sqlx::query_scalar(
        "SELECT digest FROM cash_statement_pin WHERE statement_day = $1 AND revision = $2",
    )
    .bind(id.day)
    .bind(id.revision)
    .fetch_one(pool)
    .await
    .unwrap();
    digest.try_into().unwrap()
}

#[tokio::test]
async fn a_repeated_allocation_is_recorded_once_and_a_revision_cannot_spend_the_line_again() {
    let postgres = started().await;
    let database = postgres.database().await;
    let pool = database.pool();
    let one = [posting(pool, "one", 100).await];
    let answers = tokio::join!(record(pool, 1, 1, &one), record(pool, 1, 1, &one));
    assert!(matches!(
        answers,
        (Recorded::Added, Recorded::Replay) | (Recorded::Replay, Recorded::Added)
    ));
    assert_eq!(record(pool, 1, 2, &one).await, Recorded::Conflict);
    let mut other = [posting(pool, "other", -100).await];
    assert_eq!(record(pool, 1, 1, &other).await, Recorded::Conflict);
    other[0].request_id = "return".into();
    assert_eq!(record(pool, 1, 2, &other).await, Recorded::Conflict);
    assert_eq!(record(pool, 2, 2, &other).await, Recorded::Added);
    assert_eq!(record(pool, 1, 1, &one).await, Recorded::Replay);
}

#[tokio::test]
async fn two_independent_requests_cannot_take_the_same_bank_posting() {
    let postgres = started().await;
    let a = postgres.database().await;
    let b = postgres.database().await;
    let original = [posting(a.pool(), "shared", 700).await];
    let other = [Expected {
        movement: "other".into(),
        request_id: "other".into(),
        line_id: original[0].line_id,
        entry_key: "shared".into(),
        account: "settlement".into(),
        currency: "KRW".into(),
        amount: 700,
    }];
    let answers = tokio::join!(
        record(a.pool(), 1, 1, &original),
        record(b.pool(), 2, 1, &other)
    );
    assert!(matches!(
        answers,
        (Recorded::Added, Recorded::Conflict) | (Recorded::Conflict, Recorded::Added)
    ));
}

#[tokio::test]
async fn losing_the_last_member_of_a_batch_releases_the_first_and_its_bank_transaction() {
    let postgres = started().await;
    let database = postgres.database().await;
    let pool = database.pool();
    let mut batch = [
        posting(pool, "first", 100).await,
        posting(pool, "last", 200).await,
    ];
    batch[1].request_id = "prior".into();
    assert_eq!(record(pool, 1, 1, &batch[1..]).await, Recorded::Added);
    batch[1].request_id = "payment".into();
    assert_eq!(record(pool, 2, 1, &batch).await, Recorded::Conflict);
    batch[1] = posting(pool, "replacement", 200).await;
    assert_eq!(record(pool, 2, 1, &batch).await, Recorded::Added);
    batch.reverse();
    assert_eq!(record(pool, 2, 1, &batch).await, Recorded::Replay);
}

#[tokio::test]
async fn an_expected_movement_must_match_the_actual_bank_line_before_it_can_be_consumed() {
    let postgres = started().await;
    let database = postgres.database().await;
    let pool = database.pool();
    let mut one = [posting(pool, "entry", 100).await];
    let bank = one[0].line_id;
    one[0].line_id = i64::MAX;
    assert_eq!(record(pool, 1, 1, &one).await, Recorded::PostingMismatch);
    one[0].line_id = sqlx::query_scalar(
        "SELECT line_id FROM ledger_line WHERE entry_key = 'entry' AND account_type = 'WALLET'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    one[0].amount = -100;
    assert_eq!(record(pool, 1, 1, &one).await, Recorded::PostingMismatch);
    one[0].line_id = bank;
    assert_eq!(record(pool, 1, 1, &one).await, Recorded::PostingMismatch);
    one[0].amount = 100;
    one[0].entry_key = "another".into();
    assert_eq!(record(pool, 1, 1, &one).await, Recorded::PostingMismatch);
    one[0].entry_key = "entry".into();
    assert_eq!(record(pool, 1, 1, &one).await, Recorded::Added);
}

#[tokio::test]
async fn a_different_posting_cannot_consume_a_movement_again() {
    let postgres = started().await;
    let database = postgres.database().await;
    let pool = database.pool();
    let first = [posting(pool, "one", 100).await];
    let mut next = [posting(pool, "two", 100).await];
    next[0].request_id = "different".into();
    next[0].movement.clone_from(&first[0].movement);
    assert_eq!(record(pool, 1, 1, &first).await, Recorded::Added);
    assert_eq!(record(pool, 2, 1, &next).await, Recorded::Conflict);
    next[0].movement = "other-movement".into();
    assert_eq!(record(pool, 2, 1, &next).await, Recorded::Added);
}

#[tokio::test]
async fn a_batch_replay_compares_each_bank_line_even_if_the_total_is_unchanged() {
    let postgres = started().await;
    let database = postgres.database().await;
    let pool = database.pool();
    let one = [posting(pool, "one", -300).await];
    let original = [(10, -100), (11, -200)];
    assert_eq!(
        record_lines(pool, &original, 1, &one).await,
        Recorded::Added
    );
    for changed in [[(10, -101), (11, -199)], [(10, -100), (12, -200)]] {
        assert_eq!(
            record_lines(pool, &changed, 1, &one).await,
            Recorded::Conflict
        );
    }
    assert_eq!(
        record_lines(pool, &[(11, -200), (10, -100)], 1, &one).await,
        Recorded::Replay
    );
}

#[tokio::test]
async fn a_late_replica_cannot_allocate_a_new_request_from_an_older_statement() {
    let postgres = started().await;
    let current = postgres.database().await;
    let late = postgres.database().await;
    let newer = [posting(current.pool(), "newer", 100).await];
    let mut older = [posting(late.pool(), "older", 200).await];
    older[0].request_id = "late".into();

    assert_eq!(record(current.pool(), 2, 2, &newer).await, Recorded::Added);
    assert_eq!(
        record(late.pool(), 1, 1, &older).await,
        Recorded::Superseded
    );
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM cash_allocation), \
                (SELECT count(*) FROM cash_allocation_bank), \
                (SELECT count(*) FROM expected_cash_movement)",
    )
    .fetch_one(current.pool())
    .await
    .unwrap();
    assert_eq!(counts, (1, 1, 1));
    assert_eq!(record(late.pool(), 2, 2, &newer).await, Recorded::Replay);
    assert_eq!(record(late.pool(), 1, 3, &older).await, Recorded::Added);
}

async fn blocked_by(pool: &PgPool, blocker: i32) -> i32 {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let waiting = sqlx::query_scalar(
                "SELECT pid FROM pg_locks WHERE NOT granted AND $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(blocker)
            .fetch_optional(pool)
            .await
            .unwrap();
            if let Some(pid) = waiting {
                return pid;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn an_overlapping_older_statement_waits_for_the_newer_allocation_to_commit() {
    let postgres = started().await;
    let observer = postgres.database().await;
    let current = postgres.database().await;
    let late = postgres.database().await;
    let newer = [posting(current.pool(), "newer", 100).await];
    let mut older = [posting(late.pool(), "older", 200).await];
    older[0].request_id = "late".into();
    let bucket = newer[0].line_id.rem_euclid(64);
    assert_ne!(bucket, older[0].line_id.rem_euclid(64));
    let mut hold = observer.pool().begin().await.unwrap();
    let blocker = sqlx::query_scalar(
        "SELECT pg_backend_pid(), pg_advisory_xact_lock(hashtext('cash-posting'), $1::bigint::integer)",
    )
    .bind(bucket)
    .fetch_one(&mut *hold)
    .await
    .unwrap();

    let first = record(current.pool(), 2, 2, &newer);
    tokio::pin!(first);
    let worker = tokio::select! {
        result = &mut first => panic!("newer request passed the posting lock: {result:?}"),
        pid = blocked_by(observer.pool(), blocker) => pid,
    };
    let second = record(late.pool(), 1, 1, &older);
    tokio::pin!(second);
    tokio::select! {
        result = &mut second => panic!("older request finished before the newer commit: {result:?}"),
        _ = blocked_by(observer.pool(), worker) => {}
    }
    hold.commit().await.unwrap();
    assert_eq!(first.await, Recorded::Added);
    assert_eq!(second.await, Recorded::Superseded);
}
