mod support;

use std::time::Duration;

use jaypay_common::{database::Database, metrics::Gauge};
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::{PgStore, migrations},
    },
    application::{Payments, PayoutAuthority, Payouts, Refunds},
    domain::{
        BankAccount, BankAnswer, BankRefusal, Charge, FeeRate, MembershipId, NewPayment,
        PaymentStatus, PayoutAttempt, PayoutEffect, PayoutStatus, Price, QuoteDiscard, RequestId,
        SettlementHold,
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

async fn quote_posted(store: &PgStore, id: i64) {
    let started = store.start_payout(id).await.unwrap().unwrap();
    assert!(
        store
            .payout_posted(id, started.payout_quote())
            .await
            .unwrap()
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
    quote_posted(&store, id).await;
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
    quote_posted(&store, id).await;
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

    quote_posted(&store, id).await;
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
        Some((second.clone(), PayoutStatus::Unconfirmed.into()))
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

#[tokio::test]
async fn no_permit_of_a_payout_is_given_while_the_authority_is_not_with_money() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;
    let payment = claim(&store, "not-with-money").await;
    for written in [
        "SELECT 1",
        "INSERT INTO payout_stop (reason, stopped_at) VALUES ('The ledger does not reconcile', now())",
    ] {
        sqlx::raw_sql(written)
            .execute(database.pool())
            .await
            .unwrap();
        for effect in [PayoutEffect::LedgerEntry, PayoutEffect::BankSend] {
            let permit = store.permit(effect, payment, "payout-of-it").await.unwrap();
            assert_eq!(permit, None, "{written}");
        }
    }
    let permits: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_effect_permit")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(permits, 0);
}

#[tokio::test]
async fn a_stop_of_before_the_handover_is_kept_as_it_was_written_and_gets_its_lift_once() {
    let postgres = Postgres::start().await;
    let (database, _, _) = store(&postgres).await;
    for written in [
        "INSERT INTO payout_stop (reason, stopped_at, cause, stopped_by, reason_code) \
         VALUES ('Under review', now(), 'STAFF', 'manager-kim', 'OTHER')",
        "UPDATE payout_stop SET lifted_by = 'manager-lee', lift_reason = 'The review ended', \
         lifted_at = now()",
    ] {
        sqlx::raw_sql(written)
            .execute(database.pool())
            .await
            .unwrap();
    }

    for change in [
        "UPDATE payout_stop SET reason = 'other'",
        "UPDATE payout_stop SET stopped_by = 'someone-else'",
        "UPDATE payout_stop SET lift_reason = 'again'",
        "DELETE FROM payout_stop",
    ] {
        let refused = sqlx::raw_sql(change)
            .execute(database.pool())
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("payout_stop"),
            "{change}: {refused}"
        );
    }
    let refused = sqlx::raw_sql(
        "INSERT INTO payout_stop (reason, stopped_at, cause) VALUES ('by nobody', now(), 'STAFF')",
    )
    .execute(database.pool())
    .await
    .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("payout_stop_by_staff_names_who_and_why"),
        "{refused}"
    );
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
            "SELECT count(*) FROM pg_class WHERE relname IN ('flyway_schema_history', 'token_entry', 'domain_event_entry_seq', 'durably_outbox')"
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

#[tokio::test]
async fn an_answer_about_an_earlier_quote_changes_nothing_of_the_quote_that_took_its_place() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;
    let id = claim(&store, "quotes").await;
    store.conclude(id, PaymentStatus::Paid).await.unwrap();
    let quote = |payment: Option<payment_service::domain::Payment>| payment.unwrap().payout_quote();

    let first = quote(store.start_payout(id).await.unwrap());
    let dropped = store.discard_quote(id, first).await.unwrap();
    let late_without_a_quote = store.discard_quote(id, first).await.unwrap();
    let posted_late = store.payout_posted(id, first).await.unwrap();
    let second = quote(store.start_payout(id).await.unwrap());
    let late_before_the_ledger = store.discard_quote(id, first).await.unwrap();
    let held_late = store
        .hold_the_quote(id, first, SettlementHold::LedgerRefused)
        .await
        .unwrap();
    let held_by_the_refusal_of_another_quote: Option<String> =
        sqlx::query_scalar("SELECT settlement_hold FROM payment WHERE payment_id = $1")
            .bind(id)
            .fetch_one(database.pool())
            .await
            .unwrap();
    let posted = store.payout_posted(id, second).await.unwrap();
    let late_after_the_ledger = store.discard_quote(id, first).await.unwrap();
    let recorded = store.discard_quote(id, second).await.unwrap();

    assert_eq!((first, second), (1, 3));
    assert_eq!(dropped, QuoteDiscard::Discarded);
    assert_eq!(late_without_a_quote, QuoteDiscard::Replaced);
    assert!(!posted_late);
    assert_eq!(late_before_the_ledger, QuoteDiscard::Replaced);
    assert!(!held_late);
    assert_eq!(held_by_the_refusal_of_another_quote, None);
    assert!(
        store
            .hold_the_quote(id, second, SettlementHold::LedgerRefused)
            .await
            .unwrap()
    );
    assert!(posted);
    assert_eq!(late_after_the_ledger, QuoteDiscard::Replaced);
    assert_eq!(recorded, QuoteDiscard::Kept);
    assert_eq!(quote(store.find(id).await.unwrap()), second);
}

