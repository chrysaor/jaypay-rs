mod support;

use payment_service::Policy;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;
use support::{
    Payment, Postgres,
    jaypay::{FIRST_JOURNALLED, Ledger},
    test_policy,
};

const SETTLED_BEFORE: i64 = 2_000;
const BEFORE_THE_RETURNS_ARE_KEPT: &str = "settlement-before-returns-told";
const AFTER_THE_RETURNS_ARE_KEPT: &str = "settlement-after-returns-told";

fn preparing() -> Policy {
    let mut policy = test_policy();
    policy.payouts.prepare_only = true;
    policy
}

async fn claimed() -> (Payment, i64, Value) {
    claimed_beside_the_ledger(None).await
}

async fn claimed_beside_the_ledger(named: Option<&str>) -> (Payment, i64, Value) {
    let service = Payment::start_with(Postgres::start().await, preparing()).await;
    let merchant = service.merchant_with_account("bank", "500-1").await;
    let payment = service.paid(&merchant, 9700).await;
    let (incarnation, revision): (String, i64) =
        sqlx::query_as("SELECT incarnation::text, revision FROM payout_control")
            .fetch_one(service.money().database.pool())
            .await
            .unwrap();
    service.jaypay.with(|ledger| {
        ledger.payout_control = Some((incarnation.clone(), revision));
        ledger.preparation_status = Some(StatusCode::ACCEPTED);
        ledger.journal_incarnation = named.map(str::to_owned);
    });
    service.settle().await;
    let mut proof = service.jaypay.with(|ledger| ledger.preparations[0].clone());
    proof.as_object_mut().unwrap().remove("controlRevision");
    proof["accountId"] = json!("1");
    proof["transactionNumber"] = json!("101");
    proof["outcome"] = json!("CONFIRMED");
    (service, payment, proof)
}

async fn settled() -> (Payment, i64, Value) {
    let (service, payment, confirmed) = claimed().await;
    settles(&service, payment, &confirmed).await;
    (service, payment, confirmed)
}

async fn settles(service: &Payment, payment: i64, confirmed: &Value) {
    let service = &service;
    answers(service, confirmed);
    service.settle().await;
    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(saved(service, payment).await, (Some(101), None, false));
    assert_eq!(place(service).await, (read_to(0), None, None));
    service.jaypay.with(|ledger| {
        ledger.outcome_queries.clear();
        ledger.journal_walks.clear();
    });
}

fn read_to(entries: u64) -> Option<String> {
    Some((FIRST_JOURNALLED + entries).to_string())
}

async fn moves(service: &Payment) -> i64 {
    service
        .count("SELECT revision FROM payout_return_walk")
        .await
}

fn answers(service: &Payment, proof: &Value) {
    service
        .jaypay
        .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, proof.clone())));
}

fn returned(confirmed: &Value) -> Value {
    let mut returned = confirmed.clone();
    returned["outcome"] = json!("RETURNED");
    returned["returnNumber"] = json!("102");
    returned
}

fn asked_about_outcomes(service: &Payment) -> usize {
    service.jaypay.with(|ledger| ledger.outcome_queries.len())
}

fn walks(service: &Payment) -> Vec<(Option<String>, Option<String>)> {
    let place = |walk: &Value, name: &str| walk[name].as_str().map(str::to_owned);
    service.jaypay.with(|ledger| {
        ledger
            .journal_walks
            .iter()
            .map(|walk| (place(walk, "after"), place(walk, "until")))
            .collect()
    })
}

