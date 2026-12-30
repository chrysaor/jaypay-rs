use jaypay_common::jobs::{self, Job};
use serde_json::Value;

use super::{
    ACCOUNT, Batches, PRICE, Paid, StatusCode,
    drafts::{BATCHES, HELD_ITEMS, MANY, OPEN_DRAFTS},
    evidence::Granted,
    json, names, new_member,
    posting::pace,
    sorted, until_waits_for,
};
use crate::support::concurrently;

const ALL: i64 = 6 * PRICE;
const PROGRESS: &str = "/ledger/payout-progress/batches";
const ASKED: &str = "SELECT count(*) FROM payout_batch_recheck";
const KINDS: [&str; 3] = ["CONFIRMATION", "REVERSAL", "RELEASE"];
pub(super) const LOCK_OF_THE_MERCHANT: &str =
    "SELECT pg_advisory_xact_lock(hashtext('payout-batch'), hashtext('{merchant}'))";

fn because(key: &str) -> Value {
    json!({
        "requestKey": key, "reasonCode": "SYSTEM_FAULT", "reason": "The obligation was put right",
        "reference": "T-1",
    })
}

impl Batches {
    async fn recheck_as(&self, staff: Option<&str>, id: &str, body: &Value) -> (StatusCode, Value) {
        let mut asked = self
            .money
            .client()
            .post(format!("{}{PROGRESS}/{id}/recheck", self.money.service))
            .json(body);
        if let Some(staff) = staff {
            asked = asked.header("x-jaypay-staff", staff);
        }
        self.money.send_once(asked).await
    }

    async fn recheck(&self, batch: &Value, key: &str) -> (StatusCode, Value) {
        let id = batch["batchId"].as_str().unwrap();
        self.recheck_as(Some("ops-1"), id, &because(key)).await
    }

    pub(super) async fn checks_again(&self, batch: &Value, key: &str) -> Value {
        let (status, answer) = self.recheck(batch, key).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["recheck"].clone()
    }

    async fn rechecks(&self, batch: &Value) -> Vec<Value> {
        let id = batch["batchId"].as_str().unwrap();
        let read = self
            .money
            .client()
            .get(format!("{}{PROGRESS}/{id}/rechecks", self.money.service))
            .header("x-jaypay-staff", "ops-2");
        let (status, answer) = self.money.send_once(read).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["rechecks"].as_array().unwrap().clone()
    }

    async fn outcomes(&self, batch: &Value) -> Vec<Value> {
        self.rechecks(batch)
            .await
            .iter()
            .map(|recheck| recheck["outcome"].clone())
            .collect()
    }

