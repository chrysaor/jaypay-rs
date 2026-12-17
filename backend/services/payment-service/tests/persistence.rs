mod support;

use std::time::{Duration, Instant};

use jaypay_common::{database::Database, metrics::Gauge};
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::{PgStore, migrations},
    },
    application::{Lifted, Payments, PayoutStops, Payouts, StoreFailed},
    domain::{
        BankAccount, BankAnswer, BankRefusal, Charge, FeeRate, LiftProof, MembershipId, NewPayment,
        PaymentStatus, PayoutAttempt, PayoutStatus, PayoutStop, Price, Reason, ReasonCode,
        RequestId,
    },
};
use sqlx::Error;
use support::Postgres;

const RETRY_AFTER: Duration = Duration::from_secs(60);

async fn store(postgres: &Postgres) -> (Database, PgStore, Gauge) {
    let database = postgres.database().await;
    database.migrate(migrations()).await.unwrap();
    let gauge = Gauge::default();
    (
        database.clone(),
        PgStore::new(
            database,
            gauge.clone(),
            UnpaidGauges::default(),
            MerchantReconciliationGauges::default(),
            payment_service::PAYOUT_FENCE_WAIT,
        ),
        gauge,
    )
}

fn request(request_id: &str, price: i64) -> NewPayment {
    NewPayment {
        request_id: RequestId::parse(request_id).unwrap(),
        payer: MembershipId::parse("1").unwrap(),
        merchant: MembershipId::parse("2").unwrap(),
        price: Price::new(price).unwrap(),
    }
}

fn rate() -> FeeRate {
    FeeRate::new(300).unwrap()
}

async fn claim(store: &PgStore, request_id: &str) -> i64 {
    store
        .claim(
            &request(request_id, 1000),
            rate(),
            Charge {
                fee: 30,
                payout: 970,
            },
        )
        .await
        .unwrap()
        .payment
        .id
}

async fn insert(
    database: &Database,
    request_id: &str,
    price: i64,
    fee_rate: i32,
    fee: i64,
    payout: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, fee, payout, \
         payment_status, requested_at) VALUES ($1, 1, 2, $2, $3, $4, $5, 'REQUESTED', now())",
    )
    .bind(request_id)
    .bind(price)
    .bind(fee_rate)
    .bind(fee)
    .bind(payout)
    .execute(database.pool())
    .await
    .map(|_| ())
}

fn violates(result: Result<(), Error>, constraint: &str) {
    match result {
        Err(Error::Database(failure)) => {
            assert_eq!(failure.constraint(), Some(constraint), "{failure}")
        }
        other => panic!("expected the check {constraint} to refuse the row, got {other:?}"),
    }
}

async fn requested_seconds_ago(database: &Database, request_id: &str, seconds: f64) {
    sqlx::query(
        "UPDATE payment SET requested_at = now() - make_interval(secs => $1) WHERE request_id = $2",
    )
    .bind(seconds)
    .bind(request_id)
    .execute(database.pool())
    .await
    .unwrap();
}

async fn swept(store: &PgStore) -> Vec<String> {
    let mut ids = Vec::new();
    let mut request_ids = Vec::new();
    while let Some(swept) = store.sweep_next(RETRY_AFTER, 2, &ids).await.unwrap() {
        ids.push(swept.payment.id);
        request_ids.push(swept.payment.request.request_id.as_str().to_owned());
    }
    request_ids
        .into_iter()
        .filter(|request_id| request_id.starts_with("sweep-"))
        .collect()
}

