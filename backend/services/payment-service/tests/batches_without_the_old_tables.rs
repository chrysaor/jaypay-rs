mod support;

use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, metrics::Gauge, metrics::Metrics};
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::{Payments, PayoutBatches, Payouts, Refunds},
    domain::{
        BankAccount, MembershipId, PayoutAttempt, QuoteDiscard,
        payout_batch::{BatchOutcome, PageSettled, PayoutBatch, QuotedForBatch},
    },
};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::{Payment, Postgres};
use time::{Date, Duration, Month, OffsetDateTime};
use uuid::Uuid;

const SENT: i64 = 970;
const THE_OLD_TABLES: [&str; 3] = ["payout", "payout_payment", "old_payout_handover"];
const BEFORE_THE_MARK: i64 = 79;
const WITH_THE_MARK: i64 = 81;

fn payout_day() -> Date {
    Date::from_calendar_date(2027, Month::January, 18).unwrap()
}

fn tokyo() -> BusinessZone {
    BusinessZone::named("Asia/Tokyo").unwrap()
}

fn midnight_in_tokyo() -> OffsetDateTime {
    payout_day().midnight().assume_utc() - Duration::hours(9)
}

fn store_of(database: Database) -> PgStore {
    PgStore::new(
        database,
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
    )
}

fn store(service: &Payment) -> PgStore {
    store_of(service.database.clone())
}

async fn without_the_old_tables(service: &Payment) -> PgStore {
    let role = format!("batches_{}", Uuid::now_v7().simple());
    for statement in [
        format!("CREATE ROLE {role} LOGIN"),
        format!("GRANT ALL ON ALL TABLES IN SCHEMA public TO {role}"),
        format!("GRANT ALL ON ALL SEQUENCES IN SCHEMA public TO {role}"),
        format!("REVOKE ALL ON {} FROM {role}", THE_OLD_TABLES.join(", ")),
    ] {
        sqlx::raw_sql(AssertSqlSafe(statement))
            .execute(service.database.pool())
            .await
            .unwrap();
    }
    let url = service
        .postgres
        .url
        .replace("//jaypay@", &format!("//{role}@"));
    let database = Database::connect(&url, None, &Metrics::default())
        .await
        .unwrap();
    for table in THE_OLD_TABLES {
        let refused = sqlx::raw_sql(AssertSqlSafe(format!("SELECT 1 FROM {table}")))
            .execute(database.pool())
            .await
            .unwrap_err();
        assert_eq!(
            refused
                .as_database_error()
                .and_then(|refused| refused.code())
                .as_deref(),
            Some("42501"),
            "{table}"
        );
    }
    store_of(database)
}

async fn change(service: &Payment, sql: &'static str, payment: i64) {
    let changed = sqlx::query(sql)
        .bind(payment)
        .execute(service.database.pool())
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1, "{sql}");
}

async fn approved_before_the_day(service: &Payment, merchant: &str) -> i64 {
    let payment = service.paid(merchant, SENT).await;
    sqlx::query("UPDATE payment SET approved_at = $2 WHERE payment_id = $1")
        .bind(payment)
        .bind(midnight_in_tokyo() - Duration::hours(1))
        .execute(service.database.pool())
        .await
        .unwrap();
    payment
}

async fn quote(store: &PgStore, merchant: &MembershipId) -> Vec<payment_service::domain::Payment> {
    match store
        .quote_for_a_batch(merchant, payout_day(), &tokyo(), 10)
        .await
        .unwrap()
    {
        QuotedForBatch::Payouts(payouts) => payouts,
        QuotedForBatch::NothingLeft => Vec::new(),
        other => panic!("{other:?}"),
    }
}

async fn started_amount(store: &PgStore, merchant: &MembershipId) -> Option<i64> {
    store
        .merchants_due(payout_day(), &tokyo())
        .await
        .unwrap()
        .into_iter()
        .find(|due| &due.merchant == merchant)
        .map(|due| due.started_amount)
}

async fn mark_of(service: &Payment, payment: i64) -> Option<String> {
    sqlx::query_scalar("SELECT batch_source FROM payout_preparation WHERE payment_id = $1")
        .bind(payment)
        .fetch_optional(service.database.pool())
        .await
        .unwrap()
        .flatten()
}