    async fn progress(&self, batch: &Value) -> Value {
        let id = batch["batchId"].as_str().unwrap();
        let (status, answer) = self.money.get(&format!("{PROGRESS}/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["batch"].clone()
    }

    async fn owes_by_one(&self, paid: &Paid, more: i64) {
        self.money
            .execute(&format!(
                "UPDATE payout_obligation SET owed = owed + {more}, sent = sent + {more} WHERE payment_id = {}",
                paid.payment_id
            ))
            .await;
    }

    async fn stopped_draft(&self, merchant: &str) -> (Vec<Paid>, Value) {
        let paid = self.three_recorded(merchant).await;
        let draft = self.closed(merchant).await;
        self.owes_by_one(&paid[1], 1).await;
        self.look(pace(1)).await;
        let stopped = self.progress(&draft).await;
        assert_eq!(stopped["stage"], "DRAFT_STOPPED", "{stopped}");
        assert_eq!(stopped["draft"]["payments"], 1);
        (paid, draft)
    }

    async fn held_rows(&self) -> Vec<(String, Option<String>, bool)> {
        sqlx::query_as(
            "SELECT held_because, ended_because, ended_by_recheck IS NOT NULL
             FROM payout_batch_evidence WHERE kind = 'HOLD' ORDER BY recorded_at",
        )
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
    }

    pub(super) async fn ends_waiting(&self, statement: &str) {
        let pid = until_waits_for(&self.money, statement).await;
        sqlx::query("SELECT pg_terminate_backend($1)")
            .bind(pid)
            .execute(self.money.owner.pool())
            .await
            .unwrap();
    }

    fn looks(&self, payments_at_once: u32) -> tokio::task::JoinHandle<Result<(), sqlx::Error>> {
        let posting = self.posting(pace(payments_at_once));
        let pool = self.money.database.pool().clone();
        tokio::spawn(async move { jobs::look(&pool, &posting).await.map(|_| ()) })
    }
}

impl Granted {
    fn second(&self) -> String {
        self.in_order()[1].clone()
    }

    async fn spoils(&self, by: i64) {
        self.batches
            .money
            .execute(&format!(
                "UPDATE payout_obligation SET control_revision = control_revision + {by} WHERE payment_id = {}",
                self.second()
            ))
            .await;
    }

    async fn is_mended(&self) {
        self.spoils(-1_000_000).await;
    }

    async fn stopped_in(kind: &str) -> Self {
        let granted = Self::start().await;
        if kind == "RELEASE" {
            granted.told("REFUSAL", 71).await;
        } else {
            granted.told("MOVEMENT", 71).await;
        }
        if kind == "REVERSAL" {
            granted.batches.post_the_payments().await;
            granted.told("RETURN", 71).await;
        }
        granted.spoils(1_000_000).await;
        granted.batches.look(pace(1)).await;
        granted.is_stopped(kind).await;
        granted
    }

    async fn of(&self, kind: &str) -> Value {
        let work = self.work().await;
        work.iter()
            .find(|work| work["kind"] == kind)
            .unwrap()
            .clone()
    }

    async fn is_stopped(&self, kind: &str) {
        let work = self.of(kind).await;
        assert_eq!(
            json!([work["state"], work["payments"], work["stoppedAtPayment"]]),
            json!(["STOPPED", 1, self.second()]),
            "{work}"
        );
        let told = match kind {
            "CONFIRMATION" => json!(["MOVEMENT", "71"]),
            "REVERSAL" => json!(["RETURN", "1071"]),
            _ => json!(["REFUSAL", "71"]),
        };
        self.is_held("PAYOUTS_DO_NOT_MATCH", told).await;
    }

    async fn is_done_once(&self, kind: &str) {
        assert_eq!(
            json!([
                self.of(kind).await["state"],
                self.of(kind).await["payments"],
                self.of(kind).await["amount"]
            ]),
            json!(["DONE", 3, ALL])
        );
        let written = match kind {
            "CONFIRMATION" => (3, 0, 0),
            "REVERSAL" => (3, 3, 3),
            _ => (0, 0, 3),
        };
        let of_its_payments: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM ledger_entry WHERE entry_key = ANY(array_agg('confirmed:payout:' || payment_id))),
                    (SELECT count(*) FROM ledger_entry WHERE entry_key = ANY(array_agg('returned:payout:' || payment_id))),
                    count(released_at),
                    (SELECT count(*) FROM ledger_command WHERE scope = 'PAYOUT_CONFIRMATION'
                       AND business_id = ANY(array_agg(payment_id::text)))
             FROM payout_batch_item WHERE batch_id::text = $1",
        )
        .bind(self.batch["batchId"].as_str().unwrap())
        .fetch_one(self.batches.money.database.pool())
        .await
        .unwrap();
        assert_eq!(
            of_its_payments,
            (written.0, written.1, written.2, written.0)
        );
        self.balances().await;
    }

    async fn is_free(&self) {
        assert_eq!(self.batches.read(&self.batch).await["held"], json!(null));
        assert_eq!(self.batches.unresolved().await, 0);
    }

