mod support;

use banking_service::adapter::payout_attempt::{Attempt, Outcome, record};
use support::{Banking, Reply, new_request_id, registration};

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
    for sql in [
        "UPDATE payout_attempt SET account_id = $1 WHERE payment_id = 10",
        "DELETE FROM payout_attempt WHERE payment_id = 10 AND account_id <> $1",
    ] {
        let error = sqlx::query(sql)
            .bind(next)
            .execute(banking.database.pool())
            .await
            .unwrap_err();
        assert_eq!(
            error.as_database_error().unwrap().code().as_deref(),
            Some("P0001")
        );
    }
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