async fn scalar<T>(database: &Database, sql: &'static str) -> T
where
    T: Send + Unpin + for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
{
    sqlx::query_scalar(sql)
        .fetch_one(database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn claims_a_request_id_once() {
    let postgres = Postgres::start().await;
    let (_, store, _) = store(&postgres).await;

    let first = store
        .claim(
            &request("once", 1000),
            rate(),
            Charge {
                fee: 30,
                payout: 970,
            },
        )
        .await
        .unwrap();
    let second = store
        .claim(
            &request("once", 2000),
            rate(),
            Charge {
                fee: 60,
                payout: 1940,
            },
        )
        .await
        .unwrap();

    assert!(first.stored_by_this_claim);
    assert!(!second.stored_by_this_claim);
    assert_eq!(second.payment, first.payment);
    assert_eq!(first.payment.status, PaymentStatus::Requested);
    assert_eq!(first.payment.request, request("once", 1000));
    assert_eq!(first.payment.approved_at, None);
}

#[tokio::test]
async fn refuses_rows_the_schema_does_not_allow() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;

    violates(
        insert(&database, "broken", 1000, 300, 30, 1000).await,
        "payment_fee_and_payout_make_the_price",
    );
    violates(
        insert(&database, "zero", 0, 300, 0, 0).await,
        "payment_price_positive",
    );
    violates(
        insert(&database, "rate", 1000, 10001, 1000, 0).await,
        "payment_fee_rate_in_range",
    );
    assert!(
        store
            .claim(
                &request("broken", 1000),
                rate(),
                Charge {
                    fee: 30,
                    payout: 1000
                },
            )
            .await
            .is_err()
    );
    assert_eq!(
        scalar::<i64>(&database, "SELECT count(*) FROM payment").await,
        0
    );
}

#[tokio::test]
async fn settles_only_a_paid_payment_and_only_once() {
    let postgres = Postgres::start().await;
    let (_, store, _) = store(&postgres).await;
    let id = claim(&store, "settle").await;

    assert!(!store.settle(id).await.unwrap());
    assert!(store.conclude(id, PaymentStatus::Paid).await.unwrap());
    assert!(!store.conclude(id, PaymentStatus::Failed).await.unwrap());
    let paid_out = PayoutAttempt {
        payment_id: id,
        attempt: 1,
        account: BankAccount {
            bank_name: "jaybank".to_owned(),
            account_number: "100-1".to_owned(),
        },
    };
    store
        .attempt(&paid_out, &MembershipId::parse("2").unwrap(), 970)
        .await
        .unwrap();
    store
        .answered(&paid_out, &BankAnswer::Landed, Duration::from_secs(3600))
        .await
        .unwrap();
    assert!(store.settle(id).await.unwrap());
    assert!(!store.settle(id).await.unwrap());
    let settled = store.find(id).await.unwrap().unwrap();
    assert_eq!(settled.status, PaymentStatus::Settled);
    assert!(settled.approved_at.is_some());
}

#[tokio::test]
async fn settles_a_paid_payment_only_when_its_last_payout_moved_money() {
    let postgres = Postgres::start().await;
    let (_, store, _) = store(&postgres).await;
    let id = claim(&store, "settle-paid-out").await;
    store.conclude(id, PaymentStatus::Paid).await.unwrap();
    let merchant = MembershipId::parse("2").unwrap();
    let attempt = |number: i32| PayoutAttempt {
        payment_id: id,
        attempt: number,
        account: BankAccount {
            bank_name: "jaybank".to_owned(),
            account_number: format!("100-{number}"),
        },
    };
    let wait = Duration::from_secs(3600);
    let refusal = BankRefusal {
        code: "NO_SUCH_ACCOUNT".to_owned(),
        message: "No such account".to_owned(),
    };

    let without_a_payout = store.settle(id).await.unwrap();
    store.attempt(&attempt(1), &merchant, 970).await.unwrap();
    let unconfirmed = store.settle(id).await.unwrap();
    store
        .answered(&attempt(1), &BankAnswer::Refused(refusal), wait)
        .await
        .unwrap();
    let refused = store.settle(id).await.unwrap();
    store.attempt(&attempt(2), &merchant, 970).await.unwrap();
    store
        .answered(&attempt(2), &BankAnswer::Landed, wait)
        .await
        .unwrap();
    let paid = store.settle(id).await.unwrap();

    assert_eq!(
        (without_a_payout, unconfirmed, refused, paid),
        (false, false, false, true)
    );
    assert_eq!(
        store.find(id).await.unwrap().unwrap().status,
        PaymentStatus::Settled
    );
}

#[tokio::test]
async fn a_failed_payment_has_no_approval_time() {
    let postgres = Postgres::start().await;
    let (_, store, _) = store(&postgres).await;
    let id = claim(&store, "fail").await;

    assert!(store.conclude(id, PaymentStatus::Failed).await.unwrap());
    assert!(!store.conclude(id, PaymentStatus::Paid).await.unwrap());

    let failed = store.find(id).await.unwrap().unwrap();
    assert_eq!(failed.status, PaymentStatus::Failed);
    assert_eq!(failed.approved_at, None);
}

#[tokio::test]
async fn sweeps_a_requested_payment_once_for_each_retry_after_it_waited_up_to_its_attempts() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;
    claim(&store, "sweep-fresh").await;
    let paid = claim(&store, "sweep-paid").await;
    claim(&store, "sweep-due").await;
    store.conclude(paid, PaymentStatus::Paid).await.unwrap();
    requested_seconds_ago(&database, "sweep-paid", 1000.0).await;

    requested_seconds_ago(&database, "sweep-due", 90.0).await;
    assert_eq!(swept(&store).await, ["sweep-due"]);
    assert!(swept(&store).await.is_empty());

    requested_seconds_ago(&database, "sweep-due", 150.0).await;
    assert_eq!(swept(&store).await, ["sweep-due"]);

    requested_seconds_ago(&database, "sweep-due", 1000.0).await;
    assert!(swept(&store).await.is_empty());
    assert_eq!(
        scalar::<i32>(
            &database,
            "SELECT sweep_attempts FROM payment WHERE request_id = 'sweep-due'"
        )
        .await,
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sweeps_at_once_pick_each_payment_once_in_one_wait() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;
    let mut due = Vec::new();
    for number in 0..8 {
        let request_id = format!("sweep-at-once-{number}");
        claim(&store, &request_id).await;
        requested_seconds_ago(&database, &request_id, 90.0).await;
        due.push(request_id);
    }

    let (first, second, third, fourth) =
        tokio::join!(swept(&store), swept(&store), swept(&store), swept(&store));
    let mut picked = [first, second, third, fourth].concat();
    picked.sort();

    assert_eq!(picked, due);
    let counted: Vec<i32> =
        sqlx::query_scalar("SELECT sweep_attempts FROM payment ORDER BY request_id")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(counted, [1; 8]);
}

#[tokio::test]
async fn keeps_one_payout_attempt_for_each_number_with_the_account_it_was_claimed_with() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;
    let id = claim(&store, "payout").await;
    store.conclude(id, PaymentStatus::Paid).await.unwrap();
    let merchant = MembershipId::parse("2").unwrap();
    let account = |number: &str| BankAccount {
        bank_name: "jaybank".to_owned(),
        account_number: number.to_owned(),
    };
    let first = PayoutAttempt {
        payment_id: id,
        attempt: 1,
        account: account("100-1"),
    };

    let refusal = BankRefusal {
        code: "NO_SUCH_ACCOUNT".to_owned(),
        message: "No such account".to_owned(),
    };
    let wait = Duration::from_secs(3600);

    let (claimed, _, inserted) = store.attempt(&first, &merchant, 970).await.unwrap();
    let (again, _, inserted_again) = store
        .attempt(
            &PayoutAttempt {
                account: account("300-1"),
                ..first.clone()
            },
            &merchant,
            970,
        )
        .await
        .unwrap();
    let too_early = store
        .attempt(
            &PayoutAttempt {
                payment_id: id,
                attempt: 2,
                account: account("300-1"),
            },
            &merchant,
            970,
        )
        .await
        .unwrap();
    let refused = store
        .answered(&claimed, &BankAnswer::Refused(refusal.clone()), wait)
        .await
        .unwrap();
    let kept = store
        .answered(&claimed, &BankAnswer::Landed, wait)
        .await
        .unwrap();
    let (second, unconfirmed, second_inserted) = store
        .attempt(
            &PayoutAttempt {
                payment_id: id,
                attempt: 2,
                account: account("300-1"),
            },
            &merchant,
            970,
        )
        .await
        .unwrap();
    let (current, _, current_inserted) = store.attempt(&first, &merchant, 970).await.unwrap();

    assert_eq!(claimed, first);
    assert_eq!(again, first);
    assert_eq!(too_early, (first.clone(), PayoutStatus::Unconfirmed, false));
    assert_eq!(
        (inserted, inserted_again, second_inserted, current_inserted),
        (true, false, true, false)
    );
    assert_eq!(
        (refused, kept),
        (
            (PayoutStatus::Refused, true),
            (PayoutStatus::Refused, false)
        )
    );
    assert_eq!(second.attempt, 2);
    assert_eq!(second.account, account("300-1"));
    assert_eq!(unconfirmed, PayoutStatus::Unconfirmed);
    assert_eq!(current, second);
    assert_eq!(
        store.last_attempt(id).await.unwrap(),
        Some((second.clone(), PayoutStatus::Unconfirmed))
    );
    let payouts: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT request_id, bank_account_number, payout_status FROM payout ORDER BY payout_id",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert_eq!(
        payouts,
        [
            (
                format!("settlement-{id}"),
                "100-1".to_owned(),
                "REFUSED".to_owned()
            ),
            (
                format!("settlement-{id}-2"),
                "300-1".to_owned(),
                "UNCONFIRMED".to_owned()
            ),
        ]
    );
}