    async fn waits_for_the_next(&self) {
        let next = self.batches.make(&self.merchant, ACCOUNT).await;
        assert_eq!(
            json!([next["decision"], next["reason"]]),
            json!(["WAITS", "HELD_BY_EVIDENCE"]),
            "{next}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_kind_of_work_is_checked_from_its_first_payment_and_ends_with_the_hold_it_made() {
    for kind in KINDS {
        let granted = Granted::stopped_in(kind).await;
        let batches = &granted.batches;
        batches.recorded(&granted.merchant, PRICE).await;
        batches.a_day_passes().await;
        let stopped = granted.of(kind).await;
        granted.is_mended().await;

        let asked = batches.checks_again(&granted.batch, "again-1").await;

        assert_eq!(
            json!([
                asked["kind"],
                asked["staff"],
                asked["reasonCode"],
                asked["reason"],
                asked["reference"]
            ]),
            json!([
                kind,
                "ops-1",
                "SYSTEM_FAULT",
                "The obligation was put right",
                "T-1"
            ])
        );
        assert_eq!(
            json!([
                asked["stoppedAt"],
                asked["stoppedBecause"],
                asked["stoppedAtPayment"],
                asked["payments"],
                asked["amount"]
            ]),
            json!([
                stopped["stoppedAt"],
                "PAYMENT_DIFFERS",
                granted.second(),
                1,
                stopped["amount"]
            ])
        );
        let waiting = granted.of(kind).await;
        assert_eq!(
            json!([
                waiting["state"],
                waiting["payments"],
                waiting["amount"],
                waiting["queuedAt"]
            ]),
            json!(["WAITING", 0, 0, stopped["queuedAt"]])
        );
        assert_eq!(batches.outcomes(&granted.batch).await, ["CHECKING"]);
        assert_eq!(
            batches.read(&granted.batch).await["held"]["reason"],
            "PAYOUTS_DO_NOT_MATCH"
        );
        assert_eq!(batches.unresolved().await, ALL);
        granted.waits_for_the_next().await;

        batches.post_the_payments().await;

        granted.is_done_once(kind).await;
        granted.is_free().await;
        let kept = batches.rechecks(&granted.batch).await;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["outcome"], "PASSED", "{kept:?}");
        assert!(kept[0]["heldSince"].is_string() && kept[0]["holdEndedAt"].is_string());
        assert_eq!(
            batches.held_rows().await,
            [(
                "PAYOUTS_DO_NOT_MATCH".into(),
                Some("CHECKED_AGAIN".into()),
                true
            )]
        );
        if kind == "REVERSAL" {
            let next = batches.make(&granted.merchant, ACCOUNT).await;
            assert_eq!(next["reason"], "RETURN_NOT_ON_THE_STATEMENT", "{next}");
            continue;
        }
        let next = batches.made(&granted.merchant).await;
        assert_eq!(next["payments"], if kind == "RELEASE" { 4 } else { 1 });
        batches.granted(&next).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_still_differs_stops_at_the_same_payment_as_often_as_it_is_checked() {
    for kind in KINDS {
        let granted = Granted::stopped_in(kind).await;
        let batches = &granted.batches;
        let held = batches.read(&granted.batch).await["held"].clone();

        for (nth, key) in ["again-1", "again-2", "again-3"].into_iter().enumerate() {
            batches.checks_again(&granted.batch, key).await;
            batches.look(pace(1)).await;

            granted.is_stopped(kind).await;
            assert_eq!(batches.read(&granted.batch).await["held"], held);
            assert_eq!(
                batches.outcomes(&granted.batch).await,
                vec!["STOPPED_AGAIN"; nth + 1]
            );
        }
        let kept = batches.rechecks(&granted.batch).await;
        let times: Vec<_> = kept
            .iter()
            .map(|recheck| recheck["stoppedAt"].as_str())
            .collect();
        assert!(times[0] > times[1] && times[1] > times[2], "{times:?}");
        assert!(kept.iter().all(|kept| kept["holdEndedAt"].is_null()));
        assert_eq!(batches.usage().await.2, ALL);

        granted.is_mended().await;
        batches.checks_again(&granted.batch, "again-4").await;
        batches.post_the_payments().await;
        granted.is_done_once(kind).await;
        granted.is_free().await;
        assert_eq!(
            batches.outcomes(&granted.batch).await,
            ["PASSED", "STOPPED_AGAIN", "STOPPED_AGAIN", "STOPPED_AGAIN"]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recheck_of_a_batch_that_lost_a_payment_never_passes() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    batches
        .money
        .execute(&format!(
            "DELETE FROM payout_batch_item WHERE payment_id = {}",
            granted.in_order()[2]
        ))
        .await;
    granted.told("MOVEMENT", 71).await;
    batches.post_the_payments().await;

    let asked = batches.checks_again(&granted.batch, "again-1").await;
    assert_eq!(asked["stoppedBecause"], "TOTAL_DIFFERS");
    assert_eq!(asked["stoppedAtPayment"], json!(null));
    batches.post_the_payments().await;

    let work = granted.of("CONFIRMATION").await;
    assert_eq!(work["stoppedBecause"], "TOTAL_DIFFERS", "{work}");
    granted
        .is_held("PAYOUTS_DO_NOT_MATCH", json!(["MOVEMENT", "71"]))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recheck_of_what_is_not_stopped_or_without_its_reason_is_refused_and_keeps_nothing() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let refused = async |batch: &Value| {
        let (status, answer) = batches.recheck(batch, "again-1").await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["error"], "PAYOUT_BATCH_NOT_STOPPED");
    };
    refused(&granted.batch).await;
    granted.told("MOVEMENT", 71).await;
    refused(&granted.batch).await;
    batches.post_the_payments().await;
    refused(&granted.batch).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let draft = batches.closed(&merchant).await;
    refused(&draft).await;

    for unknown in [uuid::Uuid::now_v7().to_string(), "of-today".into()] {
        let (status, answer) = batches
            .recheck_as(Some("ops-1"), &unknown, &because("again-1"))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
        assert_eq!(answer["error"], "PAYOUT_BATCH_NOT_FOUND");
        let (status, _) = batches
            .money
            .get(&format!("{PROGRESS}/{unknown}/rechecks"))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert_eq!(batches.total(ASKED).await, 0);

    let stopped = Granted::stopped_in("CONFIRMATION").await;
    let id = stopped.batch["batchId"].as_str().unwrap();
    for (left_out, status, error) in [
        ("requestKey", StatusCode::BAD_REQUEST, "INVALID_REQUEST_KEY"),
        ("reason", StatusCode::BAD_REQUEST, "REVIEW_REASON_REQUIRED"),
        (
            "reasonCode",
            StatusCode::BAD_REQUEST,
            "REVIEW_REASON_CODE_UNKNOWN",
        ),
        ("", StatusCode::FORBIDDEN, "STAFF_NOT_NAMED"),
    ] {
        let mut body = because("again-1");
        body.as_object_mut().unwrap().remove(left_out);
        let staff = (!left_out.is_empty()).then_some("ops-1");
        let (answered, answer) = stopped.batches.recheck_as(staff, id, &body).await;
        assert_eq!(
            (answered, &answer["error"]),
            (status, &json!(error)),
            "{answer}"
        );
    }
    assert_eq!(stopped.batches.total(ASKED).await, 0);
    stopped.is_stopped("CONFIRMATION").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_request_answers_the_same_and_starts_nothing_and_its_key_is_for_it_alone() {
    let granted = Granted::stopped_in("CONFIRMATION").await;
    let batches = &granted.batches;
    let first = batches.checks_again(&granted.batch, "again-1").await;
    assert_eq!(batches.checks_again(&granted.batch, "again-1").await, first);
    batches.look(pace(1)).await;
    granted.is_stopped("CONFIRMATION").await;

    assert_eq!(batches.checks_again(&granted.batch, "again-1").await, first);

    granted.is_stopped("CONFIRMATION").await;
    let id = granted.batch["batchId"].as_str().unwrap();
    let mut another = because("again-1");
    another["reason"] = json!("Another reason");
    for (staff, body) in [("ops-1", another), ("ops-2", because("again-1"))] {
        let (status, answer) = batches.recheck_as(Some(staff), id, &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(answer["error"], "REQUEST_KEY_REUSED", "{answer}");
    }
    assert_eq!(batches.total(ASKED).await, 1);
    granted.is_stopped("CONFIRMATION").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn staff_that_ask_at_once_start_one_recheck() {
    for one_key in [false, true] {
        let granted = Granted::stopped_in("CONFIRMATION").await;
        let batches = &granted.batches;
        let id = granted.batch["batchId"].as_str().unwrap();
        let nth = std::sync::atomic::AtomicUsize::new(0);
        let answers = concurrently(8, || {
            let nth = nth.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let key = if one_key { 0 } else { nth };
            let request = batches
                .money
                .client()
                .post(format!("{}{PROGRESS}/{id}/recheck", batches.money.service))
                .header("x-jaypay-staff", "ops-1")
                .json(&because(&format!("again-{key}")));
            async move { request.send().await.unwrap().status() }
        })
        .await;

        let taken = answers
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count();
        assert_eq!(taken, if one_key { 8 } else { 1 }, "{answers:?}");
        assert!(
            answers
                .iter()
                .all(|status| [StatusCode::OK, StatusCode::CONFLICT].contains(status))
        );
        assert_eq!(batches.total(ASKED).await, 1);
        granted.is_mended().await;
        batches.post_the_payments().await;
        granted.is_done_once("CONFIRMATION").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_that_check_at_once_write_each_payment_once_and_end_the_hold_once() {
    for kind in KINDS {
        let granted = Granted::stopped_in(kind).await;
        let batches = &granted.batches;
        granted.is_mended().await;
        batches.checks_again(&granted.batch, "again-1").await;

        let looks = concurrently(6, || {
            let (pool, posting) = (
                batches.money.database.pool().clone(),
                batches.posting(pace(1)),
            );
            async move {
                for _ in 0..5 {
                    jobs::look(&pool, &posting).await?;
                }
                Ok::<_, sqlx::Error>(())
            }
        })
        .await;
        assert!(looks.iter().all(Result::is_ok), "{looks:?}");
        batches.post_the_payments().await;

        granted.is_done_once(kind).await;
        granted.is_free().await;
        assert_eq!(batches.outcomes(&granted.batch).await, ["PASSED"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_ends_before_a_commit_of_the_recheck_leaves_what_was_and_the_next_ends_it() {
    for kind in KINDS {
        let granted = Granted::stopped_in(kind).await;
        let batches = &granted.batches;
        granted.is_mended().await;
        let holder = batches
            .keeps("LOCK TABLE payout_batch_recheck IN ACCESS EXCLUSIVE MODE")
            .await;
        let id = granted.batch["batchId"].as_str().unwrap();
        let request = batches
            .money
            .client()
            .post(format!("{}{PROGRESS}/{id}/recheck", batches.money.service))
            .header("x-jaypay-staff", "ops-1")
            .json(&because("again-1"));
        let asking = tokio::spawn(async move { request.send().await.unwrap().status() });
        batches.ends_waiting("payout_batch_recheck").await;
        assert_eq!(asking.await.unwrap(), StatusCode::SERVICE_UNAVAILABLE);
        holder.rollback().await.unwrap();
        assert_eq!(batches.total(ASKED).await, 0);
        granted.is_stopped(kind).await;

        batches.checks_again(&granted.batch, "again-1").await;
        let holder = batches
            .keeps(&LOCK_OF_THE_MERCHANT.replace("{merchant}", &granted.merchant))
            .await;
        let looking = batches.looks(1);
        batches.ends_waiting("hashtext('payout-batch')").await;
        looking.await.unwrap().unwrap();
        holder.rollback().await.unwrap();

        let work = granted.of(kind).await;
        assert_eq!(
            json!([work["state"], work["payments"]]),
            json!(["WAITING", 3]),
            "{kind} {work}"
        );
        assert_eq!(
            batches.read(&granted.batch).await["held"]["reason"],
            "PAYOUTS_DO_NOT_MATCH"
        );
        assert_eq!(batches.unresolved().await, ALL);

        batches.post_the_payments().await;
        granted.is_done_once(kind).await;
        granted.is_free().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_of_the_bank_from_before_the_stop_outlives_the_recheck() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("HOLD", 0).await;
    granted.told("MOVEMENT", 71).await;
    granted.spoils(1_000_000).await;
    batches.post_the_payments().await;
    assert_eq!(granted.of("CONFIRMATION").await["state"], "STOPPED");
    granted.is_mended().await;

    batches.checks_again(&granted.batch, "again-1").await;
    batches.post_the_payments().await;

    granted.is_done_once("CONFIRMATION").await;
    granted
        .is_held("TOLD_BY_BANKING", json!(["HOLD", null]))
        .await;
    let kept = batches.rechecks(&granted.batch).await;
    assert_eq!(
        json!([
            kept[0]["outcome"],
            kept[0]["heldSince"],
            kept[0]["holdEndedAt"]
        ]),
        json!(["PASSED", null, null])
    );
    batches.a_day_passes().await;
    batches.recorded(&granted.merchant, PRICE).await;
    granted.waits_for_the_next().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_bank_contradicts_while_a_batch_is_stopped_or_checked_holds_it_after_the_recheck()
{
    let told = [
        (
            "HOLD",
            0,
            "TOLD_BY_BANKING",
            json!(["HOLD", null]),
            StatusCode::OK,
        ),
        (
            "REFUSAL",
            72,
            "ANOTHER_OUTCOME",
            json!(["REFUSAL", "72"]),
            StatusCode::CONFLICT,
        ),
        (
            "MOVEMENT",
            72,
            "ANOTHER_OUTCOME",
            json!(["MOVEMENT", "72"]),
            StatusCode::CONFLICT,
        ),
        (
            "RETURN",
            71,
            "NUMBER_OF_ANOTHER_EVIDENCE",
            json!(["RETURN", "1071"]),
            StatusCode::CONFLICT,
        ),
    ];
    for (kind, number, reason, shown, answered) in told {
        for while_checked in [false, true] {
            let granted = Granted::stopped_in("CONFIRMATION").await;
            let batches = &granted.batches;
            if reason == "NUMBER_OF_ANOTHER_EVIDENCE" {
                let (_, other) = batches.granted_batch(&new_member(), &[PRICE]).await;
                assert_eq!(
                    batches.tell(&other, "MOVEMENT", 1_071).await,
                    StatusCode::OK
                );
                batches.post_the_payments().await;
            }
            granted.is_mended().await;
            if while_checked {
                batches.checks_again(&granted.batch, "again-1").await;
            }

            assert_eq!(
                batches.tell(&granted.batch, kind, number).await,
                answered,
                "{kind}"
            );
            assert_eq!(batches.tell(&granted.batch, kind, number).await, answered);

            granted.is_held(reason, shown.clone()).await;
            if !while_checked {
                batches.checks_again(&granted.batch, "again-1").await;
            }
            batches.post_the_payments().await;
            granted.is_done_once("CONFIRMATION").await;
            granted.is_held(reason, shown.clone()).await;
            assert_eq!(
                batches.held_rows().await,
                [
                    (
                        "PAYOUTS_DO_NOT_MATCH".into(),
                        Some("TAKEN_OVER_BY_THE_BANK".into()),
                        false
                    ),
                    (reason.into(), None, false)
                ],
                "{kind}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contradiction_after_the_recheck_ended_the_hold_holds_the_batch_anew() {
    for (kind, number, reason, shown) in [
        ("HOLD", 0, "TOLD_BY_BANKING", json!(["HOLD", null])),
        ("REFUSAL", 72, "ANOTHER_OUTCOME", json!(["REFUSAL", "72"])),
    ] {
        let granted = Granted::stopped_in("CONFIRMATION").await;
        let batches = &granted.batches;
        granted.is_mended().await;
        batches.checks_again(&granted.batch, "again-1").await;
        batches.post_the_payments().await;
        granted.is_free().await;

        batches.tell(&granted.batch, kind, number).await;

        granted.is_held(reason, shown).await;
        batches.a_day_passes().await;
        batches.recorded(&granted.merchant, PRICE).await;
        granted.waits_for_the_next().await;
        assert_eq!(batches.held_rows().await.len(), 2);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contradiction_and_the_last_payment_of_a_recheck_at_once_leave_the_batch_held() {
    let granted = Granted::stopped_in("CONFIRMATION").await;
    let batches = &granted.batches;
    granted.is_mended().await;
    batches.checks_again(&granted.batch, "again-1").await;
    let holder = batches
        .keeps(&LOCK_OF_THE_MERCHANT.replace("{merchant}", &granted.merchant))
        .await;
    let looking = batches.looks(1_000);
    until_waits_for(&batches.money, "hashtext('payout-batch')").await;
    let body = batches.evidence_body(&granted.batch, "REFUSAL", 72).await;
    let told = batches.told(&body);
    let released = async {
        while batches
            .total("SELECT count(*) FROM pg_stat_activity WHERE wait_event = 'advisory'")
            .await
            < 2
        {
            tokio::task::yield_now().await;
        }
        holder.rollback().await.unwrap();
    };
    let (status, ()) = tokio::join!(told, released);
    looking.await.unwrap().unwrap();
    batches.post_the_payments().await;

    assert_eq!(status, StatusCode::CONFLICT);
    granted.is_done_once("CONFIRMATION").await;
    granted
        .is_held("ANOTHER_OUTCOME", json!(["REFUSAL", "72"]))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_return_that_comes_while_the_confirmations_are_checked_is_booked_and_reversed_after_them()
{
    let granted = Granted::stopped_in("CONFIRMATION").await;
    let batches = &granted.batches;
    granted.is_mended().await;
    batches.checks_again(&granted.batch, "again-1").await;

    granted.told("RETURN", 71).await;
    batches.look(pace(1)).await;
    batches.post_the_payments().await;

    granted.is_done_once("REVERSAL").await;
    granted.is_free().await;
    assert_eq!(batches.progress(&granted.batch).await["stage"], "RETURNED");
    batches.a_day_passes().await;
    assert_eq!(
        batches.make(&granted.merchant, ACCOUNT).await["reason"],
        "RETURN_NOT_ON_THE_STATEMENT"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reversal_that_stops_after_a_recheck_of_the_confirmations_holds_the_batch_again() {
    let granted = Granted::stopped_in("CONFIRMATION").await;
    let batches = &granted.batches;
    granted.is_mended().await;
    batches.checks_again(&granted.batch, "again-1").await;
    batches.post_the_payments().await;
    granted.told("RETURN", 71).await;
    granted.spoils(1_000_000).await;
    batches.look(pace(1)).await;
    granted.is_stopped("REVERSAL").await;
    granted.is_mended().await;

    batches.checks_again(&granted.batch, "again-2").await;
    batches.post_the_payments().await;

    granted.is_done_once("REVERSAL").await;
    granted.is_free().await;
    let kinds: Vec<_> = batches
        .rechecks(&granted.batch)
        .await
        .iter()
        .map(|kept| json!([kept["kind"], kept["outcome"]]))
        .collect();
    assert_eq!(
        kinds,
        [
            json!(["REVERSAL", "PASSED"]),
            json!(["CONFIRMATION", "PASSED"])
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recheck_waits_for_a_paused_job_and_runs_once_it_is_resumed() {
    let granted = Granted::stopped_in("CONFIRMATION").await;
    let batches = &granted.batches;
    granted.is_mended().await;
    let until: time::OffsetDateTime =
        sqlx::query_scalar("SELECT clock_timestamp() + interval '1 hour'")
            .fetch_one(batches.money.database.pool())
            .await
            .unwrap();
    let (status, asked) = batches
        .job_asked(
            "pause",
            json!({
                "requestKey": "pause-1", "reasonCode": "OTHER", "reason": "the bank is asked",
                "until": jaypay_common::instant::text(until),
            }),
        )
        .await;
    assert!(status.is_success(), "{status} {asked}");

    batches.checks_again(&granted.batch, "again-1").await;
    assert!(!batches.look(pace(1)).await);
    assert_eq!(batches.outcomes(&granted.batch).await, ["CHECKING"]);
    assert_eq!(batches.unresolved().await, ALL);

    let (status, asked) = batches
        .job_asked(
            "resume",
            json!({"requestKey": "resume-1", "reasonCode": "OTHER", "reason": "the bank answered"}),
        )
        .await;
    assert!(status.is_success(), "{status} {asked}");
    batches.post_the_payments().await;
    granted.is_done_once("CONFIRMATION").await;
    granted.is_free().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recheck_of_an_old_stop_is_due_from_the_moment_it_was_asked_for() {
    let granted = Granted::stopped_in("CONFIRMATION").await;
    let batches = &granted.batches;
    let merchant = new_member();
    let (_, draft) = batches.stopped_draft(&merchant).await;
    batches
        .money
        .execute(
            "UPDATE payout_batch_work SET queued_at = queued_at - interval '1 day';
             UPDATE payout_batch_draft SET queued_at = queued_at - interval '1 day';
             UPDATE scheduled_job_run SET started_at = started_at - interval '1 day'",
        )
        .await;
    for batch in [&granted.batch, &draft] {
        let asked = batches.checks_again(batch, "again-1").await;
        let mut connection = batches.money.database.pool().acquire().await.unwrap();
        let standing = batches
            .posting(pace(1))
            .standing(&mut connection)
            .await
            .unwrap();
        assert!(!standing.open);
        assert_eq!(
            standing.started_last.map(jaypay_common::instant::text),
            asked["askedAt"].as_str().map(str::to_owned)
        );
        batches
            .money
            .execute(
                "UPDATE payout_batch_work SET done_at = clock_timestamp() WHERE stopped_at IS NULL",
            )
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_draft_that_is_right_again_becomes_the_batch_with_each_payment_once() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let (paid, draft) = batches.stopped_draft(&merchant).await;
    let waits = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(waits["reason"], "DRAFT_STOPPED", "{waits}");
    batches.owes_by_one(&paid[1], -1).await;

    let asked = batches.checks_again(&draft, "again-1").await;

    assert_eq!(
        json!([asked["kind"], asked["stoppedAtPayment"], asked["payments"]]),
        json!(["DRAFT", paid[1].payment_id, 1])
    );
    let making = batches.closed(&merchant).await;
    assert_eq!(
        json!([making["batchId"], making["payments"], making["amount"]]),
        json!([draft["batchId"], 0, 0])
    );
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_wait")
            .await,
        0
    );
    assert_eq!(batches.outcomes(&draft).await, ["CHECKING"]);

    assert!(batches.look(pace(1)).await);
    let batch = batches.make(&merchant, ACCOUNT).await["batch"].clone();
    assert_eq!(batch["batchId"], draft["batchId"]);
    assert_eq!(batch["amount"], ALL);
    assert_eq!(
        names(batches.items(&batch).await),
        sorted(&paid.iter().collect::<Vec<_>>())
    );
    assert_eq!(batches.outcomes(&draft).await, ["PASSED"]);
    batches.granted(&batch).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_that_still_differs_stops_again_and_what_it_took_in_is_checked_too() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let (paid, draft) = batches.stopped_draft(&merchant).await;
    batches.checks_again(&draft, "again-1").await;
    batches.look(pace(1)).await;
    let stopped = batches.progress(&draft).await;
    assert_eq!(
        json!([
            stopped["stage"],
            stopped["draft"]["stoppedAtPayment"],
            stopped["draft"]["payments"]
        ]),
        json!(["DRAFT_STOPPED", paid[1].payment_id, 1])
    );
    assert_eq!(batches.outcomes(&draft).await, ["STOPPED_AGAIN"]);
    batches.owes_by_one(&paid[1], -1).await;

    batches
        .money
        .execute(&format!(
            "UPDATE payout_batch_item SET sent = sent + 1 WHERE payment_id = {}",
            paid[0].payment_id
        ))
        .await;
    batches.checks_again(&draft, "again-2").await;
    batches.look(pace(1)).await;
    let stopped = batches.progress(&draft).await;
    assert_eq!(
        json!([
            stopped["draft"]["stoppedAtPayment"],
            stopped["draft"]["payments"]
        ]),
        json!([paid[0].payment_id, 0])
    );
    assert_eq!(batches.total(BATCHES).await, 0);
    let waits = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(waits["reason"], "DRAFT_STOPPED", "{waits}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_checked_after_its_day_or_under_a_stop_is_dropped_and_its_payments_are_free() {
    for (happens, reason) in [
        (
            "UPDATE payout_batch_draft SET payout_day = payout_day - 1,
                 day_ends_at = day_ends_at - interval '1 day'",
            "DAY_PASSED",
        ),
        (
            "UPDATE payout_merchant_limit SET maximum = 1",
            "OVER_THE_MAXIMUM",
        ),
        ("", "BLOCKED"),
    ] {
        let batches = Batches::with_limits(MANY, MANY, MANY).await;
        let merchant = new_member();
        let (paid, draft) = batches.stopped_draft(&merchant).await;
        batches.owes_by_one(&paid[1], -1).await;
        if reason == "BLOCKED" {
            batches.stop().await;
        } else {
            batches.money.execute(happens).await;
        }

        batches.checks_again(&draft, "again-1").await;
        batches.post_the_payments().await;

        assert_eq!(
            batches.dropped_because(&draft).await.as_deref(),
            Some(reason)
        );
        assert_eq!(batches.outcomes(&draft).await, ["DROPPED"]);
        for left in [BATCHES, HELD_ITEMS, OPEN_DRAFTS] {
            assert_eq!(batches.total(left).await, 0, "{reason} {left}");
        }
        let (status, answer) = batches.recheck(&draft, "again-2").await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        if reason == "DAY_PASSED" {
            let batch = batches.made(&merchant).await;
            assert_ne!(batch["batchId"], draft["batchId"]);
            assert_eq!(
                names(batches.items(&batch).await),
                sorted(&paid.iter().collect::<Vec<_>>())
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recheck_of_a_draft_goes_on_after_its_process_ended_and_beside_other_instances() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let (paid, draft) = batches.stopped_draft(&merchant).await;
    batches.owes_by_one(&paid[1], -1).await;
    batches.checks_again(&draft, "again-1").await;
    let holder = batches
        .keeps(&LOCK_OF_THE_MERCHANT.replace("{merchant}", &merchant))
        .await;
    let looking = batches.looks(1);
    batches.ends_waiting("hashtext('payout-batch')").await;
    looking.await.unwrap().unwrap();
    holder.rollback().await.unwrap();
    assert_eq!(batches.progress(&draft).await["draft"]["payments"], 3);
    assert_eq!(batches.total(BATCHES).await, 0);

    let looks = concurrently(4, || batches.looks(1)).await;
    assert!(looks.into_iter().all(|look| look.unwrap().is_ok()));
    batches.post_the_payments().await;

    assert_eq!(batches.total(BATCHES).await, 1);
    assert_eq!(batches.total(HELD_ITEMS).await, 3);
    assert_eq!(batches.outcomes(&draft).await, ["PASSED"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_history_comes_in_pages_from_the_newest_and_names_staff_only_to_staff() {
    let granted = Granted::stopped_in("CONFIRMATION").await;
    let batches = &granted.batches;
    for key in ["again-1", "again-2", "again-3"] {
        batches.checks_again(&granted.batch, key).await;
        batches.look(pace(1)).await;
    }
    let id = granted.batch["batchId"].as_str().unwrap();
    let path = format!("{PROGRESS}/{id}/rechecks");
    let (status, first) = batches.money.get(&format!("{path}?size=2")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let keys = |page: &Value| -> Vec<Value> {
        page["rechecks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|kept| json!([kept["requestKey"], kept["staff"]]))
            .collect()
    };
    assert_eq!(
        keys(&first),
        [json!(["again-3", null]), json!(["again-2", null])]
    );
    let (_, rest) = batches
        .money
        .get(&format!("{path}?size=2&before={}", first["nextBefore"]))
        .await;
    assert_eq!(keys(&rest), [json!(["again-1", null])]);
    assert_eq!(rest["nextBefore"], Value::Null);
    assert_eq!(batches.rechecks(&granted.batch).await[0]["staff"], "ops-1");
    let (status, answer) = batches.money.get(&format!("{path}?size=0")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"], "INVALID_PAGE", "{answer}");
}