#[tokio::test]
async fn debit_snapshot_keeps_the_payment_state_at_capture() {
    use payment_service::domain::debit_check::Controls;

    let postgres = Postgres::start().await;
    let (_, store, _) = store(&postgres).await;
    let a = claim(&store, "first").await;
    let b = claim(&store, "second").await;
    let before = [
        store.find(a).await.unwrap().unwrap(),
        store.find(b).await.unwrap().unwrap(),
    ];
    let snapshot = store.begin_debit_snapshot(1, 2, 1).await.unwrap();
    assert!(store.conclude(a, PaymentStatus::Paid).await.unwrap());
    let c = claim(&store, "third").await;

    let old = snapshot.finish().await.unwrap();
    assert_eq!(old.controls.boundary.generation, 1);
    assert_ne!(old.controls.boundary.watermark, 0);
    assert_eq!(old.payments, before);
    assert_eq!((old.controls.gross, old.controls.net), (0, 0));
    let expected = Controls::payments(old.controls.boundary, &before).unwrap();
    assert_eq!(old.controls.digests, expected.digests);

    assert!(store.begin_debit_snapshot(2, 2, 1).await.is_err());
    let snapshot = store.begin_debit_snapshot(3, 3, 2).await.unwrap();
    let new = snapshot.finish().await.unwrap();
    let after = [
        store.find(a).await.unwrap().unwrap(),
        store.find(b).await.unwrap().unwrap(),
        store.find(c).await.unwrap().unwrap(),
    ];
    assert_eq!(new.controls.boundary.generation, 3);
    assert_eq!(new.payments, after);
    assert_eq!(new.payments[0].status, PaymentStatus::Paid);
    assert_eq!((new.controls.gross, new.controls.net), (1000, 970));
    let expected = Controls::payments(new.controls.boundary, &after).unwrap();
    assert_eq!(new.controls.digests, expected.digests);
}

#[tokio::test]
async fn debit_snapshot_distinguishes_an_empty_table_from_invalid_bounds() {
    let postgres = Postgres::start().await;
    let (_, store, _) = store(&postgres).await;
    assert!(store.begin_debit_snapshot(0, 1, 1).await.is_err());
    assert!(store.begin_debit_snapshot(1, 0, 1).await.is_err());
    assert!(store.begin_debit_snapshot(1, 1, 0).await.is_err());
    let snapshot = store.begin_debit_snapshot(1, 1, 1).await.unwrap();
    let empty = snapshot.finish().await.unwrap();
    assert!(empty.payments.is_empty());
    assert!(empty.controls.digests.is_empty());
    assert_ne!(empty.controls.boundary.watermark, 0);
    assert_eq!((empty.controls.gross, empty.controls.net), (0, 0));
}

#[tokio::test]
async fn debit_snapshot_refuses_a_future_request_instead_of_omitting_it() {
    let postgres = Postgres::start().await;
    let (database, store, _) = store(&postgres).await;
    claim(&store, "present").await;
    claim(&store, "future").await;
    requested_seconds_ago(&database, "future", -3600.0).await;
    assert!(store.begin_debit_snapshot(1, 2, 1).await.is_err());
}
