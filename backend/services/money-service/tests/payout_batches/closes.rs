use money_service::failpoints::APPROVAL_BEFORE_CARRY_OUT;
use serde_json::Value;

use super::{
    PRICE, StatusCode,
    evidence::Granted,
    json, names,
    rechecks::LOCK_OF_THE_MERCHANT,
    releases::{ALL, APPROVER, GRANTS, REQUESTER, because},
    sorted, until_waits_for,
};
use crate::support::{concurrently, new_member};

const CANCELLED: i64 = 71;
const OUTCOMES: &str = "SELECT count(*) FROM payout_batch_evidence WHERE kind <> 'HOLD'";
const RELEASES: &str = "SELECT count(*) FROM payout_batch_work WHERE kind = 'RELEASE'";
const CARRIED_OUT: &str = "SELECT count(*) FROM approval_decision WHERE decision = 'CARRIED_OUT'";

impl Granted {
    async fn hold_of_banking(&self, hold: i64, cancelled: Option<i64>) -> Value {
        let mut body = self.batches.evidence_body(&self.batch, "HOLD", hold).await;
        if let Some(number) = cancelled {
            body["cancelledNumber"] = json!(number.to_string());
        }
        body
    }

    async fn banking_holds_with(&self, hold: i64, cancelled: Option<i64>) {
        let body = self.hold_of_banking(hold, cancelled).await;
        assert_eq!(self.batches.told(&body).await, StatusCode::OK);
    }

    async fn cancel_confirmed() -> Self {
        let granted = Self::start().await;
        granted.banking_holds_with(1, Some(CANCELLED)).await;
        granted.batches.every_statement_is_taken().await;
        granted
    }

    async fn stays_open(&self, holds: Value) {
        let read = self.batches.read(&self.batch).await;
        assert_eq!(read["state"], "OPEN", "{read}");
        assert_eq!(self.batches.total(OUTCOMES).await, 0);
        assert_eq!(self.batches.total(RELEASES).await, 0);
        assert_eq!(json!(self.batches.ended(&self.batch).await), holds);
        assert!(read["held"].is_object(), "{read}");
        assert_eq!(self.batches.unresolved().await, ALL);
        let next = self.batches.ready(&self.merchant, PRICE).await;
        assert_eq!(next["decision"], "BATCH_OF_THE_DAY", "{next}");
        assert_eq!(next["batch"]["batchId"], self.batch["batchId"], "{next}");
    }

    async fn is_closed_as_cancelled(&self, holds: Value) {
        let read = self.batches.read(&self.batch).await;
        assert_eq!(
            json!([read["state"], read["transactionNumber"]]),
            json!(["CANCELLED", CANCELLED.to_string()]),
            "{read}"
        );
        self.is_released(holds).await;
    }