fn lifted_by_jay(note: &str) -> Reason {
    Reason {
        code: ReasonCode::Other,
        note: note.to_owned(),
        reference: None,
        staff: "jay".to_owned(),
    }
}

fn proof_of_run(run_id: i64) -> LiftProof {
    LiftProof {
        run_id,
        asked_at: Instant::now(),
        holds_for: Duration::from_secs(15),
    }
}

#[tokio::test]
async fn keeps_one_stop_in_force_and_lifts_only_the_stop_it_is_given_once_with_its_proof() {
    let postgres = Postgres::start().await;
    let (database, store, gauge) = store(&postgres).await;

    assert_eq!(store.latest().await.unwrap(), None);
    assert_eq!(store.in_force(None).await.unwrap(), None);
    store.stop("first", Some(11)).await.unwrap();
    store.stop("second", Some(12)).await.unwrap();

    assert_eq!(gauge.get(), 1);
    let first = store.in_force(None).await.unwrap().unwrap();
    assert_eq!(store.latest().await.unwrap(), Some(first.clone()));
    assert!(first.active());
    assert_eq!(
        (first.reason.as_str(), first.run_id, first.latest_run_id),
        ("first", Some(11), Some(12))
    );
    store
        .stop("an older run that answered late", Some(10))
        .await
        .unwrap();
    store.stop("no run named", None).await.unwrap();
    assert_eq!(store.in_force(None).await.unwrap(), Some(first.clone()));
    for outrun in [11, 12] {
        assert_eq!(
            store
                .lift(
                    &first,
                    &lifted_by_jay("too old"),
                    Some(&proof_of_run(outrun))
                )
                .await,
            Ok(Lifted::Outrun { run_id: 12 })
        );
    }
    let read_before = PayoutStop {
        latest_run_id: None,
        ..first.clone()
    };
    store
        .stop("seen again while the lift read", Some(40))
        .await
        .unwrap();
    assert_eq!(
        store
            .lift(
                &read_before,
                &lifted_by_jay("too old"),
                Some(&proof_of_run(39))
            )
            .await,
        Ok(Lifted::Outrun { run_id: 40 })
    );
    assert_eq!(gauge.get(), 1);

    let too_old = LiftProof {
        holds_for: Duration::ZERO,
        ..proof_of_run(41)
    };
    assert_eq!(
        store
            .lift(&first, &lifted_by_jay("too late"), Some(&too_old))
            .await,
        Ok(Lifted::ProofExpired)
    );
    assert_eq!(
        store.lift(&first, &lifted_by_jay("no proof"), None).await,
        Err(StoreFailed)
    );
    let still = store.in_force(None).await.unwrap().unwrap();
    assert_eq!((still.id, still.latest_run_id), (first.id, Some(40)));
    assert_eq!(gauge.get(), 1);

    let Lifted::Lifted(lifted) = store
        .lift(&first, &lifted_by_jay("corrected"), Some(&proof_of_run(41)))
        .await
        .unwrap()
    else {
        panic!("the stop in force is lifted with a proof");
    };
    assert_eq!(gauge.get(), 0);
    assert!(!lifted.active());
    assert_eq!((lifted.id, lifted.run_id), (first.id, Some(11)));
    let lift = lifted.lift.as_ref().unwrap();
    assert_eq!(
        (lift.lifted_by.as_str(), lift.reason.as_str(), lift.run_id),
        ("jay", "corrected", Some(41))
    );
    assert_eq!(
        store
            .lift(&first, &lifted_by_jay("again"), Some(&proof_of_run(42)))
            .await,
        Ok(Lifted::NotInForce)
    );
    assert_eq!(store.latest().await.unwrap(), Some(*lifted));

    store.stop("third", None).await.unwrap();
    let third = store.in_force(None).await.unwrap().unwrap();
    assert_eq!((third.reason.as_str(), third.run_id), ("third", None));
    assert_eq!(
        store
            .lift(
                &first,
                &lifted_by_jay("the stop before"),
                Some(&proof_of_run(43))
            )
            .await,
        Ok(Lifted::NotInForce)
    );
    assert_eq!(store.in_force(None).await.unwrap(), Some(third));
    assert_eq!(gauge.get(), 1);
    assert_eq!(
        scalar::<i64>(&database, "SELECT count(*) FROM payout_stop").await,
        2
    );
}