const AN_ATTEMPT_OF_THE_OLD_SENDER: &str = "\
WITH sent AS (INSERT INTO payout (amount, merchant_id, requested_at, request_id, \
    bank_account_number, bank_name, payout_status) \
  SELECT payout, franchise_id, now(), 'settlement-' || payment_id, '100-1', 'jaybank', 'UNCONFIRMED' \
  FROM payment WHERE payment_id = $1 RETURNING payout_id) \
INSERT INTO payout_payment (payout_id, payment_id, attempt) SELECT payout_id, $1, 1 FROM sent";
const QUOTED_AND_RECORDED: &str = "\
UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
  payout_fee = fee, payout_quote = 1, payout_posted_at = now() WHERE payment_id = $1";

#[tokio::test]
async fn the_payments_of_a_batch_are_chosen_without_the_tables_of_the_old_sender() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let first = approved_before_the_day(&service, &merchant).await;
    let second = approved_before_the_day(&service, &merchant).await;
    let store = without_the_old_tables(&service).await;
    let merchant = MembershipId::parse(&merchant).unwrap();

    let new = store.merchants_due(payout_day(), &tokyo()).await.unwrap();
    assert_eq!(
        new.iter().map(|due| due.new_payments).collect::<Vec<_>>(),
        [2]
    );
    let quoted = quote(&store, &merchant).await;
    let due = store
        .due_of(&merchant, payout_day(), &tokyo())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        quoted.iter().map(|payment| payment.id).collect::<Vec<_>>(),
        [first, second]
    );
    assert_eq!((due.new_payments, due.started_amount), (0, 2 * SENT));
    assert_eq!(started_amount(&store, &merchant).await, Some(2 * SENT));
}

#[tokio::test]
async fn a_run_that_starts_again_goes_on_to_the_end_without_the_tables_of_the_old_sender() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    approved_before_the_day(&service, &merchant).await;
    approved_before_the_day(&service, &merchant).await;
    let store = without_the_old_tables(&service).await;
    let merchant = MembershipId::parse(&merchant).unwrap();
    quote(&store, &merchant).await;

    let again = store.payouts_to_ask_again(&merchant, 0, 10).await.unwrap();
    assert_eq!(again.len(), 2);
    assert_eq!(store.payouts_without_an_answer(&merchant).await.unwrap(), 2);
    let recorded: Vec<&payment_service::domain::Payment> = again.iter().collect();
    let took = store
        .note_what_the_ledger_took(&[], &recorded)
        .await
        .unwrap();
    assert_eq!(took.len(), 2);
    assert_eq!(store.payouts_without_an_answer(&merchant).await.unwrap(), 0);
    assert!(
        store
            .payouts_to_ask_again(&merchant, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let batch = PayoutBatch {
        batch_id: Uuid::now_v7(),
        merchant: merchant.clone(),
        payout_day: payout_day(),
        amount: 2 * SENT,
        payments: 2,
        made_at: midnight_in_tokyo(),
    };
    let payments: Vec<i64> = again.iter().map(|payment| payment.id).collect();
    store.keep_batch(&batch).await.unwrap();
    store.keep_batch(&batch).await.unwrap();
    assert_eq!(
        store
            .link_payments(&batch, &payments)
            .await
            .unwrap()
            .unwrap()
            .len(),
        2
    );
    assert!(store.linked_whole(&batch).await.unwrap());
    assert_eq!(started_amount(&store, &merchant).await, None);
    assert_eq!(store.batches_to_follow().await.unwrap().len(), 1);
    let moved = BatchOutcome::Moved {
        transaction_number: 71,
        return_number: None,
    };
    store.conclude_batch(&batch, moved).await.unwrap();
    let PageSettled::Page { settled, more } = store.settle_payments(&batch, 10).await.unwrap()
    else {
        panic!("a batch that moved settles");
    };

    assert_eq!((settled.len(), more), (2, false));
    for payment in payments {
        assert_eq!(service.status_of(payment).await, "SETTLED");
    }
}

#[tokio::test]
async fn an_amount_the_ledger_no_longer_takes_is_dropped_and_quoted_again_without_the_tables_of_the_old_sender()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = approved_before_the_day(&service, &merchant).await;
    let store = without_the_old_tables(&service).await;
    let merchant = MembershipId::parse(&merchant).unwrap();
    let quoted = quote(&store, &merchant).await;

    let dropped = store
        .discard_quote(payment, quoted[0].payout_quote())
        .await
        .unwrap();

    assert_eq!(dropped, QuoteDiscard::Discarded);
    assert_eq!(started_amount(&store, &merchant).await, Some(0));
    let again = quote(&store, &merchant).await;
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].payout_quote(), quoted[0].payout_quote() + 2);
    assert_eq!(started_amount(&store, &merchant).await, Some(SENT));
}