async fn saved(service: &Payment, payment: i64) -> (Option<i64>, Option<i64>, bool) {
    sqlx::query_as(
        "SELECT transaction_number, return_number, return_told_at IS NOT NULL \
         FROM payout_preparation WHERE payment_id = $1",
    )
    .bind(payment)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn place(service: &Payment) -> (Option<String>, Option<String>, Option<String>) {
    sqlx::query_as("SELECT walk_after, walk_until, held_by FROM payout_return_walk")
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn nothing_was_sent(service: &Payment) {
    assert!(service.payouts().await.is_empty());
    service.jaypay.with(|ledger| {
        assert!(ledger.asked.is_empty());
        assert!(ledger.inquired.is_empty());
        assert!(ledger.voids.is_empty());
        assert!(ledger.closings.is_empty());
        assert!(ledger.confirmed_payouts.is_empty());
        assert_eq!(ledger.preparations.len(), 1);
        assert!(ledger.preparation_inquiries.is_empty());
    });
}

async fn many_more_settled_like(service: &Payment, payment: i64) {
    let copied = sqlx::query(
        "WITH copied AS (INSERT INTO payment (request_id, request_membership_id, franchise_id, \
             request_price, fee_rate_basis_points, fee, payout, payment_status, requested_at, \
             approved_at, settled_at, payout_started_at, payout_posted_at, payout_owed, payout_offset) \
         SELECT gen_random_uuid()::text, request_membership_id, franchise_id, request_price, \
             fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, \
             settled_at, payout_started_at, payout_posted_at, payout_owed, payout_offset \
         FROM payment, generate_series(1, $2) WHERE payment_id = $1 RETURNING payment_id) \
         INSERT INTO payout_preparation (payment_id, claimed_at, account_id, control_incarnation, \
             obligation_revision, transaction_number) \
         SELECT copied.payment_id, p.claimed_at, p.account_id, p.control_incarnation, \
             p.obligation_revision, 1000 + copied.payment_id \
         FROM copied, payout_preparation p WHERE p.payment_id = $1",
    )
    .bind(payment)
    .bind(SETTLED_BEFORE - 1)
    .execute(service.database.pool())
    .await
    .unwrap();
    assert_eq!(copied.rows_affected(), (SETTLED_BEFORE - 1) as u64);
}

#[tokio::test]
async fn a_run_reads_a_page_of_the_journal_and_asks_only_about_the_payout_whose_return_it_told() {
    let (service, payment, confirmed) = settled().await;
    many_more_settled_like(&service, payment).await;
    assert_eq!(
        service
            .count(
                "SELECT count(*) FROM payout_preparation \
                 WHERE claimed_at IS NOT NULL AND transaction_number IS NOT NULL"
            )
            .await,
        SETTLED_BEFORE
    );

    for run in 1..=5 {
        service.settle().await;
        assert_eq!(asked_about_outcomes(&service), 0, "run {run}");
        assert_eq!(walks(&service).len(), run, "run {run}");
    }

    answers(&service, &returned(&confirmed));
    service
        .jaypay
        .with(|ledger| ledger.journals_the_return_of(payment));
    service.settle().await;
    assert_eq!(walks(&service).len(), 6);
    assert_eq!(asked_about_outcomes(&service), 1);
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));

    for _ in 0..2 {
        service.settle().await;
    }
    assert_eq!(walks(&service).len(), 8);
    assert_eq!(asked_about_outcomes(&service), 1);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation WHERE return_told_at IS NOT NULL")
            .await,
        1
    );
    nothing_was_sent(&service).await;
}

#[tokio::test]
async fn a_page_whose_answer_is_lost_is_read_again_from_the_same_place() {
    let (service, payment, confirmed) = settled().await;
    answers(&service, &returned(&confirmed));
    service.jaypay.with(|ledger| {
        ledger.journals_the_return_of(payment);
        ledger
            .journal_answers
            .push_back((StatusCode::INTERNAL_SERVER_ERROR, Value::Null));
    });

    service.settle().await;
    let (after, until, held_by) = place(&service).await;
    assert_eq!((after, until), (read_to(0), None));
    assert!(held_by.unwrap().contains("500"));
    assert_eq!(asked_about_outcomes(&service), 0);
    assert_eq!(saved(&service, payment).await, (Some(101), None, false));

    service.settle().await;
    assert_eq!(walks(&service), [(read_to(0), None), (read_to(0), None)]);
    assert_eq!(place(&service).await, (read_to(1), None, None));
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
    nothing_was_sent(&service).await;
}

#[tokio::test]
async fn a_run_that_dies_around_the_mark_leaves_the_mark_and_the_place_together() {
    for (point, kept) in [
        (BEFORE_THE_RETURNS_ARE_KEPT, false),
        (AFTER_THE_RETURNS_ARE_KEPT, true),
    ] {
        let (service, payment, confirmed) = settled().await;
        answers(&service, &returned(&confirmed));
        service
            .jaypay
            .with(|ledger| ledger.journals_the_return_of(payment));
        let payments = service.payments.clone();
        fail_parallel::cfg(payments.failpoints(), point, "1*panic").unwrap();
        let interrupted = tokio::spawn(async move { payments.settle_paid_payments().await }).await;
        assert!(interrupted.unwrap_err().is_panic(), "{point}");

        let (after, until, _) = place(&service).await;
        let moved = (after, until) == (read_to(1), None);
        assert_eq!(moved, kept, "{point}");
        assert_eq!(
            saved(&service, payment).await,
            (Some(101), None, kept),
            "{point}"
        );

        service.settle().await;
        assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
        assert_eq!(asked_about_outcomes(&service), 1, "{point}");
    }
}