#[tokio::test]
async fn a_stop_by_staff_is_lifted_without_a_run_and_a_stop_of_one_merchant_only_for_that_merchant()
{
    let postgres = Postgres::start().await;
    let (_, store, gauge) = store(&postgres).await;
    let merchant = MembershipId::parse("7").unwrap();
    let other = MembershipId::parse("8").unwrap();
    let whole = store
        .stop_by_staff(None, &lifted_by_jay("a bank holiday"))
        .await
        .unwrap()
        .unwrap();
    let of_one = store
        .stop_by_staff(Some(&merchant), &lifted_by_jay("a dispute"))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(store.in_force(Some(&other)).await.unwrap(), None);
    assert_eq!(
        store.in_force(Some(&merchant)).await.unwrap(),
        Some(of_one.clone())
    );
    let Lifted::Lifted(lifted) = store
        .lift(&of_one, &lifted_by_jay("settled"), None)
        .await
        .unwrap()
    else {
        panic!("the stop of the merchant is lifted");
    };
    assert_eq!(lifted.lift.as_ref().unwrap().run_id, None);
    assert_eq!(gauge.get(), 1);
    assert_eq!(store.in_force(None).await.unwrap(), Some(whole.clone()));

    assert!(matches!(
        store.lift(&whole, &lifted_by_jay("over"), None).await,
        Ok(Lifted::Lifted(_))
    ));
    assert_eq!(gauge.get(), 0);
}