    async fn ends(&self) -> Value {
        self.batches.post_the_payments().await;
        let (ends,): (Value,) = sqlx::query_as(
            "SELECT jsonb_build_object(
               'batch', (SELECT jsonb_agg(jsonb_build_array(closed_as, of_the_account, closed_at IS NOT NULL))
                         FROM payout_batch),
               'evidence', (SELECT jsonb_agg(jsonb_build_array(kind, transaction_number, return_request_id))
                            FROM payout_batch_evidence WHERE kind <> 'HOLD'),
               'openHolds', (SELECT count(*) FROM payout_batch_evidence WHERE kind = 'HOLD' AND ended_at IS NULL),
               'work', (SELECT jsonb_agg(jsonb_build_array(kind, payments, amount, through_payment_id > 0,
                          done_at IS NOT NULL, stopped_at IS NOT NULL)) FROM payout_batch_work),
               'items', (SELECT jsonb_build_array(count(*), count(released_at), sum(sent)) FROM payout_batch_item),
               'usage', (SELECT jsonb_agg(jsonb_build_array(round_amount, unresolved_amount)) FROM payout_usage),
               'waits', (SELECT coalesce(jsonb_agg(reason), '[]') FROM payout_batch_wait),
               'entries', (SELECT jsonb_agg(DISTINCT regexp_replace(entry_key, '[0-9a-f-]{36}|[0-9]+', '#', 'g'))
                           FROM ledger_entry),
               'entryCount', (SELECT count(*) FROM ledger_entry),
               'lines', (SELECT jsonb_agg(jsonb_build_array(account_type, total) ORDER BY account_type)
                         FROM (SELECT account_type, sum(amount) AS total FROM ledger_line
                               GROUP BY account_type) balance),
               'reservation', (SELECT count(*) FROM payout_batch_reservation))",
        )
        .fetch_one(self.batches.money.database.pool())
        .await
        .unwrap();
        ends
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_people_close_an_open_batch_whose_cancel_the_bank_confirmed_and_the_next_batch_pays() {
    let granted = Granted::cancel_confirmed().await;
    let batches = &granted.batches;
    assert_eq!(
        batches.releasable(&granted.batch).await,
        json!({
            "holds": 1, "throughHold": 1, "unmet": [], "closesAs": "CANCELLED",
            "statementsThrough": batches.statements_end_on().await.to_string(), "asked": null
        })
    );

    let asked = batches.asks_to_release(&granted.batch, "close-1").await;

    granted
        .stays_open(json!([[1, "TOLD_BY_BANKING", null]]))
        .await;
    let (status, held) = batches.dispatch(&granted.batch).await;
    assert_eq!(
        (status, &held["decision"]),
        (StatusCode::OK, &json!("INQUIRE_ONLY")),
        "{held}"
    );
    let (status, own) = batches.approves(REQUESTER, &asked["approvalId"]).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{own}");
    assert_eq!(own["error"], "APPROVAL_OF_OWN_REQUEST", "{own}");
    granted
        .stays_open(json!([[1, "TOLD_BY_BANKING", null]]))
        .await;

    let (status, carried) = batches.approves(APPROVER, &asked["approvalId"]).await;

    assert_eq!(status, StatusCode::OK, "{carried}");
    assert_eq!(
        json!([
            carried["status"],
            carried["action"],
            carried["needed"],
            carried["amount"],
            carried["detail"]["closesAs"],
            carried["detail"]["closedAs"],
            carried["detail"]["throughHold"]
        ]),
        json!([
            "CARRIED_OUT",
            "PAYOUT_HOLD_RELEASE",
            "SECOND_PERSON",
            ALL,
            "CANCELLED",
            null,
            1
        ]),
        "{carried}"
    );
    granted
        .is_closed_as_cancelled(json!([[1, "TOLD_BY_BANKING", "RELEASED"]]))
        .await;
    let (status, again) = batches.dispatch(&granted.batch).await;
    assert_eq!(
        (status, &again["decision"]),
        (StatusCode::OK, &json!("INQUIRE_ONLY")),
        "{again}"
    );
    assert_eq!(batches.total(GRANTS).await, 1);
    batches.post_the_payments().await;
    batches.a_day_passes().await;
    let again = batches.made(&granted.merchant).await;
    assert_eq!(
        names(batches.items(&again).await),
        sorted(&granted.paid.iter().collect::<Vec<_>>())
    );
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_item WHERE released_at IS NULL")
            .await,
        3
    );
    batches.granted(&again).await;
    assert_eq!(batches.unresolved().await, ALL);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_closed_by_two_people_ends_as_one_the_bank_proved_cancelled() {
    let proven = Granted::start().await;
    assert_eq!(
        proven
            .batches
            .tell(&proven.batch, "CANCELLATION", CANCELLED)
            .await,
        StatusCode::OK
    );
    let closed = Granted::cancel_confirmed().await;
    closed.batches.releases(&closed.batch, "close-1").await;

    let (proven, closed) = (proven.ends().await, closed.ends().await);

    assert_eq!(closed, proven);
    assert_eq!(
        json!([
            closed["batch"],
            closed["evidence"],
            closed["openHolds"],
            closed["work"],
            closed["items"],
            closed["usage"],
            closed["waits"]
        ]),
        json!([
            [["CANCELLED", null, true]],
            [["CANCELLATION", CANCELLED, null]],
            0,
            [["RELEASE", 3, ALL, true, true, false]],
            [3, 3, ALL],
            [[ALL, 0]],
            []
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_closed_while_one_thing_a_close_needs_is_missing() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    assert_eq!(batches.releasable(&granted.batch).await, json!(null));
    let (status, open) = batches
        .release_as(REQUESTER, &granted.batch, &because("close-0"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{open}");
    assert_eq!(open["error"], "PAYOUT_BATCH_NOT_HELD", "{open}");

    granted.banking_holds_with(1, None).await;
    batches.every_statement_is_taken().await;
    assert_eq!(
        batches.unmet(&granted.batch).await,
        json!(["OUTCOME_NOT_PROVEN"])
    );
    assert_eq!(
        batches.releasable(&granted.batch).await["closesAs"],
        json!(null)
    );

    granted.banking_holds_with(2, Some(CANCELLED)).await;
    assert_eq!(batches.unmet(&granted.batch).await, json!([]));
    assert_eq!(
        batches.releasable(&granted.batch).await["closesAs"],
        "CANCELLED"
    );

    batches
        .money
        .execute(
            "DELETE FROM cash_statement_taken WHERE statement_day = (SELECT max(statement_day) FROM cash_statement_taken)",
        )
        .await;
    assert_eq!(
        batches.unmet(&granted.batch).await,
        json!(["STATEMENT_NOT_COMPLETE"])
    );
    batches.every_statement_is_taken().await;

    let id = granted.batch["batchId"].as_str().unwrap();
    for line in [
        format!("'payout-batch-{id}', 900"),
        format!("'of-another-request', {CANCELLED}"),
    ] {
        batches
            .in_the_statements(&format!(
                "INSERT INTO cash_item (account, currency, side, request_id, transaction_number, statement_day, \
                   statement_revision, amount, occurred_at, first_day, state, closed_at) \
                 VALUES ('jaypay', 'KRW', 'BANK', {line}, '2026-01-03', 1, -5, now(), '2026-01-03', \
                   'UNMATCHED', now())"
            ))
            .await;
        assert_eq!(
            batches.unmet(&granted.batch).await,
            json!(["REQUEST_ON_THE_STATEMENT"])
        );
        batches.money.execute("DELETE FROM cash_item").await;
    }

    granted.banking_holds_with(3, None).await;
    assert_eq!(
        batches.unmet(&granted.batch).await,
        json!(["OUTCOME_NOT_PROVEN"])
    );
    granted
        .stays_open(json!([
            [1, "TOLD_BY_BANKING", null],
            [2, "TOLD_BY_BANKING", null],
            [3, "TOLD_BY_BANKING", null]
        ]))
        .await;
    assert_eq!(
        batches.total("SELECT count(*) FROM approval_request").await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_says_that_a_cancel_is_confirmed_only_with_the_number_of_the_bank() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    for number in [
        json!("0"),
        json!("-1"),
        json!("seventy"),
        json!(71),
        json!(""),
    ] {
        let mut hold = granted.hold_of_banking(1, None).await;
        hold["cancelledNumber"] = number;
        assert_eq!(batches.told(&hold).await, StatusCode::BAD_REQUEST, "{hold}");
    }
    for kind in ["MOVEMENT", "REFUSAL", "CANCELLATION", "RETURN"] {
        let mut other = batches.evidence_body(&granted.batch, kind, CANCELLED).await;
        other["cancelledNumber"] = json!("71");
        assert_eq!(
            batches.told(&other).await,
            StatusCode::BAD_REQUEST,
            "{kind}"
        );
    }
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_evidence")
            .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_bank_says_between_the_request_and_the_approval_overtakes_the_close() {
    let granted = Granted::cancel_confirmed().await;
    let batches = &granted.batches;
    let asked = batches.asks_to_release(&granted.batch, "close-1").await;

    granted.banking_holds_with(2, None).await;
    let (status, overtaken) = batches.approves(APPROVER, &asked["approvalId"]).await;

    assert_eq!(status, StatusCode::OK, "{overtaken}");
    assert_eq!(
        json!([overtaken["status"], overtaken["outcome"]]),
        json!(["OVERTAKEN", "NEW_CONTRADICTION"]),
        "{overtaken}"
    );
    granted
        .stays_open(json!([
            [1, "TOLD_BY_BANKING", null],
            [2, "TOLD_BY_BANKING", null]
        ]))
        .await;
    assert_eq!(
        batches.unmet(&granted.batch).await,
        json!(["OUTCOME_NOT_PROVEN"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_statement_that_changes_between_the_request_and_the_approval_overtakes_the_close() {
    let id = |granted: &Granted| granted.batch["batchId"].as_str().unwrap().to_owned();
    for (changed, outcome) in [
        (
            "INSERT INTO cash_item (account, currency, side, request_id, transaction_number, statement_day, \
               statement_revision, amount, occurred_at, first_day, state) \
             VALUES ('jaypay', 'KRW', 'BANK', 'payout-batch-{id}', 900, '2026-01-03', 1, -5, now(), \
               '2026-01-03', 'UNMATCHED')",
            "REQUEST_ON_THE_STATEMENT",
        ),
        (
            "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, document, \
               digest, opening_balance, closing_balance, line_count, listed_at) \
             SELECT account, currency, statement_day, 2, source, document || '-2', digest, 0, 0, 0, now() \
             FROM cash_statement_pin ORDER BY statement_day DESC LIMIT 1",
            "STATEMENT_NOT_COMPLETE",
        ),
    ] {
        let granted = Granted::cancel_confirmed().await;
        let batches = &granted.batches;
        let asked = batches.asks_to_release(&granted.batch, "close-1").await;
        batches
            .in_the_statements(&changed.replace("{id}", &id(&granted)))
            .await;

        let (status, overtaken) = batches.approves(APPROVER, &asked["approvalId"]).await;

        assert_eq!(status, StatusCode::OK, "{overtaken}");
        assert_eq!(
            json!([overtaken["status"], overtaken["outcome"]]),
            json!(["OVERTAKEN", outcome]),
            "{overtaken}"
        );
        granted
            .stays_open(json!([[1, "TOLD_BY_BANKING", null]]))
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movement_the_bank_proves_before_the_approval_overtakes_the_close_and_the_batch_moved() {
    let granted = Granted::cancel_confirmed().await;
    let batches = &granted.batches;
    let asked = batches.asks_to_release(&granted.batch, "close-1").await;
    assert_eq!(
        batches.tell(&granted.batch, "MOVEMENT", CANCELLED).await,
        StatusCode::OK
    );

    let (status, overtaken) = batches.approves(APPROVER, &asked["approvalId"]).await;

    assert_eq!(status, StatusCode::OK, "{overtaken}");
    assert_eq!(
        json!([overtaken["status"], overtaken["outcome"]]),
        json!(["OVERTAKEN", "PAYOUT_BATCH_CLOSED_MEANWHILE"]),
        "{overtaken}"
    );
    let read = batches.read(&granted.batch).await;
    assert_eq!(read["state"], "MOVED", "{read}");
    granted
        .stays_held(json!([[1, "TOLD_BY_BANKING", null]]))
        .await;
    assert_eq!(batches.total(RELEASES).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_approvals_and_a_sweep_at_once_close_a_batch_once() {
    let granted = Granted::cancel_confirmed().await;
    let batches = &granted.batches;
    let asked = batches.asks_to_release(&granted.batch, "close-1").await;
    let next = std::sync::atomic::AtomicUsize::new(0);

    let approving = concurrently(2, || {
        let staff = [APPROVER, "ops-3"][next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)];
        let approval = batches.approval(staff, &asked["approvalId"]);
        async move { approval.send().await.unwrap().status().as_u16() }
    });
    let (mut statuses, swept) = tokio::join!(approving, batches.money.approvals.sweep());

    swept.unwrap();
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409]);
    batches.money.approvals.sweep().await.unwrap();
    granted
        .is_closed_as_cancelled(json!([[1, "TOLD_BY_BANKING", "RELEASED"]]))
        .await;
    assert_eq!(
        (
            batches.total(OUTCOMES).await,
            batches.total(RELEASES).await,
            batches.total(CARRIED_OUT).await
        ),
        (1, 1, 1)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_and_a_movement_at_once_leave_one_outcome_and_the_batch_held_either_way() {
    let mut ended = std::collections::BTreeSet::new();
    for round in 0..6 {
        let granted = Granted::cancel_confirmed().await;
        let batches = &granted.batches;
        let asked = batches.asks_to_release(&granted.batch, "close-1").await;
        let moved = batches
            .evidence_body(&granted.batch, "MOVEMENT", CANCELLED)
            .await;

        let ((status, decided), told) = tokio::join!(
            batches.approves(APPROVER, &asked["approvalId"]),
            batches.told(&moved)
        );

        assert_eq!(status, StatusCode::OK, "{decided}");
        let read = batches.read(&granted.batch).await;
        let holds = json!(batches.ended(&granted.batch).await);
        match decided["status"].as_str() {
            Some("CARRIED_OUT") => {
                assert_eq!(told, StatusCode::CONFLICT);
                assert_eq!(read["state"], "CANCELLED", "{read}");
                assert_eq!(
                    holds,
                    json!([
                        [1, "TOLD_BY_BANKING", "RELEASED"],
                        [2, "ANOTHER_OUTCOME", null]
                    ])
                );
            }
            Some("OVERTAKEN") => {
                assert_eq!(told, StatusCode::OK);
                assert_eq!(read["state"], "MOVED", "{read}");
                assert_eq!(holds, json!([[1, "TOLD_BY_BANKING", null]]));
            }
            _ => panic!("round {round} {decided}"),
        }
        assert_eq!(batches.total(OUTCOMES).await, 1, "round {round}");
        assert_eq!(batches.unresolved().await, ALL, "round {round} {decided}");
        granted.waits().await;
        ended.insert(decided["status"].as_str().unwrap().to_owned());
    }
    assert!(!ended.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_ends_before_the_close_is_carried_out_leaves_it_whole_and_the_next_ends_it()
{
    let granted = Granted::cancel_confirmed().await;
    let batches = &granted.batches;
    let money = &batches.money;
    let asked = batches.asks_to_release(&granted.batch, "close-1").await;

    fail_parallel::cfg(
        money.settings.failpoints.clone(),
        APPROVAL_BEFORE_CARRY_OUT,
        "panic",
    )
    .unwrap();
    let died = batches
        .approval(APPROVER, &asked["approvalId"])
        .send()
        .await;
    assert!(died.is_err(), "{died:?}");
    fail_parallel::remove(money.settings.failpoints.clone(), APPROVAL_BEFORE_CARRY_OUT);
    let (_, approved) = money.get("/money/approvals?status=APPROVED").await;
    assert_eq!(
        approved["approvals"][0]["approvalId"], asked["approvalId"],
        "{approved}"
    );
    granted
        .stays_open(json!([[1, "TOLD_BY_BANKING", null]]))
        .await;
    let waiting = batches.releasable(&granted.batch).await["asked"].clone();
    assert_eq!(waiting["status"], "APPROVED", "{waiting}");

    let holder = batches
        .keeps(&LOCK_OF_THE_MERCHANT.replace("{merchant}", &granted.merchant))
        .await;
    let usage = batches.keeps("SELECT 1 FROM payout_usage FOR UPDATE").await;
    let sweeping = {
        let approvals = money.approvals.clone();
        tokio::spawn(async move { approvals.sweep().await })
    };
    until_waits_for(money, "hashtext('payout-batch')").await;
    holder.rollback().await.unwrap();
    batches.ends_waiting("UPDATE payout_usage").await;
    sweeping.await.unwrap().unwrap();
    usage.rollback().await.unwrap();
    granted
        .stays_open(json!([[1, "TOLD_BY_BANKING", null]]))
        .await;

    money.approvals.sweep().await.unwrap();

    granted
        .is_closed_as_cancelled(json!([[1, "TOLD_BY_BANKING", "RELEASED"]]))
        .await;
    let id = asked["approvalId"].as_i64().unwrap();
    let carried = money.approvals.book.find(id).await.unwrap().unwrap();
    for _ in 0..2 {
        money.approvals.carry_out(&carried).await;
        money.approvals.sweep().await.unwrap();
    }
    granted
        .is_closed_as_cancelled(json!([[1, "TOLD_BY_BANKING", "RELEASED"]]))
        .await;
    assert_eq!(
        (
            batches.total(OUTCOMES).await,
            batches.total(RELEASES).await,
            batches.total(CARRIED_OUT).await
        ),
        (1, 1, 1)
    );
    assert_eq!(
        batches.asks_to_release(&granted.batch, "close-1").await,
        asked
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_that_shows_up_after_the_close_holds_the_batch_again_and_its_merchant_waits() {
    let granted = Granted::cancel_confirmed().await;
    let batches = &granted.batches;
    batches.releases(&granted.batch, "close-1").await;
    batches.post_the_payments().await;
    granted.banking_holds_with(1, Some(CANCELLED)).await;
    granted
        .is_closed_as_cancelled(json!([[1, "TOLD_BY_BANKING", "RELEASED"]]))
        .await;
    batches.a_day_passes().await;
    let next = batches.made(&granted.merchant).await;

    granted.banking_holds_with(2, None).await;

    let again = json!([
        [1, "TOLD_BY_BANKING", "RELEASED"],
        [2, "TOLD_BY_BANKING", null]
    ]);
    assert_eq!(json!(batches.ended(&granted.batch).await), again);
    assert_eq!(batches.unresolved().await, ALL);
    assert_eq!(batches.dispatch(&next).await.0, StatusCode::CONFLICT);
    assert_eq!(batches.total(GRANTS).await, 1);
    granted.contradicted_by("MOVEMENT", CANCELLED).await;
    assert_eq!(batches.total(OUTCOMES).await, 1);
    let read = batches.read(&granted.batch).await;
    assert_eq!(read["state"], "CANCELLED", "{read}");
    let id = granted.batch["batchId"].as_str().unwrap();
    batches.every_statement_is_taken().await;
    batches
        .in_the_statements(&format!(
            "INSERT INTO cash_item (account, currency, side, request_id, transaction_number, statement_day, \
               statement_revision, amount, occurred_at, first_day, state) \
             VALUES ('jaypay', 'KRW', 'BANK', 'payout-batch-{id}', {CANCELLED}, '2026-01-03', 1, -5, now(), \
               '2026-01-03', 'UNMATCHED')"
        ))
        .await;
    assert_eq!(
        batches.unmet(&granted.batch).await,
        json!(["REQUEST_ON_THE_STATEMENT"])
    );
    assert_eq!(
        batches.releasable(&granted.batch).await["closesAs"],
        json!(null)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_hold_of_banking_decides_whether_a_cancel_is_confirmed_in_whatever_order_they_arrive()
 {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let holds = "SELECT count(*) FROM payout_batch_evidence WHERE kind = 'HOLD'";

    granted.banking_holds_with(2, None).await;
    granted.banking_holds_with(1, Some(CANCELLED)).await;
    batches.every_statement_is_taken().await;

    for _ in 0..2 {
        assert_eq!(
            batches.unmet(&granted.batch).await,
            json!(["OUTCOME_NOT_PROVEN"])
        );
        assert_eq!(
            batches.releasable(&granted.batch).await["closesAs"],
            json!(null)
        );
        granted.banking_holds_with(1, Some(CANCELLED)).await;
        granted.banking_holds_with(2, None).await;
        assert_eq!(batches.total(holds).await, 2);
    }
    let (status, refused) = batches
        .release_as(REQUESTER, &granted.batch, &because("close-1"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_HOLD_NOT_RELEASABLE", "{refused}");

    granted.banking_holds_with(4, Some(CANCELLED)).await;
    granted.banking_holds_with(3, None).await;
    batches.every_statement_is_taken().await;

    assert_eq!(batches.unmet(&granted.batch).await, json!([]));
    assert_eq!(
        batches.releasable(&granted.batch).await["closesAs"],
        "CANCELLED"
    );
    batches.releases(&granted.batch, "close-2").await;
    let read = batches.read(&granted.batch).await;
    assert_eq!(read["state"], "CANCELLED", "{read}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_is_not_confirmed_while_a_hold_says_that_money_of_the_transfer_moved_or_came_back()
{
    let last_hold = "SELECT told_kind FROM payout_batch_evidence WHERE kind = 'HOLD' ORDER BY hold_number DESC LIMIT 1";
    for said in [&["RETURN"][..], &["REFUSAL", "MOVEMENT"]] {
        let granted = Granted::cancel_confirmed().await;
        let batches = &granted.batches;
        for kind in said {
            assert_eq!(batches.unmet(&granted.batch).await, json!([]), "{kind}");
            assert_eq!(
                batches.tell(&granted.batch, kind, 5).await,
                StatusCode::CONFLICT,
                "{kind}"
            );
            let held: String = sqlx::query_scalar(last_hold)
                .fetch_one(batches.money.database.pool())
                .await
                .unwrap();
            assert_eq!(&held, kind);
        }
        let read = batches.read(&granted.batch).await;
        assert_eq!(read["state"], "OPEN", "{read}");

        assert_eq!(
            batches.unmet(&granted.batch).await,
            json!(["OUTCOME_NOT_PROVEN"]),
            "{said:?}"
        );
        let (status, refused) = batches
            .release_as(REQUESTER, &granted.batch, &because("close-1"))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "PAYOUT_HOLD_NOT_RELEASABLE", "{refused}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_under_a_number_that_proves_another_batch_closes_nothing() {
    let granted = Granted::cancel_confirmed().await;
    let batches = &granted.batches;
    let (_, other) = batches.granted_batch(&new_member(), &[PRICE]).await;
    let asked = batches.asks_to_release(&granted.batch, "close-1").await;
    assert_eq!(
        batches.tell(&other, "MOVEMENT", CANCELLED).await,
        StatusCode::OK
    );

    assert_eq!(
        batches.unmet(&granted.batch).await,
        json!(["OUTCOME_NOT_PROVEN"])
    );
    assert_eq!(
        batches.releasable(&granted.batch).await["closesAs"],
        json!(null)
    );
    let (status, overtaken) = batches.approves(APPROVER, &asked["approvalId"]).await;
    assert_eq!(status, StatusCode::OK, "{overtaken}");
    assert_eq!(
        json!([overtaken["status"], overtaken["outcome"]]),
        json!(["OVERTAKEN", "OUTCOME_NOT_PROVEN"]),
        "{overtaken}"
    );
    let read = batches.read(&granted.batch).await;
    assert_eq!(read["state"], "OPEN", "{read}");
    assert_eq!(batches.read(&other).await["state"], "MOVED");
}