#[tokio::test]
async fn a_payout_an_offset_took_whole_is_settled_without_the_tables_of_the_old_sender() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = approved_before_the_day(&service, &merchant).await;
    let store = without_the_old_tables(&service).await;
    let merchant = MembershipId::parse(&merchant).unwrap();
    quote(&store, &merchant).await;
    change(
        &service,
        "UPDATE payment SET payout_offset = payout_owed, payout_posted_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;

    let again = store.payouts_to_ask_again(&merchant, 0, 10).await.unwrap();
    let settled = store
        .settle_what_the_offset_took_whole(payment)
        .await
        .unwrap();

    assert_eq!(again.len(), 1);
    assert!(settled);
    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(started_amount(&store, &merchant).await, None);
}

#[tokio::test]
async fn a_payment_the_old_sender_tried_is_not_quoted_for_a_batch_although_it_has_no_amount() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = approved_before_the_day(&service, &merchant).await;
    change(
        &service,
        "UPDATE payment SET payout_started_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    change(&service, AN_ATTEMPT_OF_THE_OLD_SENDER, payment).await;
    let store = store(&service);
    let merchant = MembershipId::parse(&merchant).unwrap();

    let due = store.merchants_due(payout_day(), &tokyo()).await.unwrap();
    let quoted = quote(&store, &merchant).await;

    assert!(due.is_empty(), "{due:?}");
    assert!(quoted.is_empty(), "{quoted:?}");
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation")
            .await,
        0
    );
}

#[tokio::test]
async fn a_row_the_batches_did_not_write_takes_a_payment_into_no_batch() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let of_another_release = approved_before_the_day(&service, &merchant).await;
    let tried = approved_before_the_day(&service, &merchant).await;
    for payment in [of_another_release, tried] {
        change(&service, QUOTED_AND_RECORDED, payment).await;
        change(
            &service,
            "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
            payment,
        )
        .await;
    }
    change(&service, AN_ATTEMPT_OF_THE_OLD_SENDER, tried).await;
    let store = store(&service);
    let merchant = MembershipId::parse(&merchant).unwrap();

    assert_eq!(started_amount(&store, &merchant).await, None);
    assert_eq!(store.payouts_without_an_answer(&merchant).await.unwrap(), 0);
    assert!(
        store
            .payouts_to_ask_again(&merchant, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(mark_of(&service, of_another_release).await, None);
}

#[tokio::test]
async fn a_quote_marks_a_row_of_another_release_once_its_amount_was_dropped() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = approved_before_the_day(&service, &merchant).await;
    change(
        &service,
        "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
        payment,
    )
    .await;
    let store = store(&service);
    let merchant = MembershipId::parse(&merchant).unwrap();

    let quoted = quote(&store, &merchant).await;

    assert_eq!(quoted.len(), 1);
    assert_eq!(mark_of(&service, payment).await.as_deref(), Some("QUOTE"));
    assert_eq!(started_amount(&store, &merchant).await, Some(SENT));
}

#[tokio::test]
async fn a_quote_leaves_a_row_a_sender_of_before_claimed_as_it_is() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = approved_before_the_day(&service, &merchant).await;
    change(
        &service,
        "INSERT INTO payout_preparation (payment_id, claimed_at, account_id, control_incarnation, \
           obligation_revision) VALUES ($1, now(), 1, gen_random_uuid(), 1)",
        payment,
    )
    .await;
    let store = store(&service);
    let merchant = MembershipId::parse(&merchant).unwrap();

    quote(&store, &merchant).await;

    assert_eq!(mark_of(&service, payment).await, None);
    assert_eq!(started_amount(&store, &merchant).await, None);
}

#[tokio::test]
async fn the_old_sender_writes_no_attempt_for_a_payment_of_the_batches() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = approved_before_the_day(&service, &merchant).await;
    let store = store(&service);
    let member = MembershipId::parse(&merchant).unwrap();
    quote(&store, &member).await;
    change(
        &service,
        "UPDATE payment SET payout_posted_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    let first = PayoutAttempt {
        payment_id: payment,
        attempt: 1,
        account: BankAccount {
            bank_name: "jaybank".to_owned(),
            account_number: "100-1".to_owned(),
        },
    };

    let written = store.attempt(&first, &member, SENT).await.unwrap();

    assert_eq!(written, None);
    assert_eq!(
        service.count("SELECT count(*) FROM payout_payment").await,
        0
    );
    assert_eq!(started_amount(&store, &member).await, Some(SENT));
}