async fn sql(database: &Database, statement: &str) -> Result<(), Error> {
    sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
        .execute(database.pool())
        .await
        .map(|_| ())
}

fn kept_by_the_trigger(result: Result<(), Error>) {
    match result {
        Err(Error::Database(failure)) => assert!(
            failure
                .message()
                .contains("A row of payout_stop only gets its lift, once"),
            "{failure}"
        ),
        other => panic!("expected the trigger to keep the row, got {other:?}"),
    }
}

const PLAIN_LIFT: &str =
    "UPDATE payout_stop SET lifted_by = 'jay', lift_reason = 'corrected', lifted_at = now()";

#[tokio::test]
async fn the_schema_lifts_a_ledger_stop_only_with_the_run_of_its_lift_and_keeps_both_runs() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;

    violates(
        sql(
            &database,
            "INSERT INTO payout_stop (reason, stopped_at, run_id) VALUES ('r', now(), 0)",
        )
        .await,
        "payout_stop_run_id_positive",
    );
    violates(
        sql(
            &database,
            "INSERT INTO payout_stop (reason, stopped_at, lift_run_id) VALUES ('r', now(), 5)",
        )
        .await,
        "payout_stop_in_force_has_no_lift_run",
    );
    store.stop("the ledger is off", Some(11)).await.unwrap();

    violates(
        sql(&database, PLAIN_LIFT).await,
        "payout_stop_ledger_lift_requires_evidence",
    );
    for not_a_run in ["0", "-4"] {
        let lift = format!("{PLAIN_LIFT}, lift_run_id = {not_a_run}");
        match sql(&database, &lift).await {
            Err(Error::Database(failure)) => assert!(
                [
                    "payout_stop_ledger_lift_requires_evidence",
                    "payout_stop_lift_run_id_positive",
                    "payout_stop_lift_run_id_after_every_mismatch"
                ]
                .contains(&failure.constraint().unwrap_or_default()),
                "{failure}"
            ),
            other => panic!("expected a check to refuse the run {not_a_run}, got {other:?}"),
        }
    }
    kept_by_the_trigger(sql(&database, "UPDATE payout_stop SET run_id = 12").await);
    kept_by_the_trigger(sql(&database, "UPDATE payout_stop SET run_id = NULL").await);
    kept_by_the_trigger(sql(&database, "UPDATE payout_stop SET lift_run_id = 13").await);
    violates(
        sql(&database, "UPDATE payout_stop SET latest_run_id = 11").await,
        "payout_stop_latest_run_id_after_run_id",
    );
    sql(&database, "UPDATE payout_stop SET latest_run_id = 12")
        .await
        .unwrap();
    for not_newer in ["5", "NULL"] {
        kept_by_the_trigger(
            sql(
                &database,
                &format!("UPDATE payout_stop SET latest_run_id = {not_newer}"),
            )
            .await,
        );
    }
    violates(
        sql(&database, &format!("{PLAIN_LIFT}, lift_run_id = 12")).await,
        "payout_stop_lift_run_id_after_every_mismatch",
    );
    violates(
        sql(
            &database,
            "INSERT INTO payout_stop (reason, stopped_at, cause, merchant_id, stopped_by, reason_code, latest_run_id) \
             VALUES ('r', now(), 'STAFF', 7, 'jay', 'OTHER', 5)",
        )
        .await,
        "payout_stop_latest_run_id_of_the_ledger",
    );
    assert_eq!(
        scalar::<i64>(
            &database,
            "SELECT count(*) FROM payout_stop WHERE lifted_at IS NULL AND run_id = 11 AND lift_run_id IS NULL"
        )
        .await,
        1
    );

    sql(&database, &format!("{PLAIN_LIFT}, lift_run_id = 13"))
        .await
        .unwrap();

    kept_by_the_trigger(sql(&database, "UPDATE payout_stop SET lift_run_id = 14").await);
    kept_by_the_trigger(sql(&database, "UPDATE payout_stop SET latest_run_id = 30").await);
    kept_by_the_trigger(sql(&database, "UPDATE payout_stop SET lift_run_id = NULL").await);
    kept_by_the_trigger(sql(&database, "UPDATE payout_stop SET run_id = 12").await);
    let kept: (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT run_id, lift_run_id FROM payout_stop")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(kept, (Some(11), Some(13)));
}

