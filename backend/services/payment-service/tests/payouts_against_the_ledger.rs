mod support;

use payment_service::{
    adapter::ledger_findings::payouts_in_doubt,
    domain::{MembershipId, debit_request_id, payout_doubt::PayoutsInDoubt},
    failpoints::SETTLEMENT_BEFORE_RECORD,
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use support::{
    Postgres,
    beside::{FEE, PRICE, Paid, REFUNDED},
    passes::{Stack, Worker, count, counts, named},
};

const THE_RELEASE_BEFORE: i64 = 56;
const THE_LAST_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT: i64 = 82;
const THE_LAST_BEFORE_THE_LEDGER_NAMES_A_MERCHANT: i64 = 90;
const NONE: [i64; 0] = [];
const PAID_OUT: i64 = PRICE - FEE;
const OWED_AFTER_A_REFUND: i64 = REFUNDED - REFUNDED * FEE / PRICE;

async fn waiting_for_their_payout(stack: &Stack) -> Vec<i64> {
    sqlx::query_scalar("SELECT payment_id FROM payment_ledger_late_payout ORDER BY payment_id")
        .fetch_all(stack.pool())
        .await
        .unwrap()
}

async fn compared_without_a_finding(stack: &Stack, worker: &Worker, when: &str) {
    let pass = stack.compared(worker).await;
    assert_eq!(stack.findings().await, [], "{when}: {pass}");
    assert_eq!(stack.entries_found().await, [], "{when}");
    assert_eq!(pass["result"], "PASS", "{when}: {pass}");
}

async fn payout_of(stack: &Stack, id: i64) -> (String, Option<i64>, Option<i64>) {
    sqlx::query_as(
        "SELECT payment_status, payout_owed::bigint, payout_offset::bigint FROM payment \
         WHERE payment_id = $1",
    )
    .bind(id)
    .fetch_one(stack.pool())
    .await
    .unwrap()
}

fn settled(owed: i64, offset: i64) -> (String, Option<i64>, Option<i64>) {
    ("SETTLED".to_owned(), Some(owed), Some(offset))
}

fn payouts_of(answer: &mut Value) -> impl Iterator<Item = &mut Value> {
    answer["payments"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .map(|payment| &mut payment["payout"])
        .filter(|payout| !payout.is_null())
}

async fn a_settled_payment(stack: &Stack) -> i64 {
    let id = stack.beside.paid_to(&stack.beside.a_merchant().await).await;
    stack.beside.service.settle().await;
    assert_eq!(stack.beside.service.status_of(id).await, "SETTLED");
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_that_goes_its_way_is_no_finding_at_any_step() {
    let stack = Stack::start().await;
    let beside = &stack.beside;
    let worker = stack.worker("a");
    let payer = beside.payer_with(PRICE).await;
    let without_a_fee = beside.a_merchant_that_pays(0).await;
    let (free, answer) = beside.pays(&payer, &without_a_fee).await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    let first = beside.paid().await;
    compared_without_a_finding(&stack, &worker, "before a payout").await;
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);

    beside.service.settle().await;
    assert_eq!(payout_of(&stack, free).await, settled(PRICE, 0));
    assert_eq!(
        payout_of(&stack, first.payment_id).await,
        settled(PAID_OUT, 0)
    );
    assert_eq!(
        waiting_for_their_payout(&stack).await,
        [free, first.payment_id]
    );
    compared_without_a_finding(&stack, &worker, "after a payout").await;
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);

    let refund = beside.refunded(&first).await;
    assert_eq!(refund["afterPayout"], true, "{refund}");
    let partly = beside.paid_to(&first.merchant).await;
    beside.service.settle().await;
    assert_eq!(
        payout_of(&stack, partly).await,
        settled(PAID_OUT, OWED_AFTER_A_REFUND)
    );
    compared_without_a_finding(&stack, &worker, "after a payout that kept a part back").await;

    for payment_id in [first.payment_id; 3].into_iter().chain([partly; 2]) {
        let refund = beside
            .refunded(&Paid {
                merchant: first.merchant.clone(),
                credential: first.credential.clone(),
                payment_id,
            })
            .await;
        assert_eq!(refund["refundStatus"], "SUCCEEDED", "{refund}");
    }
    let wholly = beside.paid_to(&first.merchant).await;
    beside.service.settle().await;
    assert_eq!(payout_of(&stack, wholly).await, settled(PAID_OUT, PAID_OUT));
    compared_without_a_finding(&stack, &worker, "after a payout that kept all of it back").await;
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_the_bank_refused_and_then_paid_is_no_finding_and_waits_until_it_is_confirmed() {
    let stack = Stack::start().await;
    let beside = &stack.beside;
    let worker = stack.worker("a");
    let account = "refused-at-first";
    let merchant = beside.service.merchant_with_account("KB", account).await;
    beside
        .service
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(account.to_owned()));
    let id = beside.paid_to(&merchant).await;

    beside.service.settle().await;
    assert_eq!(beside.service.status_of(id).await, "PAID");
    for when in ["after the refusal", "a pass later"] {
        compared_without_a_finding(&stack, &worker, when).await;
        assert_eq!(waiting_for_their_payout(&stack).await, [id]);
    }

    beside.service.jaypay.with(|ledger| {
        ledger
            .accounts
            .insert(merchant.clone(), ("KB".to_owned(), "another".to_owned()))
    });
    beside.service.settle().await;
    assert_eq!(payout_of(&stack, id).await, settled(PAID_OUT, 0));
    compared_without_a_finding(&stack, &worker, "after the second attempt").await;
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_that_started_is_compared_again_although_nothing_moves_in_the_ledger() {
    let stack = Stack::start().await;
    let beside = &stack.beside;
    let worker = stack.worker("a");
    let id = beside.paid_to(&beside.a_merchant().await).await;
    compared_without_a_finding(&stack, &worker, "before the payout").await;

    beside.service.the_next_payout_day_begins().await;
    let settlement = beside.service.settlement.clone();
    fail_parallel::cfg(settlement.failpoints(), SETTLEMENT_BEFORE_RECORD, "1*panic").unwrap();
    let interrupted = tokio::spawn(async move {
        settlement
            .pay_merchants_by_batch(&support::batches::tokyo(), &support::Unleased)
            .await
    })
    .await;
    assert!(interrupted.unwrap_err().is_panic());
    assert_eq!(waiting_for_their_payout(&stack).await, [id]);
    compared_without_a_finding(&stack, &worker, "before the ledger heard of the payout").await;
    assert_eq!(waiting_for_their_payout(&stack).await, [id]);

    beside.service.settle().await;
    assert_eq!(payout_of(&stack, id).await, settled(PAID_OUT, 0));
    beside.faults.answers_follow(|answer| {
        for payout in payouts_of(answer) {
            payout["confirmed"] = json!(false);
        }
    });
    let pass = stack.ended(&worker).await;
    assert_eq!(
        stack.open_payments().await,
        named(&[(id, "PAYOUT_WITHOUT_AN_ENTRY")]),
        "{pass}"
    );
    assert_eq!(
        [count(&pass, "payments_read"), count(&pass, "differing")],
        [1, 1]
    );
    assert_eq!(pass["result"], "MISMATCH");
    let (payment_service, ledger) = stack.evidence(id).await;
    let merchant: i64 =
        sqlx::query_scalar("SELECT franchise_id FROM payment WHERE payment_id = $1")
            .bind(id)
            .fetch_one(stack.pool())
            .await
            .unwrap();
    assert_eq!(
        payment_service,
        format!(
            "merchant {merchant}, owed {PAID_OUT}, offset 0, sent {PAID_OUT}, paid by the bank"
        )
    );
    assert_eq!(
        ledger,
        format!(
            "KEPT, merchant {merchant}, owed {PAID_OUT}, offset 0, sent {PAID_OUT}, not confirmed, \
             not returned"
        )
    );
    assert_eq!(waiting_for_their_payout(&stack).await, [id]);

    beside.faults.answers_follow(|answer| {
        for payment in answer["payments"].as_array_mut().unwrap() {
            payment.as_object_mut().unwrap().remove("payout").unwrap();
        }
    });
    let found = stack.findings().await;
    let pass = stack.ended(&worker).await;
    assert_eq!(stack.findings().await, found, "{pass}");
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(waiting_for_their_payout(&stack).await, [id]);

    beside.faults.answers_are_right();
    let pass = stack.ended(&worker).await;
    assert_eq!(stack.open_payments().await, [], "{pass}");
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_payouts_the_ledger_exchanged_are_both_found() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids = [
        a_settled_payment(&stack).await,
        a_settled_payment(&stack).await,
    ];
    stack.beside.faults.answers_follow(|answer| {
        let payments = answer["payments"].as_array_mut().unwrap();
        if let [one, other] = &mut payments[..] {
            std::mem::swap(&mut one["payout"], &mut other["payout"]);
        }
    });

    let pass = stack.compared(&worker).await;

    assert_eq!(
        stack.open_payments().await,
        named(&[(ids[0], "PAYOUT_DIFFERS"), (ids[1], "PAYOUT_DIFFERS")]),
        "{pass}"
    );
    assert_eq!(count(&pass, "differing"), 2, "{pass}");
    let (payment_service, ledger) = stack.evidence(ids[0]).await;
    let (of_the_other, _) = stack.evidence(ids[1]).await;
    assert_eq!(
        format!("KEPT, {}", of_the_other.replace(", paid by the bank", "")),
        ledger
    );
    assert_ne!(payment_service, of_the_other);
    let (one, other) = (
        merchant_of(&stack, ids[0]).await,
        merchant_of(&stack, ids[1]).await,
    );
    let in_doubt = in_doubt(&stack).await;
    assert!(in_doubt.of_merchant(&one) && in_doubt.of_merchant(&other));
    assert!(!in_doubt.of_every_merchant());
    sqlx::query("DELETE FROM payment_ledger_finding WHERE payment_id = $1")
        .bind(ids[1])
        .execute(stack.pool())
        .await
        .unwrap();
    let of_one_finding = self::in_doubt(&stack).await;
    assert!(of_one_finding.of_merchant(&one) && of_one_finding.of_merchant(&other));

    stack.beside.faults.answers_are_right();
    let pass = stack.ended(&worker).await;
    assert_eq!(stack.open_payments().await, [], "{pass}");
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);
}

async fn merchant_of(stack: &Stack, id: i64) -> MembershipId {
    let merchant: i64 =
        sqlx::query_scalar("SELECT franchise_id FROM payment WHERE payment_id = $1")
            .bind(id)
            .fetch_one(stack.pool())
            .await
            .unwrap();
    MembershipId::parse(&merchant.to_string()).unwrap()
}

async fn in_doubt(stack: &Stack) -> PayoutsInDoubt {
    payouts_in_doubt(stack.pool()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_written_by_0_23_0_names_the_merchant_of_its_payment_and_one_without_a_payment_names_what_the_ledger_named()
 {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_LAST_BEFORE_THE_LEDGER_NAMES_A_MERCHANT, &mut connection)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at) \
             VALUES (0, 0, 0, 0, now()); \
         INSERT INTO payment_ledger_finding \
             (payment_id, kind, first_pass_id, last_pass_id, payment_service, ledger, cleared_pass_id, cleared_at) \
         SELECT named.id, named.kind, pass_id, pass_id, 'no payment', named.ledger, \
             CASE WHEN named.cleared THEN pass_id END, CASE WHEN named.cleared THEN now() END \
         FROM payment_ledger_pass, (VALUES \
             (901, 'ENTRY_OF_A_PAYOUT_NOT_MADE', 'KEPT, merchant 41, owed 100, offset 0, sent 100', false), \
             (902, 'PAYOUT_DIFFERS', 'KEPT, merchant 42, owed 100, offset 0, sent 100', true), \
             (903, 'DEBIT_DIFFERS', 'KEPT, merchant 43, owed 100, offset 0, sent 100', false)) \
             AS named (id, kind, ledger, cleared)",
    )
    .execute(&mut connection)
    .await
    .unwrap();

    postgres.migrations().run(&mut connection).await.unwrap();

    let named: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT payment_id, ledger_merchant FROM payment_ledger_finding ORDER BY payment_id",
    )
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert_eq!(named, [(901, Some(41)), (902, None), (903, None)]);
    let pool = PgPool::connect(&postgres.url).await.unwrap();
    let only_41 = payouts_in_doubt(&pool).await.unwrap();
    assert_eq!(only_41, PayoutsInDoubt::of([(Some(41), 1)]));

    sqlx::raw_sql(
        "INSERT INTO payment_ledger_finding \
             (payment_id, kind, first_pass_id, last_pass_id, payment_service, ledger) \
         SELECT 904, 'PAYOUT_DIFFERS', pass_id, pass_id, 'no payment', 'DISAGREES, ENTRY_DIFFERS, {}' \
         FROM payment_ledger_pass",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    assert!(payouts_in_doubt(&pool).await.unwrap().of_every_merchant());
}