#[tokio::test]
async fn a_return_the_ledger_does_not_answer_about_stays_told_and_is_recorded_once() {
    let (service, payment, confirmed) = settled().await;
    service.jaypay.with(|ledger| {
        ledger.journals_the_return_of(payment);
        ledger.prepared_outcome = None;
    });
    for run in 1..=3 {
        service.settle().await;
        assert_eq!(asked_about_outcomes(&service), run);
        assert_eq!(saved(&service, payment).await, (Some(101), None, true));
    }
    answers(&service, &returned(&confirmed));
    service.jaypay.with(|ledger| ledger.outcome_silent = true);
    service.settle().await;
    assert_eq!(asked_about_outcomes(&service), 4);
    assert_eq!(saved(&service, payment).await, (Some(101), None, true));
    service.jaypay.with(|ledger| ledger.outcome_silent = false);

    answers(&service, &confirmed);
    service.settle().await;
    assert_eq!(asked_about_outcomes(&service), 5);
    assert_eq!(saved(&service, payment).await, (Some(101), None, true));

    let mut of_another_transfer = returned(&confirmed);
    of_another_transfer["transactionNumber"] = json!("103");
    answers(&service, &of_another_transfer);
    service.settle().await;
    assert_eq!(saved(&service, payment).await, (Some(101), None, true));

    answers(&service, &returned(&confirmed));
    for _ in 0..3 {
        service.settle().await;
    }
    assert_eq!(asked_about_outcomes(&service), 7);
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
    assert_eq!(service.status_of(payment).await, "SETTLED");
    nothing_was_sent(&service).await;
}

#[tokio::test]
async fn two_instances_that_read_the_same_page_move_the_place_once_and_record_the_return_once() {
    let (service, payment, confirmed) = settled().await;
    answers(&service, &returned(&confirmed));
    service.jaypay.with(|ledger| {
        ledger.journals_the_return_of(payment);
        ledger.journal_delay = Duration::from_millis(500);
    });
    let before = moves(&service).await;
    let other = service.instance(test_policy());
    let (first, second) = tokio::join!(
        service.payments.settle_paid_payments(),
        other.settle_paid_payments()
    );
    first.unwrap();
    second.unwrap();

    assert_eq!(walks(&service), [(read_to(0), None), (read_to(0), None)]);
    assert_eq!(moves(&service).await, before + 1);
    assert_eq!(place(&service).await, (read_to(1), None, None));
    service
        .jaypay
        .with(|ledger| ledger.journal_delay = Duration::ZERO);
    service.settle().await;
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
    let asked = asked_about_outcomes(&service);
    assert!((1..=2).contains(&asked), "{asked}");
    service.settle().await;
    assert_eq!(asked_about_outcomes(&service), asked);
    nothing_was_sent(&service).await;
}

#[tokio::test]
async fn a_ledger_that_went_back_or_is_another_one_is_read_from_the_start_and_never_from_the_old_place()
 {
    let (service, payment, confirmed) = claimed_beside_the_ledger(Some("one")).await;
    settles(&service, payment, &confirmed).await;
    answers(&service, &returned(&confirmed));
    service
        .jaypay
        .with(|ledger| ledger.journals_the_return_of(payment));
    service.settle().await;
    assert_eq!(place(&service).await, (read_to(1), None, None));
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));

    service
        .jaypay
        .with(|ledger| ledger.journal_answers.push_back(Ledger::went_back()));
    service.settle().await;
    let (after, until, held_by) = place(&service).await;
    assert_eq!((after, until), (None, None));
    assert!(held_by.unwrap().contains("LEDGER_WENT_BACK"));
    service.settle().await;
    assert_eq!(place(&service).await, (read_to(1), None, None));

    service
        .jaypay
        .with(|ledger| ledger.journal_incarnation = Some("two".to_owned()));
    service.settle().await;
    let (after, until, held_by) = place(&service).await;
    assert_eq!((after, until), (None, None));
    assert!(held_by.unwrap().contains("incarnation"));
    service.settle().await;
    assert_eq!(place(&service).await, (read_to(1), None, None));

    assert_eq!(
        walks(&service),
        [
            (read_to(0), None),
            (read_to(1), None),
            (None, None),
            (read_to(1), None),
            (None, None)
        ]
    );
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
    assert_eq!(asked_about_outcomes(&service), 1);
    nothing_was_sent(&service).await;
}

