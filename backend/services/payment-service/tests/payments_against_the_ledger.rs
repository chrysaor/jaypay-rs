mod support;

use std::collections::BTreeMap;

use jaypay_common::{
    http_client::{HttpClient, REQUEST_TIMEOUT},
    metrics::Metrics,
};
use payment_service::{
    NAME,
    adapter::{
        ledger::Ledger,
        payment_reads::{Look, read_after, read_these},
    },
    domain::{
        debit_request_id,
        ledger_check::{Finding, Kept, PaymentSeen, Verdict, judge},
    },
};
use reqwest::StatusCode;
use serde_json::json;
use support::beside::{Beside, PRICE, Terms};

fn ledger_of(beside: &Beside) -> Ledger {
    Ledger::new(
        HttpClient::new(NAME, Metrics::default(), REQUEST_TIMEOUT).unwrap(),
        beside.ledger.clone(),
    )
}

fn read(looks: &BTreeMap<i64, Look>, id: i64) -> Option<&PaymentSeen> {
    looks.get(&id).map(|look| look.as_ref().unwrap())
}

async fn judged_all(beside: &Beside, ids: &[i64]) -> Vec<Verdict> {
    let pool = beside.service.database.pool();
    let debits: Vec<String> = ids.iter().map(|id| debit_request_id(*id)).collect();
    let before = read_these(pool, ids).await.unwrap();
    let kept = ledger_of(beside).records(&debits).await.unwrap();
    let after = read_these(pool, ids).await.unwrap();
    ids.iter()
        .zip(&debits)
        .map(|(id, debit)| judge(read(&before, *id), &kept.payments[debit], read(&after, *id)))
        .collect()
}

async fn judged(beside: &Beside, id: i64) -> Verdict {
    judged_all(beside, &[id]).await.remove(0)
}

async fn kept(beside: &Beside, id: i64) -> Kept {
    let debit = debit_request_id(id);
    let mut read = ledger_of(beside)
        .records(std::slice::from_ref(&debit))
        .await
        .unwrap();
    read.payments.remove(&debit).unwrap()
}

