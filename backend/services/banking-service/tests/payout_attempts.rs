#[path = "payout_attempts/remittance_caller.rs"]
mod remittance_caller;
#[path = "payout_attempts/simulation.rs"]
mod simulation;
mod support;

use banking_service::adapter::bank_evidence::observe;
use banking_service::adapter::payout_attempt::{Attempt, Outcome, record};
use banking_service::domain::{BankDecision, BankLookup, Refusal, RefusalCode};
use support::{Banking, Postgres, Reply, new_request_id, registration};

fn payment(key: &str) -> Attempt<'_> {
    Attempt {
        payment_id: 10,
        merchant_id: 1,
        account_id: 1,
        amount: 5000,
        currency: "KRW",
        attempt_key: key,
    }
}

#[tokio::test]
async fn payout_attempt_requires_a_registered_destination() {
    let banking = Banking::start().await;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(
        record(&banking.database, &attempt).await.unwrap(),
        Outcome::Refused
    );
}

async fn register(banking: &Banking, number: &str) -> i64 {
    banking.members.answer("1", Reply::member(true));
    let (status, body) = banking
        .post_json(
            "/banking/account/register",
            &registration("1", number, true),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    body["registeredBankAccountId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

async fn registered() -> Banking {
    let banking = Banking::start().await;
    assert_eq!(register(&banking, "100-1").await, 1);
    banking
}

async fn row_count(banking: &Banking) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM payout_attempt")
        .fetch_one(banking.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn upgrading_an_existing_attempt_removes_the_trigger_and_keeps_the_binding() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let mut connection = database.pool().acquire().await.unwrap();
    postgres
        .migrations()
        .run_to(12, &mut *connection)
        .await
        .unwrap();
    let objects = "SELECT EXISTS (SELECT 1 FROM pg_trigger
        WHERE tgrelid = 'payout_attempt'::regclass AND tgname = 'payout_attempt_is_kept'),
        to_regprocedure('payout_attempt_is_kept()') IS NOT NULL";
    let before: (bool, bool) = sqlx::query_as(objects)
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    assert_eq!(before, (true, true));
    sqlx::raw_sql(
        "INSERT INTO registered_bank_account (registered_bank_account_id,membership_id,bank_name,bank_account_number,linked_status_is_valid)
         VALUES (1,'1','KB bank','100-1',true);
         INSERT INTO bank_account_change (membership_id,account_before,account_after,changed_by)
         VALUES ('1',NULL,1,'MEMBER')",
    ).execute(&mut *connection).await.unwrap();
    drop(connection);
    let key = new_request_id();
    let original = payment(&key);
    let inserted = sqlx::query(PAYOUT)
        .bind(&key)
        .execute(database.pool())
        .await
        .unwrap();
    assert_eq!(inserted.rows_affected(), 1);
    database.migrate(postgres.migrations()).await.unwrap();
    let after: (bool, bool) = sqlx::query_as(objects)
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(after, (false, false));
    let original_has_no_control: bool = sqlx::query_scalar(
        "SELECT control_incarnation IS NULL AND control_revision IS NULL AND obligation_revision IS NULL
         FROM payout_attempt WHERE attempt_key = $1",
    )
    .bind(&key)
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert!(original_has_no_control);
    let changed = Attempt {
        amount: 4999,
        ..payment(&key)
    };
    assert_eq!(record(&database, &changed).await.unwrap(), Outcome::Refused);
    assert_eq!(
        record(&database, &original).await.unwrap(),
        Outcome::InquireOnly
    );
}

#[tokio::test]
async fn payout_attempt_replays_the_original_binding_after_a_destination_change() {
    let banking = registered().await;
    let peer = banking.postgres.database().await;
    let key = new_request_id();
    let original = payment(&key);
    let (first, second) = tokio::join!(
        record(&banking.database, &original),
        record(&peer, &original)
    );
    let answers = [first.unwrap(), second.unwrap()];
    assert!(answers.contains(&Outcome::Recorded), "{answers:?}");
    assert!(answers.contains(&Outcome::InquireOnly), "{answers:?}");
    let next = register(&banking, "100-2").await;
    assert_ne!(next, original.account_id);
    assert_eq!(
        record(&peer, &original).await.unwrap(),
        Outcome::InquireOnly
    );
    let other = new_request_id();
    for changed in [
        Attempt {
            account_id: next,
            ..payment(&key)
        },
        Attempt {
            amount: 4999,
            ..payment(&key)
        },
        Attempt {
            merchant_id: 2,
            ..payment(&key)
        },
        Attempt {
            payment_id: 11,
            account_id: next,
            ..payment(&key)
        },
        Attempt {
            account_id: next,
            ..payment(&other)
        },
        Attempt {
            currency: "USD",
            ..payment(&key)
        },
    ] {
        assert_eq!(record(&peer, &changed).await.unwrap(), Outcome::Refused);
    }
    assert_eq!(
        record(&banking.database, &original).await.unwrap(),
        Outcome::InquireOnly
    );
    assert_eq!(row_count(&banking).await, 1);
    let saved: (i64, String, i64, i64, i64, String) = sqlx::query_as(
        "SELECT payment_id,attempt_key,merchant_id,account_id,amount,currency FROM payout_attempt",
    )
    .fetch_one(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(saved, (10, key.clone(), 1, 1, 5000, "KRW".to_owned()));
    assert!(banking.status_of(&key).await.is_none());
    assert_eq!(banking.bank.sent(&key), 0);
}

#[tokio::test]
async fn payout_attempt_competing_keys_or_payments_record_only_one_identity() {
    let banking = registered().await;
    let peer = banking.postgres.database().await;
    banking.members.answer("2", Reply::member(true));
    let (status, body) = banking
        .post_json(
            "/banking/account/register",
            &registration("2", "200-1", true),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    let second_account = body["registeredBankAccountId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    for same_payment in [true, false] {
        let first = new_request_id();
        let second = new_request_id();
        let payment_id = if same_payment { 10 } else { 11 };
        let a = Attempt {
            payment_id,
            ..payment(&first)
        };
        let b = Attempt {
            payment_id: if same_payment { 10 } else { 12 },
            account_id: second_account,
            merchant_id: 2,
            ..payment(if same_payment { &second } else { &first })
        };
        let (one, two) = tokio::join!(record(&banking.database, &a), record(&peer, &b));
        let answers = [one.unwrap(), two.unwrap()];
        assert!(answers.contains(&Outcome::Recorded), "{answers:?}");
        assert!(answers.contains(&Outcome::Refused), "{answers:?}");
        for key in [&first, &second] {
            assert!(banking.status_of(key).await.is_none());
            assert_eq!(banking.bank.sent(key), 0);
        }
    }
    assert_eq!(row_count(&banking).await, 2);
}

#[tokio::test]
async fn payout_attempt_refuses_invalid_fields_and_an_existing_transfer() {
    let banking = registered().await;
    let key = new_request_id();
    for invalid in [
        Attempt {
            payment_id: 0,
            ..payment(&key)
        },
        Attempt {
            merchant_id: 2,
            ..payment(&key)
        },
        Attempt {
            account_id: 2,
            ..payment(&key)
        },
        Attempt {
            amount: 0,
            ..payment(&key)
        },
        Attempt {
            amount: -1,
            ..payment(&key)
        },
        Attempt {
            currency: "USD",
            ..payment(&key)
        },
        payment("bad key"),
        payment(""),
        payment(&"a".repeat(65)),
    ] {
        assert_eq!(
            record(&banking.database, &invalid).await.unwrap(),
            Outcome::Refused
        );
    }
    sqlx::query("INSERT INTO bank_transfer(request_id,amount,requested_at,status) VALUES ($1,5000,now(),'SUCCEEDED')").bind(&key).execute(banking.database.pool()).await.unwrap();
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Refused
    );
    assert_eq!(row_count(&banking).await, 0);
    assert_eq!(banking.bank.sent(&key), 0);
}

#[tokio::test]
async fn payout_attempt_refuses_missing_history_or_a_lower_id_committed_last() {
    let banking = registered().await;
    let key = new_request_id();
    let pool = banking.database.pool();
    sqlx::query(
        "INSERT INTO registered_bank_account (registered_bank_account_id,membership_id,bank_name,bank_account_number,linked_status_is_valid) VALUES (4,'1','KB bank','100-4',true)")
        .execute(pool).await.unwrap();
    let high = Attempt {
        account_id: 4,
        ..payment(&key)
    };
    assert_eq!(
        record(&banking.database, &high).await.unwrap(),
        Outcome::Refused
    );
    sqlx::query("INSERT INTO bank_account_change (membership_id,account_before,account_after,changed_by) VALUES ('1',1,4,'MEMBER')").execute(pool).await.unwrap();
    let lower = register(&banking, "100-2").await;
    assert!(lower < high.account_id);
    let last = Attempt {
        account_id: lower,
        ..payment(&key)
    };
    for attempt in [high, last] {
        assert_eq!(
            record(&banking.database, &attempt).await.unwrap(),
            Outcome::Refused
        );
    }
    assert_eq!(row_count(&banking).await, 0);
}

#[tokio::test]
async fn payout_attempt_waits_for_a_registration_and_never_falls_back_to_the_old_account() {
    let banking = registered().await;
    let peer = banking.postgres.database().await;
    let mut tx = banking.database.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
        .bind("1")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO registered_bank_account (registered_bank_account_id,membership_id,bank_name,bank_account_number,linked_status_is_valid) VALUES (2,'1','KB bank','100-2',false)")
        .execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO bank_account_change (membership_id,account_before,account_after,changed_by) VALUES ('1',1,2,'MEMBER')").execute(&mut *tx).await.unwrap();
    let key = new_request_id();
    let first = payment(&key);
    let claim = record(&peer, &first);
    tokio::pin!(claim);
    let blocked = async {
        loop {
            let waiting:bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))").fetch_one(&mut *tx).await.unwrap();
            if waiting {
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        result = &mut claim => panic!("attempt bypassed registration {result:?}"),
        seen = tokio::time::timeout(std::time::Duration::from_secs(10),blocked) => seen.unwrap(),
    }
    tx.commit().await.unwrap();
    assert_eq!(claim.await.unwrap(), Outcome::Refused);
    let current = Attempt {
        account_id: 2,
        ..payment(&key)
    };
    assert_eq!(record(&peer, &current).await.unwrap(), Outcome::Refused);
    assert_eq!(row_count(&banking).await, 0);
    assert_eq!(banking.bank.sent(&key), 0);
}

#[tokio::test]
async fn payout_attempt_failed_commit_leaves_no_identity_or_transfer_and_allows_retry() {
    let banking = registered().await;
    let key = new_request_id();
    let asked = payment(&key);
    sqlx::raw_sql(
        "CREATE FUNCTION fail_attempt_commit() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN RAISE EXCEPTION 'attempt commit failed'; END; $$; \
         CREATE CONSTRAINT TRIGGER fail_attempt_commit AFTER INSERT ON payout_attempt \
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_attempt_commit()",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();
    let failure = record(&banking.database, &asked).await.unwrap_err();
    assert_eq!(
        failure.as_database_error().unwrap().message(),
        "attempt commit failed"
    );
    assert_eq!(row_count(&banking).await, 0);
    sqlx::query("DROP TRIGGER fail_attempt_commit ON payout_attempt")
        .execute(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(
        record(&banking.database, &asked).await.unwrap(),
        Outcome::Recorded
    );
    assert_eq!(row_count(&banking).await, 1);
    assert!(banking.status_of(&key).await.is_none());
    assert_eq!(banking.bank.sent(&key), 0);
}

#[tokio::test]
async fn payout_attempt_refuses_a_registration_without_history_or_destination_details() {
    let banking = Banking::start().await;
    let key = new_request_id();
    let pool = banking.database.pool();
    for (id, bank, account) in [
        (1_i64, Some("KB bank"), Some("100-1")),
        (2, None, Some("100-2")),
        (3, Some("KB bank"), None),
        (4, Some(" "), Some("100-4")),
        (5, Some("KB bank"), Some(" ")),
        (6, Some("KB bank"), Some("\t")),
    ] {
        sqlx::query("INSERT INTO registered_bank_account (registered_bank_account_id,membership_id,bank_name,bank_account_number,linked_status_is_valid) VALUES ($1,'1',$2,$3,true)")
          .bind(id).bind(bank).bind(account).execute(pool).await.unwrap();
        if id > 1 {
            sqlx::query("INSERT INTO bank_account_change (membership_id,account_before,account_after,changed_by) VALUES ('1',$1,$2,'MEMBER')").bind(id - 1).bind(id).execute(pool).await.unwrap();
        }
        let asked = Attempt {
            account_id: id,
            ..payment(&key)
        };
        assert_eq!(
            record(&banking.database, &asked).await.unwrap(),
            Outcome::Refused
        );
    }
    assert_eq!(row_count(&banking).await, 0);
}

const TRANSFER: &str = "INSERT INTO bank_transfer(request_id,amount,requested_at,status) VALUES ($1,5000,now(),'PENDING') ON CONFLICT DO NOTHING";

#[tokio::test]
async fn attempt_key_already_held_by_a_payout_cannot_start_a_transfer() {
    let banking = registered().await;
    install(&banking).await.unwrap();
    let key = new_request_id();
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Recorded
    );
    let error = sqlx::query(TRANSFER)
        .bind(&key)
        .execute(banking.database.pool())
        .await
        .unwrap_err();
    conflict(error);
}

const PAYOUT: &str = "INSERT INTO payout_attempt(payment_id,attempt_key,merchant_id,account_id,amount,currency) VALUES (10,$1,1,1,5000,'KRW') ON CONFLICT DO NOTHING";

async fn install(banking: &Banking) -> Result<(), sqlx::Error> {
    let mut tx = banking.database.begin().await?;
    sqlx::raw_sql(include_str!("fixtures/attempt_key.sql"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

fn conflict(error: sqlx::Error) {
    assert_eq!(
        error.as_database_error().unwrap().code().as_deref(),
        Some("JP731")
    );
}

#[tokio::test]
async fn attempt_key_installation_refuses_an_existing_overlap_and_leaves_no_registry() {
    let banking = registered().await;
    let key = new_request_id();
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Recorded
    );
    sqlx::query(TRANSFER)
        .bind(&key)
        .execute(banking.database.pool())
        .await
        .unwrap();
    conflict(install(&banking).await.unwrap_err());
    let absent: bool = sqlx::query_scalar("SELECT to_regclass('payout_attempt_key') IS NULL")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert!(absent);
}

#[tokio::test]
async fn attempt_key_preserves_history_and_never_claims_a_skipped_insert() {
    let banking = registered().await;
    let pool = banking.database.pool();
    let old = new_request_id();
    let key = new_request_id();
    let unused = new_request_id();
    sqlx::query(TRANSFER)
        .bind(&old)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Recorded
    );
    install(&banking).await.unwrap();
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::InquireOnly
    );
    conflict(
        sqlx::query(TRANSFER)
            .bind(&key)
            .execute(pool)
            .await
            .unwrap_err(),
    );
    conflict(sqlx::query("INSERT INTO payout_attempt(payment_id,attempt_key,merchant_id,account_id,amount,currency) VALUES (11,$1,1,1,5000,'KRW')").bind(&old).execute(pool).await.unwrap_err());
    assert_eq!(
        sqlx::query(PAYOUT)
            .bind(&unused)
            .execute(pool)
            .await
            .unwrap()
            .rows_affected(),
        0
    );
    assert_eq!(
        sqlx::query(TRANSFER)
            .bind(&unused)
            .execute(pool)
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    assert_eq!(
        sqlx::query(TRANSFER)
            .bind(&unused)
            .execute(pool)
            .await
            .unwrap()
            .rows_affected(),
        0
    );
    assert_eq!(row_count(&banking).await, 1);
}

async fn compete(payout_first: bool, commit: bool) {
    let banking = registered().await;
    install(&banking).await.unwrap();
    let peer = banking.postgres.database().await;
    let key = new_request_id();
    let (first, second) = if payout_first {
        (PAYOUT, TRANSFER)
    } else {
        (TRANSFER, PAYOUT)
    };
    let mut tx = banking.database.begin().await.unwrap();
    sqlx::query(first)
        .bind(&key)
        .execute(&mut *tx)
        .await
        .unwrap();
    let contender = sqlx::query(second).bind(&key).execute(peer.pool());
    tokio::pin!(contender);
    let blocked = async {
        loop {
            let waits:bool=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))").fetch_one(&mut *tx).await.unwrap();
            if waits {
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
    result=&mut contender=>panic!("competing request did not wait {result:?}"),
    seen=tokio::time::timeout(std::time::Duration::from_secs(10),blocked)=>seen.unwrap(),
    }
    if commit {
        tx.commit().await.unwrap();
        conflict(contender.await.unwrap_err());
    } else {
        tx.rollback().await.unwrap();
        assert_eq!(contender.await.unwrap().rows_affected(), 1);
    }
    let payout_won = commit == payout_first;
    assert_eq!(row_count(&banking).await, i64::from(payout_won));
    assert_eq!(banking.status_of(&key).await.is_none(), payout_won);
    let keys: Vec<String> = banking
        .rows("SELECT request_id FROM payout_attempt_key")
        .await;
    assert_eq!(keys, [key]);
}

#[tokio::test]
async fn attempt_key_waits_for_either_writer_and_follows_its_commit_or_rollback() {
    for payout_first in [true, false] {
        for commit in [true, false] {
            compete(payout_first, commit).await;
        }
    }
}

async fn void_request(banking: &Banking, key: &str) -> reqwest::StatusCode {
    banking
        .post_json(
            "/banking/firmbanking/void",
            &serde_json::json!({"requestId":key}).to_string(),
        )
        .await
        .0
}

#[tokio::test]
async fn service_key_leaves_an_old_overlap_unresolved() {
    let banking = registered().await;
    let key = new_request_id();
    for insert in [PAYOUT, TRANSFER] {
        sqlx::query(insert)
            .bind(&key)
            .execute(banking.database.pool())
            .await
            .unwrap();
    }
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Refused
    );
    assert_eq!(
        void_request(&banking, &key).await,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        banking.inquire(&key).await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.bank.inquired(&key), 0);
    assert_eq!(banking.bank.cancels(&key), 0);
    assert_eq!(banking.bank.reached(&key), 0);
    assert_eq!(row_count(&banking).await, 1);
    let pending: bool = sqlx::query_scalar(
        "SELECT status = 'PENDING' AND asks = 0 FROM bank_transfer WHERE request_id = $1",
    )
    .bind(&key)
    .fetch_one(banking.database.pool())
    .await
    .unwrap();
    assert!(pending);
}

async fn wait_for_claims(barrier: &mut sqlx::PgConnection, count: i64) {
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "WITH blocked AS (SELECT DISTINCT pid FROM pg_locks WHERE NOT granted \
             AND pg_backend_pid() = ANY(pg_blocking_pids(pid))) \
             SELECT count(DISTINCT pid) FROM pg_locks WHERE NOT granted AND \
             (pid IN (SELECT pid FROM blocked) OR (locktype = 'advisory' AND \
             pg_blocking_pids(pid) && ARRAY(SELECT pid FROM blocked)))",
        )
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
        if waiting == count {
            return;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn service_key_serializes_both_orders_before_the_bank_is_called() {
    for payout_first in [true, false] {
        let banking = registered().await;
        let peer = banking.postgres.database().await;
        let key = new_request_id();
        let mut barrier = banking.database.begin().await.unwrap();
        sqlx::query(if payout_first {
            "LOCK TABLE payout_attempt IN SHARE MODE"
        } else {
            "LOCK TABLE bank_transfer IN SHARE MODE"
        })
        .execute(&mut *barrier)
        .await
        .unwrap();
        let attempt = payment(&key);
        let payout = record(&peer, &attempt);
        let transfer = banking.transfer(&key, "771", "5000");
        tokio::pin!(payout, transfer);
        let race = async {
            if payout_first {
                tokio::select! {
                    result = &mut payout => panic!("payout passed barrier {result:?}"),
                    () = wait_for_claims(&mut barrier, 1) => {}
                }
            } else {
                tokio::select! {
                    _ = &mut transfer => panic!("transfer passed barrier"),
                    () = wait_for_claims(&mut barrier, 1) => {}
                }
            }
            let release = async {
                wait_for_claims(&mut barrier, 2).await;
                barrier.commit().await.unwrap();
            };
            tokio::join!(payout, transfer, release)
        };
        let (result, (status, _), ()) =
            tokio::time::timeout(std::time::Duration::from_secs(10), race)
                .await
                .unwrap();
        if payout_first {
            assert_eq!(result.unwrap(), Outcome::Recorded);
            assert_eq!(status, reqwest::StatusCode::INTERNAL_SERVER_ERROR);
            assert!(banking.transfer_row(&key).await.is_none());
            assert_eq!(banking.bank.reached(&key), 0);
        } else {
            assert_eq!(result.unwrap(), Outcome::Refused);
            assert_eq!(status, reqwest::StatusCode::OK);
            assert_eq!(row_count(&banking).await, 0);
            assert_eq!(banking.bank.sent(&key), 1);
        }
    }
}

#[tokio::test]
async fn service_key_fences_the_sender_close_charge_and_reversal() {
    let banking = registered().await;
    let id = new_request_id();
    let charge = format!("recharge-{id}");
    assert_eq!(
        record(&banking.database, &payment(&charge)).await.unwrap(),
        Outcome::Recorded
    );
    assert_eq!(
        banking.transfer(&charge, "771", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        void_request(&banking, &charge).await,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        banking.charge(&id, "888", 5000).await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    let close = serde_json::json!({
        "requestId":charge,
        "staff":"operator-kim",
        "reasonCode":"CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason":"Confirmed with the bank",
        "reference":"CALL-7",
    });
    assert_eq!(
        banking
            .post_json("/banking/firmbanking/close-as-not-paid", &close.to_string())
            .await
            .0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert!(banking.status_of(&charge).await.is_none());
    assert_eq!(banking.bank.sent(&charge), 0);

    let another = new_request_id();
    let refund = format!("recharge-{another}-refund");
    assert_eq!(
        banking.charge(&another, "888", 5000).await.1["moneyMoved"],
        true
    );
    let held = Attempt {
        payment_id: 11,
        ..payment(&refund)
    };
    assert_eq!(
        record(&banking.database, &held).await.unwrap(),
        Outcome::Recorded
    );
    assert_eq!(
        banking.roll_back(&another).await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.bank.sent(&format!("recharge-{another}")), 1);
    assert!(banking.status_of(&refund).await.is_none());
    assert_eq!(banking.bank.sent(&refund), 0);
}

#[tokio::test]
async fn attempt_key_allows_existing_transfer_replay_void_and_reversal() {
    let banking = registered().await;
    install(&banking).await.unwrap();
    let send = new_request_id();
    let cancelled = new_request_id();
    let charge = new_request_id();
    assert_eq!(
        void_request(&banking, &cancelled).await,
        reqwest::StatusCode::OK
    );
    assert_eq!(
        banking.charge(&charge, "888", 5000).await.1["moneyMoved"],
        true
    );
    for _ in 0..2 {
        assert_eq!(
            banking.transfer(&send, "771", "5000").await.0,
            reqwest::StatusCode::OK
        );
        assert_eq!(
            banking.transfer(&cancelled, "771", "5000").await.0,
            reqwest::StatusCode::OK
        );
        assert_eq!(banking.roll_back(&charge).await.1["outcome"], "FINISHED");
    }
    assert_eq!(banking.bank.sent(&send), 1);
    assert_eq!(banking.bank.sent(&cancelled), 0);
    assert_eq!(banking.bank.sent(&format!("recharge-{charge}")), 1);
    assert_eq!(banking.bank.sent(&format!("recharge-{charge}-refund")), 1);
    assert_eq!(row_count(&banking).await, 0);
}

async fn restrict_transfers(banking: &Banking) {
    let mut tx = banking.database.begin().await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/attempt_key.sql"))
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("fixtures/remittance_only.sql"))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn transfer_boundary_rejects_another_key_even_for_a_known_destination() {
    let banking = registered().await;
    restrict_transfers(&banking).await;
    let key = new_request_id();
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Recorded
    );
    let alias = format!("remittance-{}-transfer", new_request_id());
    for other in ["settlement-10", "settlement-10-2", &alias, &key] {
        let (status, _) = banking.transfer(other, "100-1", "5000").await;
        assert_eq!(banking.bank.reached(other), 0, "{other}: {status}");
        assert!(banking.transfer_row(other).await.is_none());
        assert_eq!(status, reqwest::StatusCode::INTERNAL_SERVER_ERROR);
    }
    assert_eq!(row_count(&banking).await, 1);
}

async fn approve_remittance(banking: &Banking, id: &str) {
    sqlx::query(
        "INSERT INTO approved_remittance (remittance_id, source_bank, source_account, destination_bank, destination_account, amount) \
         VALUES ($1::text::uuid, $2, $3, 'KB bank', '100-1', 5000)",
    )
    .bind(id)
    .bind(support::COMPANY_BANK_NAME)
    .bind(support::COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn transfer_boundary_keeps_a_separate_remittance_to_the_same_account() {
    let banking = registered().await;
    restrict_transfers(&banking).await;
    let payout = new_request_id();
    assert_eq!(
        record(&banking.database, &payment(&payout)).await.unwrap(),
        Outcome::Recorded
    );
    let id = new_request_id();
    let key = format!("remittance-{id}-transfer");
    approve_remittance(&banking, &id).await;
    for (account, amount) in [("100-2", "5000"), ("100-1", "5001")] {
        assert_eq!(
            banking.transfer(&key, account, amount).await.0,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR
        );
        assert!(banking.transfer_row(&key).await.is_none());
        assert_eq!(banking.bank.reached(&key), 0);
    }
    let mut barrier = banking.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE bank_transfer IN SHARE MODE")
        .execute(&mut *barrier)
        .await
        .unwrap();
    let release = async {
        wait_for_claims(&mut barrier, 2).await;
        barrier.commit().await.unwrap();
    };
    let (first, second, released) = tokio::join!(
        banking.transfer(&key, "100-1", "5000"),
        banking.transfer(&key, "100-1", "5000"),
        tokio::time::timeout(std::time::Duration::from_secs(10), release)
    );
    released.unwrap();
    for (status, _) in [first, second] {
        assert_eq!(status, reqwest::StatusCode::OK);
    }
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);
    assert_eq!(banking.bank.reached(&payout), 0);
    assert_eq!(row_count(&banking).await, 1);
}

#[tokio::test]
async fn transfer_boundary_never_adopts_an_old_pending_request() {
    let banking = registered().await;
    let id = new_request_id();
    let key = format!("remittance-{id}-transfer");
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, from_bank_name, from_bank_account_number, \
         to_bank_name, to_bank_account_number, amount, requested_at, status) \
         VALUES ($1, $2, $3, 'KB bank', '100-1', 5000, now(), 'PENDING')",
    )
    .bind(&key)
    .bind(support::COMPANY_BANK_NAME)
    .bind(support::COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();
    restrict_transfers(&banking).await;
    approve_remittance(&banking, &id).await;
    assert_eq!(
        banking.transfer(&key, "100-1", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.asks_of(&key).await, Some((0, false)));
    assert_eq!(banking.bank.reached(&key), 0);
}

#[tokio::test]
async fn transfer_boundary_cannot_spend_a_payout_key_as_an_approved_remittance() {
    let banking = registered().await;
    restrict_transfers(&banking).await;
    let id = new_request_id();
    let key = format!("remittance-{id}-transfer");
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Recorded
    );
    approve_remittance(&banking, &id).await;
    assert_eq!(
        banking.transfer(&key, "100-1", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert!(banking.transfer_row(&key).await.is_none());
    assert_eq!(banking.bank.reached(&key), 0);
    assert!(
        banking
            .rows("SELECT request_id FROM admitted_remittance")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn transfer_boundary_rechecks_the_terms_of_an_admitted_remittance_before_retry() {
    let banking = registered().await;
    restrict_transfers(&banking).await;
    let id = new_request_id();
    let key = format!("remittance-{id}-transfer");
    approve_remittance(&banking, &id).await;
    banking.bank.lose_answers("100-1");
    assert_eq!(
        banking.transfer(&key, "100-1", "5000").await.0,
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        banking
            .rows("SELECT request_id FROM admitted_remittance")
            .await,
        [key.as_str()]
    );
    assert_eq!(banking.asks_of(&key).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);

    sqlx::query("UPDATE approved_remittance SET amount = amount + 1 WHERE request_id = $1")
        .bind(&key)
        .execute(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(
        banking.transfer(&key, "100-1", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.asks_of(&key).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&key), 1);
    let (status, answer) = banking.inquire(&key).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "APPLIED");
    assert_eq!(banking.bank.inquired(&key), 1);
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);
}

#[tokio::test]
async fn transfer_boundary_allows_inquiry_after_a_lost_answer_but_no_second_send() {
    let banking = registered().await;
    let key = "settlement-10";
    banking.bank.lose_answers("100-1");
    assert_eq!(
        banking.transfer(key, "100-1", "5000").await.0,
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(banking.bank.sent(key), 1);
    restrict_transfers(&banking).await;
    assert_eq!(
        banking.transfer(key, "100-1", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.asks_of(key).await, Some((1, true)));
    let (status, answer) = banking.inquire(key).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "APPLIED");
    assert_eq!(banking.bank.inquired(key), 1);
    assert_eq!(banking.bank.reached(key), 1);
    assert_eq!(banking.bank.sent(key), 1);
}

#[tokio::test]
async fn bank_evidence_starts_empty_after_preparation() {
    let banking = registered().await;
    let key = new_request_id();
    assert_eq!(
        record(&banking.database, &payment(&key)).await.unwrap(),
        Outcome::Recorded
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM bank_evidence")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn bank_evidence_keeps_each_reply_even_after_a_lost_acknowledgement() {
    let banking = registered().await;
    let key = new_request_id();
    let attempt = payment(&key);
    let database = &banking.database;
    assert_eq!(record(database, &attempt).await.unwrap(), Outcome::Recorded);
    assert_ne!(register(&banking, "100-2").await, attempt.account_id);
    assert!(observe(database, &attempt, None).await.unwrap());
    let peer = banking.postgres.database().await;
    let refused = BankLookup::Received {
        decision: BankDecision::Refused(Refusal {
            code: RefusalCode::AccountSuspended,
            message: "private refusal text".to_owned(),
        }),
        money_moved: true,
    };
    let (cancelled, moved) = tokio::join!(
        observe(database, &attempt, Some(&BankLookup::Cancelled)),
        observe(&peer, &attempt, Some(&refused))
    );
    assert!(cancelled.unwrap());
    assert!(moved.unwrap());
    let restarted = banking.postgres.database().await;
    assert!(observe(&restarted, &attempt, Some(&refused)).await.unwrap());
    let mut rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT answer, refusal_code FROM bank_evidence e WHERE attempt_key = $1
         AND row_to_json(e)::text NOT LIKE '%private refusal text%' ORDER BY evidence_id",
    )
    .bind(&key)
    .fetch_all(restarted.pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), 4);
    rows[1..3].sort();
    let expected = (
        "REFUSED_BUT_MOVED".to_owned(),
        Some("ACCOUNT_SUSPENDED".to_owned()),
    );
    assert_eq!(
        rows,
        vec![
            ("NO_ANSWER".to_owned(), None),
            ("CANCELLED".to_owned(), None),
            expected.clone(),
            expected,
        ]
    );
    assert_eq!(
        record(&restarted, &attempt).await.unwrap(),
        Outcome::InquireOnly
    );
    assert_eq!(row_count(&banking).await, 1);
    assert!(banking.transfer_row(&key).await.is_none());
    assert_eq!(banking.bank.reached(&key), 0);
}

#[tokio::test]
async fn bank_evidence_requires_the_original_attempt_and_no_legacy_transfer() {
    let banking = registered().await;
    let database = &banking.database;
    let key = new_request_id();
    let original = payment(&key);
    let answer = Some(&BankLookup::NeverReceived);
    assert!(!observe(database, &original, answer).await.unwrap());
    assert_eq!(
        record(database, &original).await.unwrap(),
        Outcome::Recorded
    );
    let other = new_request_id();
    for changed in [
        payment(&other),
        Attempt {
            payment_id: 11,
            ..payment(&key)
        },
        Attempt {
            merchant_id: 2,
            ..payment(&key)
        },
        Attempt {
            account_id: 2,
            ..payment(&key)
        },
        Attempt {
            amount: 4999,
            ..payment(&key)
        },
        Attempt {
            currency: "USD",
            ..payment(&key)
        },
    ] {
        assert!(!observe(database, &changed, answer).await.unwrap());
    }
    assert!(observe(database, &original, answer).await.unwrap());
    sqlx::query(TRANSFER)
        .bind(&key)
        .execute(database.pool())
        .await
        .unwrap();
    assert!(
        !observe(database, &original, Some(&BankLookup::Cancelled))
            .await
            .unwrap()
    );
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT attempt_key, answer FROM bank_evidence")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(rows, vec![(key, "NEVER_RECEIVED".to_owned())]);
}

#[path = "payout_attempts/evidence_case.rs"]
mod evidence_case;

#[path = "payout_attempts/delivery.rs"]
mod delivery;