#[tokio::test]
async fn a_page_of_a_ledger_that_tells_no_entries_of_payouts_moves_no_place() {
    let (service, payment, confirmed) = settled().await;
    answers(&service, &returned(&confirmed));
    service.jaypay.with(|ledger| {
        ledger.journals_the_return_of(payment);
        ledger.journal_change =
            Some(|page| _ = page.as_object_mut().unwrap().remove("payoutEntries"));
    });
    for _ in 0..2 {
        service.settle().await;
        let (after, until, held_by) = place(&service).await;
        assert_eq!((after, until), (read_to(0), None));
        assert!(held_by.unwrap().contains("no entries of payouts"));
        assert_eq!(saved(&service, payment).await, (Some(101), None, false));
    }
    assert_eq!(walks(&service), [(read_to(0), None), (read_to(0), None)]);

    service.jaypay.with(|ledger| ledger.journal_change = None);
    service.settle().await;
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
    assert_eq!(place(&service).await.2, None);
}

#[tokio::test]
async fn a_page_that_does_not_count_what_it_read_moves_no_place_and_says_why() {
    let (service, payment, confirmed) = settled().await;
    answers(&service, &returned(&confirmed));
    service.jaypay.with(|ledger| {
        ledger.journals_the_return_of(payment);
        ledger.journal_change = Some(|page| page["counted"] = json!(2));
    });
    assert!(!service.metrics().await.contains("RETURNS_UNREAD"));
    payment_service::settle_once(&service.payments, &service.gauges).await;
    let (after, until, held_by) = place(&service).await;
    assert_eq!((after, until), (read_to(0), None));
    assert!(
        held_by
            .unwrap()
            .contains("read 1 entries and the journal has 2")
    );
    assert_eq!(saved(&service, payment).await, (Some(101), None, false));
    assert_eq!(asked_about_outcomes(&service), 0);
    assert!(
        service
            .metrics()
            .await
            .contains("jaypay_settlement_runs_total{outcome=\"RETURNS_UNREAD\"}")
    );
}

#[tokio::test]
async fn a_return_of_a_payout_this_service_did_not_prepare_is_passed_over_and_the_place_moves() {
    let (service, payment, _) = settled().await;
    let merchant = service.merchant_with_account("bank", "500-2").await;
    let of_the_old_sender = service.paid(&merchant, 9700).await;
    service
        .instance(test_policy())
        .settle_paid_payments()
        .await
        .unwrap();
    assert_eq!(service.payouts().await.len(), 1);
    service.jaypay.with(|ledger| ledger.outcome_queries.clear());
    let id = json!(payment.to_string());
    service.jaypay.with(|ledger| {
        ledger.journals_the_return_of(987_654);
        ledger.journals_the_return_of(of_the_old_sender);
        ledger.journals("returned:payout:seven", Value::Null);
        ledger.journals(&format!("confirmed:payout:{payment}"), id.clone());
        ledger.journals(&format!("payout:{payment}"), id.clone());
        ledger.journals(
            &format!("confirmed:payout:{payment}:again:returned:payout:1"),
            id,
        );
    });
    service.settle().await;
    assert_eq!(place(&service).await, (read_to(6), None, None));
    assert_eq!(asked_about_outcomes(&service), 0);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation WHERE return_told_at IS NOT NULL")
            .await,
        0
    );
    assert_eq!(saved(&service, payment).await, (Some(101), None, false));
}

#[tokio::test]
async fn a_return_told_before_the_movement_is_recorded_is_recorded_with_it_at_once() {
    let (service, payment, confirmed) = claimed().await;
    answers(&service, &returned(&confirmed));
    service
        .jaypay
        .with(|ledger| ledger.journals_the_return_of(payment));
    service.settle().await;
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
    assert_eq!(service.status_of(payment).await, "SETTLED");
    let asked = asked_about_outcomes(&service);
    service.settle().await;
    assert_eq!(asked_about_outcomes(&service), asked);
}

#[tokio::test]
async fn a_long_journal_is_read_page_after_page_in_one_run_with_the_bound_of_its_first_page() {
    let (service, payment, confirmed) = settled().await;
    answers(&service, &returned(&confirmed));
    let last = service.jaypay.with(|ledger| {
        for other in 1..=1_000 {
            ledger.journals(
                &format!("payout:{}", 900_000 + other),
                json!((900_000 + other).to_string()),
            );
        }
        ledger.journals_the_return_of(payment)
    });
    service.settle().await;
    let until = Some((last + 1).to_string());
    assert_eq!(
        walks(&service),
        [
            (read_to(0), None),
            (Some(format!("{}.1000", last - 1)), until.clone())
        ]
    );
    assert_eq!(place(&service).await, (until, None, None));
    assert_eq!(saved(&service, payment).await, (Some(101), Some(102), true));
}