async fn the_ledger_keeps_the_fee(stack: &Stack, id: i64, fee: Option<i64>) {
    let changed =
        sqlx::query("UPDATE payout_obligation SET fee = $2 WHERE payment_id = $1 AND fee = $3")
            .bind(id)
            .bind(fee)
            .bind(FEE)
            .execute(stack.beside.money.pool())
            .await
            .unwrap();
    assert_eq!(changed.rows_affected(), 1);
}

async fn the_payment_keeps_the_fee(stack: &Stack, id: i64, fee: Option<i64>) {
    let changed =
        sqlx::query("UPDATE payment SET payout_fee = $2 WHERE payment_id = $1 AND payout_fee = $3")
            .bind(id)
            .bind(fee)
            .bind(FEE)
            .execute(stack.pool())
            .await
            .unwrap();
    assert_eq!(changed.rows_affected(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_of_another_fee_is_found_and_a_fee_that_one_side_does_not_keep_is_not() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let mut ids = Vec::new();
    for _ in 0..5 {
        ids.push(a_settled_payment(&stack).await);
    }
    let [
        other_fee,
        _,
        not_in_the_ledger,
        not_in_the_payment,
        in_neither,
    ] = ids[..]
    else {
        panic!("{ids:?}");
    };
    the_ledger_keeps_the_fee(&stack, other_fee, Some(FEE + 1)).await;
    the_ledger_keeps_the_fee(&stack, not_in_the_ledger, None).await;
    the_payment_keeps_the_fee(&stack, not_in_the_ledger, Some(FEE + 1)).await;
    the_payment_keeps_the_fee(&stack, not_in_the_payment, None).await;
    the_ledger_keeps_the_fee(&stack, in_neither, None).await;
    the_payment_keeps_the_fee(&stack, in_neither, None).await;

    let pass = stack.compared(&worker).await;

    assert_eq!(
        stack.open_payments().await,
        named(&[(other_fee, "PAYOUT_DIFFERS")]),
        "{pass}"
    );
    assert_eq!(counts(&pass), [5, 4, 0, 1, 0], "{pass}");
    assert_eq!(pass["result"], "MISMATCH", "{pass}");
    let merchant: i64 =
        sqlx::query_scalar("SELECT franchise_id FROM payment WHERE payment_id = $1")
            .bind(other_fee)
            .fetch_one(stack.pool())
            .await
            .unwrap();
    assert_eq!(
        stack.evidence(other_fee).await,
        (
            format!("merchant {merchant}, owed {PAID_OUT}, offset 0, sent {PAID_OUT}, fee {FEE}"),
            format!(
                "KEPT, merchant {merchant}, owed {PAID_OUT}, offset 0, sent {PAID_OUT}, fee {}",
                FEE + 1
            )
        )
    );
    assert_eq!(waiting_for_their_payout(&stack).await, [other_fee]);

    sqlx::query("UPDATE payout_obligation SET fee = $2 WHERE payment_id = $1")
        .bind(other_fee)
        .bind(FEE)
        .execute(stack.beside.money.pool())
        .await
        .unwrap();
    let pass = stack.ended(&worker).await;
    assert_eq!(stack.open_payments().await, [], "{pass}");
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_the_ledger_keeps_of_a_payment_that_started_none_is_found_and_one_it_cannot_tell_is_too()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let settled = a_settled_payment(&stack).await;
    let not_started = stack.beside.paid_to(&stack.beside.a_merchant().await).await;
    let told = (debit_request_id(settled), debit_request_id(not_started));
    stack.beside.faults.answers_follow(move |answer| {
        let payments = answer["payments"].as_array_mut().unwrap();
        let kept = payments
            .iter()
            .find(|payment| payment["debitRequestId"] == told.0.as_str())
            .map(|payment| payment["payout"].clone());
        for payment in payments {
            if payment["debitRequestId"] == told.1.as_str() {
                payment["payout"] = kept.clone().unwrap();
            } else {
                payment["payout"] = json!({
                    "records": "DISAGREES", "merchantId": null, "amount": null, "offset": null,
                    "sent": null, "confirmed": null, "returned": null, "paidAgain": [],
                    "evidence": {"reason": "ENTRY_DIFFERS", "entryKey": "payout-record:1", "entry": null},
                });
            }
        }
    });

    let pass = stack.compared(&worker).await;

    assert_eq!(
        stack.open_payments().await,
        named(&[
            (settled, "PAYOUT_DIFFERS"),
            (not_started, "ENTRY_OF_A_PAYOUT_NOT_MADE")
        ]),
        "{pass}"
    );
    assert_eq!(stack.evidence(not_started).await.0, "no payout");
    let (_, ledger) = stack.evidence(settled).await;
    assert!(ledger.starts_with("DISAGREES, ENTRY_DIFFERS, "), "{ledger}");
    assert_eq!(
        waiting_for_their_payout(&stack).await,
        [settled, not_started]
    );

    stack.beside.faults.answers_are_right();
    let pass = stack.ended(&worker).await;
    assert_eq!(stack.open_payments().await, [], "{pass}");
    assert_eq!(waiting_for_their_payout(&stack).await, [not_started]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_of_a_payment_that_has_not_ended_is_a_difference_of_the_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.debited("REQUESTED").await;
    stack.is_paid_out(id, &stack.terms).await;

    let pass = stack.compared(&worker).await;

    assert_eq!(
        stack.open_payments().await,
        named(&[(id, "ENTRY_OF_A_PAYOUT_NOT_MADE"), (id, "STILL_OPEN")]),
        "{pass}"
    );
    assert_eq!(counts(&pass), [1, 0, 0, 1, 0], "{pass}");
    assert_eq!(pass["result"], "MISMATCH", "{pass}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_whose_payout_can_still_start_is_not_taken_out_of_the_list_by_a_step_that_saw_none()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.beside.paid().await.payment_id;
    sqlx::query("INSERT INTO payment_ledger_late_payout (payment_id) VALUES ($1)")
        .bind(id)
        .execute(stack.pool())
        .await
        .unwrap();

    compared_without_a_finding(&stack, &worker, "before its payout started").await;
    assert_eq!(waiting_for_their_payout(&stack).await, [id]);

    stack.beside.service.settle().await;
    compared_without_a_finding(&stack, &worker, "after its payout").await;
    assert_eq!(waiting_for_their_payout(&stack).await, NONE);
}

#[tokio::test]
async fn the_payouts_under_way_at_the_migration_wait_to_be_compared() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
        .await
        .unwrap();
    let stored: Vec<i64> = sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, payout_started_at, \
         payout_owed, payout_offset, payout_fee) \
         SELECT gen_random_uuid()::text, 7, 8, 10000, 250, 250, 9750, status, now(), \
                CASE WHEN started THEN now() END, CASE WHEN started THEN 9750 END, \
                CASE WHEN started THEN 0 END, CASE WHEN started THEN 250 END \
         FROM (VALUES ('PAID', true), ('PAID', false), ('PAID', false), ('SETTLED', true), \
                      ('FAILED', false)) AS old (status, started) \
         RETURNING payment_id",
    )
    .fetch_all(&mut connection)
    .await
    .unwrap();
    sqlx::query(
        "WITH sent AS (INSERT INTO payout (request_id, merchant_id, amount, bank_name, \
             bank_account_number, payout_status, requested_at, public_id) \
             VALUES ('settlement-old', 8, 9750, 'KB', 'account', 'UNCONFIRMED', now(), \
                     gen_random_uuid()) RETURNING payout_id) \
         INSERT INTO payout_payment (payout_id, payment_id, attempt) SELECT payout_id, $1, 1 FROM sent",
    )
    .bind(stored[2])
    .execute(&mut connection)
    .await
    .unwrap();

    postgres
        .migrations()
        .run_to(THE_LAST_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT, &mut connection)
        .await
        .unwrap();

    let waiting: Vec<i64> =
        sqlx::query_scalar("SELECT payment_id FROM payment_ledger_late_payout ORDER BY payment_id")
            .fetch_all(&mut connection)
            .await
            .unwrap();
    assert_eq!(waiting, [stored[0], stored[2]]);
}
