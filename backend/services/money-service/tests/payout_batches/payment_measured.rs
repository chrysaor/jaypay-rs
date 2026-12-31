use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use jaypay_common::metrics::{Gauge, Metrics};
use money_service::adapter::reconciliation::RECONCILIATION_POOL;
use payment_service::{
    adapter::{
        batch_payouts::Pace,
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::{PayoutBatches, SettlementRun},
    domain::{MembershipId, payout_batch::QuotedForBatch},
};
use sqlx::PgPool;

use super::paying::{Answered, FRIDAY, MONDAY, Paying, TEN};
use crate::support::business_zone;

const PRICE: i64 = 10_000;
const NET: i64 = 9_700;
const TOGETHER: usize = 100;
const RECORD: &str = "/ledger/payout-batches/payouts";
const READINESS: &str = "/ledger/payout-batches/readiness";
const MAKE: &str = "/ledger/payout-batches";
const PREPARE: &str = "/banking/payout-batches/prepare";

fn payments() -> usize {
    env::var("BATCH_PAYMENTS").map_or(100, |payments| payments.parse().unwrap())
}

async fn pay(paying: &Paying, merchant: &str, payments: usize) {
    let begun = AtomicUsize::new(0);
    let one_of_eight = || async {
        while begun.fetch_add(1, Ordering::SeqCst) < payments {
            paying.pays(merchant, PRICE).await;
        }
    };
    tokio::join!(
        one_of_eight(),
        one_of_eight(),
        one_of_eight(),
        one_of_eight(),
        one_of_eight(),
        one_of_eight(),
        one_of_eight(),
        one_of_eight(),
    );
}

async fn reconciles_as_in_production(paying: &Paying) {
    let money = &paying.batches().money;
    money.reconciling.abort();
    while !money.reconciling.is_finished() {
        tokio::task::yield_now().await;
    }
    ends_the_reconciliation_left_open(money.owner.pool()).await;
    let reconciliations = money_service::reconciliations(
        &money.database,
        &money.settings,
        &Metrics::default(),
        "measured",
        RECONCILIATION_POOL,
        money_service::RECONCILIATION_TIMING,
    );
    tokio::spawn(money_service::reconcile_every(Arc::new(reconciliations)));
    the_first_slot_decided_its_round(money.owner.pool()).await;
}

async fn the_first_slot_decided_its_round(owner: &PgPool) {
    let waited = Instant::now();
    loop {
        let decided: bool = sqlx::query_scalar(
            "SELECT deciding_run_id IS NULL AND EXISTS (
                 SELECT 1 FROM ledger_reconciliation_run
                 WHERE instance = 'measured' AND outcome <> 'RUNNING')
             FROM payout_control",
        )
        .fetch_one(owner)
        .await
        .unwrap();
        if decided {
            return;
        }
        assert!(
            waited.elapsed() < Duration::from_secs(60),
            "the first slot of the reconciliation did not end"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn ends_the_reconciliation_left_open(owner: &PgPool) {
    let mut after_every_start = owner.begin().await.unwrap();
    sqlx::raw_sql(
        "LOCK TABLE ledger_reconciliation_run IN EXCLUSIVE MODE;
         UPDATE ledger_reconciliation_run SET outcome = 'ABANDONED', result = 'INCOMPLETE',
             ended_at = greatest(clock_timestamp(), started_at), failure = 'The test ended it'
         WHERE outcome = 'RUNNING'",
    )
    .execute(&mut *after_every_start)
    .await
    .unwrap();
    after_every_start.commit().await.unwrap();
}

fn only<'a>(answers: &'a [Answered], path: &str) -> &'a Answered {
    answers.iter().find(|answer| answer.path == path).unwrap()
}

fn each(took: Duration, payments: usize) -> Duration {
    took / u32::try_from(payments).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_steps_that_pay_a_merchant_of_many_payments_are_timed() {
    let payments = payments();
    let paying = Paying::start().await;
    let merchant = paying.merchant("1042", "1001").await;
    pay(&paying, &merchant, payments).await;
    reconciles_as_in_production(&paying).await;
    paying.shows(FRIDAY, TEN).await;
    paying.in_payment("ANALYZE").await;
    let instance = paying.instance_of(1_000, Pace::default()).await;
    let store = PgStore::new(
        paying.pay.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
        business_zone(),
    );

    let began = Instant::now();
    let due = store.merchants_due(FRIDAY, &business_zone()).await.unwrap();
    println!("measured {payments} payments: due {:?}", began.elapsed());
    assert_eq!(due.len(), 1);

    let began = Instant::now();
    assert_eq!(paying.runs_once(&instance).await, SettlementRun::PaidOut);
    let whole = began.elapsed();
    let ledger = paying.ledger.answers_since_the_last_look();
    let began = Instant::now();
    paying.batches().post_the_payments().await;
    let making = began.elapsed();
    let ledger_owner = paying.batches().money.owner.pool();
    sqlx::raw_sql("ANALYZE")
        .execute(ledger_owner)
        .await
        .unwrap();
    let began = Instant::now();
    assert_eq!(paying.runs_once(&instance).await, SettlementRun::PaidOut);
    let sending = began.elapsed();
    let sent = paying.ledger.answers_since_the_last_look();
    let bank = paying.bank.answers_since_the_last_look();
    let recorded: Vec<_> = ledger
        .iter()
        .filter(|answer| answer.path == RECORD)
        .collect();
    assert_eq!(recorded.len(), payments.div_ceil(TOGETHER));
    let of_the_ledger: Duration = recorded.iter().map(|answer| answer.took).sum();
    let slowest = recorded.iter().map(|answer| answer.took).max().unwrap();
    let (ready, make) = (only(&ledger, READINESS), only(&ledger, MAKE));
    let recording = make.asked - (ready.asked + ready.took);
    let made = only(&sent, READINESS);
    let linking = only(&bank, PREPARE).asked - (made.asked + made.took);
    println!(
        "measured {payments} payments: record {recording:?}, {:?} each, of it the ledger {of_the_ledger:?}, {:?} each, slowest {slowest:?}",
        each(recording, payments),
        each(of_the_ledger, payments),
    );
    if let [first, second, .., before, last] = recorded.as_slice() {
        println!(
            "measured {payments} payments: the first {TOGETHER} take {:?} until the next request, the last before the end {:?}",
            second.asked - first.asked,
            last.asked - before.asked,
        );
    }
    println!(
        "measured {payments} payments: close {:?}, the run that records them {whole:?}, the ledger makes the batch in {making:?}, link {linking:?}, the run that sends it {sending:?}",
        make.took
    );

    paying.told_to_the_ledger().await;
    let began = Instant::now();
    paying.batches().post_the_payments().await;
    println!(
        "measured {payments} payments: the ledger confirms them in {:?}",
        began.elapsed()
    );
    paying.ledger.answers_since_the_last_look();
    let began = Instant::now();
    assert_eq!(paying.runs(&instance).await, SettlementRun::NothingToPay);
    let settling = began.elapsed();
    let reads: Vec<_> = paying
        .ledger
        .answers_since_the_last_look()
        .into_iter()
        .filter(|answer| answer.path.starts_with("/ledger/payout-batches/"))
        .map(|answer| answer.took)
        .collect();
    println!(
        "measured {payments} payments: the run that settles {settling:?}, of it {} reads of the batch {:?}, slowest {:?}",
        reads.len(),
        reads.iter().sum::<Duration>(),
        reads.iter().max().unwrap()
    );
    assert_eq!(
        paying
            .count("SELECT count(*) FROM payment WHERE payment_status = 'SETTLED'")
            .await,
        i64::try_from(payments).unwrap()
    );
    paying
        .sent_once_to(&[("1001", NET * i64::try_from(payments).unwrap())])
        .await;

    paying.shows(FRIDAY, TEN).await;
    pay(&paying, &merchant, TOGETHER).await;
    paying.in_payment("ANALYZE").await;
    paying.shows(MONDAY, TEN).await;
    let merchant = MembershipId::parse(&merchant).unwrap();
    let began = Instant::now();
    let quoted = store
        .quote_for_a_batch(
            &merchant,
            MONDAY,
            &business_zone(),
            u16::try_from(TOGETHER).unwrap(),
        )
        .await
        .unwrap();
    let together = began.elapsed();
    let QuotedForBatch::Payouts(quoted) = quoted else {
        panic!("the payments of Friday are quoted on Monday");
    };
    assert_eq!(quoted.len(), TOGETHER);
    println!(
        "measured a history of {payments} payments: quote {TOGETHER} together {together:?}, {:?} each",
        each(together, TOGETHER)
    );
}