#[tokio::test]
async fn a_quote_and_the_old_sender_at_once_leave_a_payment_to_one_of_them() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let member = MembershipId::parse(&merchant).unwrap();
    let mut payments = Vec::new();
    for _ in 0..12 {
        payments.push(approved_before_the_day(&service, &merchant).await);
    }
    let batches = store(&service);
    let old = store(&service);
    let (of_the_batches, of_the_old_sender) = (service.database.clone(), service.database.clone());
    let quoting = {
        let member = member.clone();
        tokio::spawn(async move {
            let mut quoted = 0;
            loop {
                match batches
                    .quote_for_a_batch(&member, payout_day(), &tokyo(), 1)
                    .await
                    .unwrap()
                {
                    QuotedForBatch::Payouts(payouts) => {
                        for payout in &payouts {
                            sqlx::query(
                                "UPDATE payment SET payout_posted_at = now() \
                                 WHERE payment_id = $1 AND payout_quote = $2",
                            )
                            .bind(payout.id)
                            .bind(payout.payout_quote())
                            .execute(of_the_batches.pool())
                            .await
                            .unwrap();
                        }
                        quoted += payouts.len();
                    }
                    QuotedForBatch::NothingLeft => break,
                    QuotedForBatch::AnotherRunQuotes => tokio::task::yield_now().await,
                    other => panic!("{other:?}"),
                }
            }
            quoted
        })
    };
    let sending = {
        let member = member.clone();
        let payments = payments.clone();
        tokio::spawn(async move {
            let mut written = 0;
            for payment in payments.into_iter().rev() {
                if let Some(started) = old.start_payout(payment).await.unwrap() {
                    sqlx::query(
                        "UPDATE payment SET payout_posted_at = now() \
                         WHERE payment_id = $1 AND payout_quote = $2",
                    )
                    .bind(started.id)
                    .bind(started.payout_quote())
                    .execute(of_the_old_sender.pool())
                    .await
                    .unwrap();
                }
                let first = PayoutAttempt {
                    payment_id: payment,
                    attempt: 1,
                    account: BankAccount {
                        bank_name: "jaybank".to_owned(),
                        account_number: "100-1".to_owned(),
                    },
                };
                if old.attempt(&first, &member, SENT).await.unwrap().is_some() {
                    written += 1;
                }
            }
            written
        })
    };
    let (quoted, written) = (quoting.await.unwrap(), sending.await.unwrap());

    assert_eq!(quoted + written, 12, "{quoted} quoted, {written} written");
    assert_eq!(
        service
            .count(
                "SELECT count(*) FROM payout_preparation marked \
                 WHERE marked.batch_source IS NOT NULL \
                   AND EXISTS (SELECT 1 FROM payout_payment tried WHERE tried.payment_id = marked.payment_id)"
            )
            .await,
        0
    );
    assert_eq!(
        started_amount(&store(&service), &member).await,
        (quoted > 0).then_some(i64::try_from(quoted).unwrap() * SENT)
    );
}

async fn payment_of_before(connection: &mut PgConnection) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
           fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, \
           payout_started_at, payout_owed, payout_offset, payout_fee, payout_quote, payout_posted_at) \
         VALUES (gen_random_uuid()::text, 7, 8, 1270, 300, 300, 970, 'PAID', now(), now(), \
           now(), 970, 0, 300, 1, now()) RETURNING payment_id",
    )
    .fetch_one(connection)
    .await
    .unwrap()
}

async fn with(connection: &mut PgConnection, sql: &'static str, payment: i64) {
    let changed = sqlx::query(sql)
        .bind(payment)
        .execute(connection)
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1, "{sql}");
}