#[tokio::test]
async fn migrating_again_or_from_several_instances_at_once_changes_nothing() {
    let postgres = Postgres::start().await;
    let first = postgres.database().await;
    let second = postgres.database().await;

    let (one, other) = tokio::join!(first.migrate(migrations()), second.migrate(migrations()));
    one.unwrap();
    other.unwrap();
    first.migrate(migrations()).await.unwrap();

    assert_eq!(
        scalar::<i64>(&first, "SELECT count(*) FROM _sqlx_migrations").await,
        i64::try_from(migrations().iter().count()).unwrap()
    );
    assert_eq!(
        scalar::<i64>(
            &first,
            "SELECT count(*) FROM pg_class WHERE relname IN ('flyway_schema_history', 'token_entry', 'domain_event_entry_seq')"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn keeps_its_checks_on_amounts_and_puts_none_on_a_status() {
    let postgres = Postgres::start().await;
    let (database, _, _) = store(&postgres).await;
    insert(&database, "taken", 1000, 300, 30, 970)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) VALUES (1, 100, 'ACTIVE')",
    )
    .execute(database.pool())
    .await
    .unwrap();

    let checks: Vec<String> =
        sqlx::query_scalar("SELECT conname::text FROM pg_constraint WHERE contype = 'c'")
            .fetch_all(database.pool())
            .await
            .unwrap();
    for kept in [
        "payment_price_positive",
        "payment_fee_rate_in_range",
        "payment_fee_and_payout_make_the_price",
        "merchant_fee_rate_in_range",
        "payout_amount_not_negative",
        "payout_stop_lifted_by_someone_with_a_reason",
    ] {
        assert!(
            checks.iter().any(|check| check == kept),
            "{kept}: {checks:?}"
        );
    }
    for column in [
        "UPDATE payment SET payment_status = 'ADDED_IN_A_LATER_VERSION'",
        "UPDATE merchant SET merchant_status = 'ADDED_IN_A_LATER_VERSION'",
    ] {
        let changed = sqlx::query(column)
            .execute(database.pool())
            .await
            .unwrap()
            .rows_affected();
        assert!(changed > 0, "{column}");
    }
}