fn finding(verdict: &Verdict) -> Finding {
    match verdict {
        Verdict::Differs(found) => found.finding,
        verdict => panic!("{verdict:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_agrees_with_its_debit_whatever_its_fee_is_and_after_its_payout() {
    let beside = Beside::start().await;
    let mut ids = Vec::new();
    for (basis_points, fee) in [(0, 0), (250, 250), (10_000, PRICE)] {
        let merchant = beside.a_merchant_that_pays(basis_points).await;
        let payer = beside.payer_with(PRICE).await;
        let (id, answer) = beside.pays(&payer, &merchant).await;
        assert_eq!(
            (&answer["paymentStatus"], &answer["fee"]),
            (&json!("PAID"), &json!(fee))
        );
        ids.push(id);
    }
    assert_eq!(judged_all(&beside, &ids).await, vec![Verdict::Agrees; 3]);

    beside.service.settle().await;

    let mut statuses = Vec::new();
    for id in &ids {
        statuses.push(beside.service.status_of(*id).await);
    }
    assert_eq!(statuses, ["SETTLED", "SETTLED", "PAID"]);
    assert_eq!(judged_all(&beside, &ids).await, vec![Verdict::Agrees; 3]);
    let pool = beside.service.database.pool();
    let of_the_range = read_after(pool, ids[0] - 1, ids[2], 10).await.unwrap();
    let of_the_ids = read_these(pool, &ids).await.unwrap();
    assert_eq!(
        of_the_range.into_iter().collect::<BTreeMap<_, _>>(),
        of_the_ids
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_leaves_a_payment_in_agreement_with_its_debit() {
    let beside = Beside::start().await;
    let paid = beside.paid().await;
    let refund = beside.refunded(&paid).await;
    assert_eq!(refund["refundStatus"], "SUCCEEDED", "{refund}");
    assert_eq!(judged(&beside, paid.payment_id).await, Verdict::Agrees);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_the_ledger_refused_and_one_it_voided_agree() {
    let beside = Beside::start().await;
    let merchant = beside.a_merchant().await;
    let poor = beside.payer_with(1).await;
    let (refused, answer) = beside.pays(&poor, &merchant).await;
    assert_eq!(answer["paymentStatus"], "FAILED", "{answer}");

    let terms = Terms {
        payer: beside.payer_with(PRICE).await,
        merchant,
        price: PRICE,
        fee: 250,
    };
    let voided = beside.dies_before_its_debit(&terms).await;
    assert_eq!(judged(&beside, voided).await, Verdict::Open);
    sqlx::query("UPDATE payment SET sweep_attempts = 3 WHERE payment_id = $1")
        .bind(voided)
        .execute(beside.service.database.pool())
        .await
        .unwrap();
    let service = &beside.service;
    let (status, answer) = service
        .send(service.by_staff(service.client().post(format!(
            "{}/payment/reviews/{voided}/close",
            service.service
        ))))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(service.status_of(voided).await, "FAILED");

    assert!(matches!(kept(&beside, refused).await, Kept::Failed(_)));
    assert!(matches!(kept(&beside, voided).await, Kept::Voided(_)));
    assert_eq!(
        judged_all(&beside, &[refused, voided]).await,
        vec![Verdict::Agrees; 2]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_payments_whose_amounts_the_ledger_exchanged_are_both_found_while_the_totals_agree() {
    let beside = Beside::start().await;
    let of_the_dearer = Terms {
        payer: beside.payer_with(3 * PRICE).await,
        merchant: beside.a_merchant().await,
        price: 2 * PRICE,
        fee: 500,
    };
    let of_the_cheaper = Terms {
        price: PRICE,
        fee: 250,
        ..of_the_dearer.clone()
    };
    let ids = [
        beside
            .paid_but_debited_as(&of_the_dearer, &of_the_cheaper)
            .await,
        beside
            .paid_but_debited_as(&of_the_cheaper, &of_the_dearer)
            .await,
    ];

    let of_payment: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), sum(payout)::bigint, sum(fee)::bigint FROM payment \
         WHERE payment_status = 'PAID'",
    )
    .fetch_one(beside.service.database.pool())
    .await
    .unwrap();
    let of_the_ledger: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(DISTINCT entry_key), \
         -sum(amount) FILTER (WHERE account_type = 'MERCHANT_PAYABLES')::bigint, \
         -sum(amount) FILTER (WHERE account_type = 'FEE_REVENUE')::bigint \
         FROM ledger_line WHERE entry_key LIKE 'payment-%-decrease'",
    )
    .fetch_one(beside.money.pool())
    .await
    .unwrap();
    assert_eq!(of_payment, (2, 29_250, 750));
    assert_eq!(of_the_ledger, of_payment);
    beside
        .service
        .settlement
        .reconcile_merchants()
        .await
        .unwrap();
    let (status, totals) = beside
        .service
        .get("/settlement/merchant-reconciliation")
        .await;
    assert_eq!(status, StatusCode::OK, "{totals}");
    assert_eq!(totals["mismatches"], json!([]), "{totals}");

    let judged = judged_all(&beside, &ids).await;
    assert_eq!(
        judged.iter().map(finding).collect::<Vec<_>>(),
        [Finding::DebitDiffers, Finding::DebitDiffers]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_debit_of_another_payer_another_merchant_or_another_fee_alone_is_found() {
    let beside = Beside::start().await;
    let paid = Terms {
        payer: beside.payer_with(4 * PRICE).await,
        merchant: beside.a_merchant().await,
        price: PRICE,
        fee: 250,
    };
    for (field, debited) in [
        (
            "payer",
            Terms {
                payer: beside.payer_with(PRICE).await,
                ..paid.clone()
            },
        ),
        (
            "merchant",
            Terms {
                merchant: beside.a_merchant().await,
                ..paid.clone()
            },
        ),
        (
            "fee",
            Terms {
                fee: 251,
                ..paid.clone()
            },
        ),
    ] {
        let id = beside.paid_but_debited_as(&paid, &debited).await;
        assert_eq!(
            finding(&judged(&beside, id).await),
            Finding::DebitDiffers,
            "{field}"
        );
    }
    let id = beside.paid_but_debited_as(&paid, &paid).await;
    assert_eq!(judged(&beside, id).await, Verdict::Agrees);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_answer_is_open_and_a_debit_that_should_not_be_or_is_missing_or_broken_is_found() {
    let beside = Beside::start().await;
    let terms = Terms {
        payer: beside.payer_with(3 * PRICE).await,
        merchant: beside.a_merchant().await,
        price: PRICE,
        fee: 250,
    };
    let debited = beside.dies_before_its_debit(&terms).await;
    beside.is_debited_as(debited, &terms).await;
    assert_eq!(judged(&beside, debited).await, Verdict::Open);
    beside.ends_as(debited, "FAILED").await;
    assert_eq!(
        finding(&judged(&beside, debited).await),
        Finding::DebitOfAFailedPayment
    );

    let missing = beside.dies_before_its_debit(&terms).await;
    beside.ends_as(missing, "PAID").await;
    assert_eq!(
        finding(&judged(&beside, missing).await),
        Finding::PaymentWithoutADebit
    );

    let without_a_payment = missing + 1_000;
    beside.is_debited_as(without_a_payment, &terms).await;
    assert_eq!(
        finding(&judged(&beside, without_a_payment).await),
        Finding::DebitWithoutAPayment
    );

    let (broken, _) = beside.pays(&terms.payer, &terms.merchant).await;
    assert_eq!(judged(&beside, broken).await, Verdict::Agrees);
    sqlx::query("DELETE FROM ledger_command WHERE business_id = $1")
        .bind(debit_request_id(broken))
        .execute(beside.money.pool())
        .await
        .unwrap();
    let Verdict::Differs(found) = judged(&beside, broken).await else {
        panic!("the debit without a command was not found");
    };
    assert_eq!(found.finding, Finding::LedgerEvidenceBroken);
    assert!(
        found.ledger.starts_with("DISAGREES, NO_COMMAND, {"),
        "{found:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_paid_out_while_the_ledger_is_asked_is_not_judged_until_it_is_read_again() {
    let beside = Beside::start().await;
    let payer = beside.payer_with(PRICE).await;
    let merchant = beside.a_merchant().await;
    let (id, _) = beside.pays(&payer, &merchant).await;
    let pool = beside.service.database.pool();

    let before = read_these(pool, &[id]).await.unwrap();
    let kept = kept(&beside, id).await;
    beside.service.settle().await;
    let after = read_these(pool, &[id]).await.unwrap();

    assert_eq!(beside.service.status_of(id).await, "SETTLED");
    assert_eq!(
        judge(read(&before, id), &kept, read(&after, id)),
        Verdict::Deferred
    );
    assert_eq!(judged(&beside, id).await, Verdict::Agrees);
}