const A_ROW: &str = "INSERT INTO payout_preparation (payment_id) VALUES ($1)";
const A_CLAIMED_ROW: &str = "\
INSERT INTO payout_preparation (payment_id, claimed_at, account_id, control_incarnation, obligation_revision) \
VALUES ($1, now(), 1, gen_random_uuid(), 1)";
const A_HANDOVER_OF_AN_ATTEMPT: &str = "\
INSERT INTO old_payout_handover (payment_id, run_id, sent, attempts, staff, reason_code, reason) \
VALUES ($1, gen_random_uuid(), 970, ARRAY['settlement-' || $1], 'admin-kim', 'SYSTEM_FAULT', 'Cutover')";
const A_RAISE: &str = "\
INSERT INTO old_payout_handover (payment_id, run_id, sent, attempts, staff, reason_code, reason) \
VALUES ($1, gen_random_uuid(), 970, '{}', 'admin-kim', 'SYSTEM_FAULT', 'Cutover')";
const TAKEN: &str = "UPDATE old_payout_handover SET handed_over_at = now() WHERE payment_id = $1";
const REFUSED: &str = "\
UPDATE old_payout_handover SET refused_as = 'OLD_TRANSFER_MOVED', refused_at = now() WHERE payment_id = $1";
const WITHOUT_AN_AMOUNT: &str = "\
UPDATE payment SET payout_started_at = NULL, payout_owed = NULL, payout_offset = NULL, payout_fee = NULL, \
  payout_posted_at = NULL WHERE payment_id = $1";

#[tokio::test]
async fn the_rows_of_before_are_marked_by_what_the_tables_of_the_old_sender_say_of_them() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(BEFORE_THE_MARK, &mut connection)
        .await
        .unwrap();
    let mut kept = Vec::new();
    for (state, mark) in [
        (&[A_ROW][..], Some("QUOTE")),
        (&[A_ROW, A_RAISE, TAKEN], Some("RAISE")),
        (
            &[
                A_ROW,
                AN_ATTEMPT_OF_THE_OLD_SENDER,
                A_HANDOVER_OF_AN_ATTEMPT,
                TAKEN,
            ],
            Some("HANDOVER"),
        ),
        (&[A_ROW, A_HANDOVER_OF_AN_ATTEMPT, TAKEN], Some("HANDOVER")),
        (&[A_ROW, AN_ATTEMPT_OF_THE_OLD_SENDER], None),
        (
            &[
                A_ROW,
                AN_ATTEMPT_OF_THE_OLD_SENDER,
                A_HANDOVER_OF_AN_ATTEMPT,
            ],
            None,
        ),
        (
            &[
                A_ROW,
                AN_ATTEMPT_OF_THE_OLD_SENDER,
                A_HANDOVER_OF_AN_ATTEMPT,
                REFUSED,
            ],
            None,
        ),
        (&[A_ROW, A_RAISE], None),
        (&[A_CLAIMED_ROW], None),
    ] {
        let payment = payment_of_before(&mut connection).await;
        for sql in state {
            with(&mut connection, sql, payment).await;
        }
        kept.push((payment, mark, state));
    }
    let tried_without_an_amount = payment_of_before(&mut connection).await;
    with(
        &mut connection,
        AN_ATTEMPT_OF_THE_OLD_SENDER,
        tried_without_an_amount,
    )
    .await;
    with(&mut connection, WITHOUT_AN_AMOUNT, tried_without_an_amount).await;
    let new = payment_of_before(&mut connection).await;
    with(&mut connection, WITHOUT_AN_AMOUNT, new).await;

    postgres
        .migrations()
        .run_to(WITH_THE_MARK, &mut connection)
        .await
        .unwrap();

    for (payment, mark, state) in kept {
        let marked: Option<String> =
            sqlx::query_scalar("SELECT batch_source FROM payout_preparation WHERE payment_id = $1")
                .bind(payment)
                .fetch_one(&mut connection)
                .await
                .unwrap();
        assert_eq!(marked.as_deref(), mark, "{state:?}");
    }
    for (payment, started) in [(tried_without_an_amount, true), (new, false)] {
        let known: bool = sqlx::query_scalar(
            "SELECT payout_started_at IS NOT NULL FROM payment WHERE payment_id = $1",
        )
        .bind(payment)
        .fetch_one(&mut connection)
        .await
        .unwrap();
        assert_eq!(known, started);
    }
    let of_0_22_0 = payment_of_before(&mut connection).await;
    with(&mut connection, A_ROW, of_0_22_0).await;
    with(
        &mut connection,
        "UPDATE payout_preparation SET claimed_at = now(), account_id = 1, \
           control_incarnation = gen_random_uuid(), obligation_revision = 1 \
         WHERE payment_id = $1 AND claimed_at IS NULL",
        of_0_22_0,
    )
    .await;
}
