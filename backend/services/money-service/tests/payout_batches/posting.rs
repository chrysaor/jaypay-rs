use std::time::Duration;

use jaypay_common::jobs::{self, Every, Job};
use money_service::adapter::payout_batch::posting::{BatchPosting, JOB, Pace};
use serde_json::Value;
use sqlx::{Postgres, Transaction};

use super::{
    ACCOUNT, Batches, PRICE, StatusCode, evidence::Granted, json, names, new_member, sorted,
    until_waits_for,
};
use crate::support::concurrently;

const ALL: i64 = 6 * PRICE;
const NEW_ENTRY: &str = "INSERT INTO ledger_entry";

pub(super) fn pace(payments_at_once: u32) -> Pace {
    Pace {
        every: Every {
            period: Duration::from_micros(1),
            offset: Duration::ZERO,
        },
        payments_at_once,
        ..Pace::default()
    }
}

impl Batches {
    pub(super) fn posting(&self, pace: Pace) -> BatchPosting {
        BatchPosting::new(self.money.database.clone(), "an-instance".into(), pace)
    }

    pub(super) async fn look(&self, pace: Pace) -> bool {
        jobs::look(self.money.database.pool(), &self.posting(pace))
            .await
            .unwrap()
            .has_an_open_run()
    }

    pub(super) async fn post_the_payments(&self) {
        for _ in 0..50 {
            if !self.look(pace(1_000)).await {
                return;
            }
        }
        panic!("the payments of the batches were not posted in fifty runs");
    }

    async fn last_run(&self) -> (String, i64, Option<String>) {
        sqlx::query_as(
            "SELECT result, done, failure FROM scheduled_job_run ORDER BY run_id DESC LIMIT 1",
        )
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn runs(&self) -> i64 {
        self.total("SELECT count(*) FROM scheduled_job_run").await
    }

    pub(super) async fn keeps(&self, statement: &str) -> Transaction<'static, Postgres> {
        let mut holder = self.money.owner.begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
            .execute(&mut *holder)
            .await
            .unwrap();
        holder
    }

    async fn keeps_entry(&self, key: &str) -> Transaction<'static, Postgres> {
        self.keeps(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{key}', now())"
        ))
        .await
    }

    async fn sum(&self, account: &str, owner: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line
             WHERE account_type = $1 AND account_owner = $2",
        )
        .bind(account)
        .bind(owner)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn job(&self, path: &str) -> (StatusCode, Value) {
        let (status, answer) = self.money.get(&format!("/money/jobs/{JOB}{path}")).await;
        (status, answer)
    }

    pub(super) async fn job_asked(&self, action: &str, body: Value) -> (StatusCode, Value) {
        let asked = self
            .money
            .client()
            .post(format!("{}/money/jobs/{JOB}/{action}", self.money.service))
            .header("x-jaypay-staff", "ops-1")
            .json(&body);
        self.money.send_once(asked).await
    }
}

impl Granted {
    pub(super) fn in_order(&self) -> Vec<String> {
        sorted(&self.paid.iter().collect::<Vec<_>>())
    }

    async fn stops_before(&self, kind: &str, nth: usize) {
        let id = &self.in_order()[nth];
        let holder = match kind {
            "RELEASE" => {
                self.batches
                    .keeps(&format!(
                        "SELECT 1 FROM payout_batch_item WHERE payment_id = {id} FOR UPDATE"
                    ))
                    .await
            }
            "CONFIRMATION" => {
                self.batches
                    .keeps_entry(&format!("confirmed:payout:{id}"))
                    .await
            }
            _ => {
                self.batches
                    .keeps_entry(&format!("returned:payout:{id}"))
                    .await
            }
        };
        assert!(self.batches.look(pace(1)).await);
        holder.rollback().await.unwrap();
        let (result, _, failure) = self.batches.last_run().await;
        assert_eq!(result, "FAILED");
        let work = self.work().await;
        let posted = work.iter().find(|work| work["kind"] == kind).unwrap();
        assert_eq!(posted["payments"], nth, "{work:?}");
        assert!(
            failure
                .unwrap()
                .contains(self.batch["batchId"].as_str().unwrap())
        );
    }

    pub(super) async fn work(&self) -> Vec<Value> {
        let read = self.batches.read(&self.batch).await;
        read["work"].as_array().unwrap().clone()
    }

    async fn states(&self) -> Vec<Value> {
        self.work()
            .await
            .iter()
            .map(|work| {
                json!([
                    work["kind"],
                    work["state"],
                    work["payments"],
                    work["amount"]
                ])
            })
            .collect()
    }

    async fn clearing(&self) -> i64 {
        let owner = format!("payout-batch:{}", self.batch["batchId"].as_str().unwrap());
        self.batches.sum("BANK_TRANSFER_CLEARING", &owner).await
    }

    async fn moved(&self) -> i64 {
        self.batches
            .total(
                "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line WHERE account_type = 'BANK'
                   AND (entry_key LIKE 'confirmed:payout%' OR entry_key LIKE 'returned:payout%')",
            )
            .await
    }

    pub(super) async fn told(&self, kind: &str, number: i64) {
        assert_eq!(
            self.batches.tell(&self.batch, kind, number).await,
            StatusCode::OK
        );
    }

    pub(super) async fn balances(&self) {
        let (status, ledger) = self
            .batches
            .money
            .get("/ledger/reconciliation?freshness=strict")
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ledger["result"], "PASS", "{ledger}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movement_is_one_entry_of_the_bank_and_the_job_confirms_each_payout_against_it() {
    let granted = Granted::start().await;
    let batches = &granted.batches;

    granted.told("MOVEMENT", 71).await;

    assert_eq!(batches.confirmed().await, 0);
    assert_eq!(
        (granted.moved().await, granted.clearing().await),
        (-ALL, ALL)
    );
    assert_eq!(batches.usage().await, (1, ALL, 0));
    assert_eq!(
        granted.states().await,
        [json!(["CONFIRMATION", "WAITING", 0, 0])]
    );
    granted.balances().await;

    granted.stops_before("CONFIRMATION", 2).await;

    let first_two = ALL - batches.items(&granted.batch).await[2].1;
    assert_eq!(
        granted.states().await,
        [json!(["CONFIRMATION", "WAITING", 2, first_two])]
    );
    assert_eq!(granted.clearing().await, ALL - first_two);
    granted.balances().await;

    batches.post_the_payments().await;

    assert_eq!(batches.confirmed().await, 3);
    assert_eq!((granted.moved().await, granted.clearing().await), (-ALL, 0));
    let work = granted.work().await;
    assert_eq!(work.len(), 1);
    for at in ["queuedAt", "servedAt", "doneAt"] {
        assert!(work[0][at].is_string(), "{work:?}");
    }
    assert_eq!(
        granted.states().await,
        [json!(["CONFIRMATION", "DONE", 3, ALL])]
    );
    for id in granted.in_order() {
        assert_eq!(
            batches
                .sum("BANK_TRANSFER_CLEARING", &format!("payout:{id}"))
                .await,
            0
        );
    }
    granted.balances().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_return_ends_whether_it_comes_before_between_or_after_the_confirmations() {
    for confirmed_before in [0, 1, 3] {
        let granted = Granted::start().await;
        let batches = &granted.batches;
        granted.told("MOVEMENT", 71).await;
        match confirmed_before {
            0 => {}
            3 => batches.post_the_payments().await,
            nth => granted.stops_before("CONFIRMATION", nth).await,
        }

        granted.told("RETURN", 71).await;

        assert_eq!(granted.moved().await, 0, "{confirmed_before}");
        assert_eq!(batches.returned().await, 0);
        if confirmed_before < 3 {
            granted.stops_before("CONFIRMATION", 2).await;
            assert_eq!(batches.returned().await, 0);
            assert_eq!(
                granted.states().await[1],
                json!(["REVERSAL", "WAITING", 0, 0])
            );
        }

        batches.post_the_payments().await;

        assert_eq!(
            granted.states().await,
            [
                json!(["CONFIRMATION", "DONE", 3, ALL]),
                json!(["REVERSAL", "DONE", 3, ALL])
            ]
        );
        assert_eq!(
            (batches.confirmed().await, batches.returned().await),
            (3, 3)
        );
        assert_eq!((granted.moved().await, granted.clearing().await), (0, 0));
        for (id, sent) in batches.items(&granted.batch).await {
            assert_eq!(
                batches
                    .sum("BANK_TRANSFER_CLEARING", &format!("payout:{id}"))
                    .await,
                -sent
            );
        }
        assert_eq!(batches.usage().await, (1, ALL, 0));
        granted.balances().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_ended_before_its_commit_leaves_the_parts_before_it_and_is_done_once_again() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("MOVEMENT", 71).await;
    let second = granted.in_order()[1].clone();
    let holder = batches
        .keeps_entry(&format!("confirmed:payout:{second}"))
        .await;
    let posting = batches.posting(pace(1));
    let pool = batches.money.database.pool().clone();
    let looking = tokio::spawn(async move { jobs::look(&pool, &posting).await.map(|_| ()) });
    let pid = until_waits_for(&batches.money, NEW_ENTRY).await;

    sqlx::query("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .execute(batches.money.owner.pool())
        .await
        .unwrap();

    looking.await.unwrap().unwrap();
    holder.rollback().await.unwrap();
    assert_eq!(batches.confirmed().await, 1);
    assert_eq!(batches.last_run().await.0, "FAILED");
    batches.post_the_payments().await;
    assert_eq!(batches.confirmed().await, 3);
    assert_eq!(granted.clearing().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_that_lost_its_lease_writes_nothing_more_and_the_next_one_ends_the_batch() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("MOVEMENT", 71).await;
    let first = granted.in_order()[0].clone();
    let holder = batches
        .keeps_entry(&format!("confirmed:payout:{first}"))
        .await;
    let posting = batches.posting(pace(1));
    let pool = batches.money.database.pool().clone();
    let looking = tokio::spawn(async move { jobs::look(&pool, &posting).await.map(|_| ()) });
    until_waits_for(&batches.money, NEW_ENTRY).await;
    batches
        .money
        .execute("UPDATE scheduled_job_run SET lease_id = gen_random_uuid() WHERE ended_at IS NULL")
        .await;

    holder.rollback().await.unwrap();
    looking.await.unwrap().unwrap();

    assert_eq!(batches.confirmed().await, 0);
    assert_eq!(granted.states().await[0][2], 0);
    batches
        .money
        .execute(
            "UPDATE scheduled_job_run SET leased_until = clock_timestamp() WHERE ended_at IS NULL",
        )
        .await;
    batches.post_the_payments().await;
    assert_eq!(batches.confirmed().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_that_look_at_once_confirm_every_payout_once() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("MOVEMENT", 71).await;
    granted.told("RETURN", 71).await;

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

    assert_eq!(
        (batches.confirmed().await, batches.returned().await),
        (3, 3)
    );
    assert_eq!(
        batches
            .total("SELECT count(*) FROM ledger_command WHERE scope = 'PAYOUT_CONFIRMATION'")
            .await,
        3
    );
    assert_eq!(
        batches
            .total("SELECT sum(done)::bigint FROM scheduled_job_run")
            .await,
        9
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_that_differs_stops_its_batch_there_and_no_other_batch() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let (_, other) = batches.granted_batch(&new_member(), &[PRICE]).await;
    granted.told("MOVEMENT", 71).await;
    assert_eq!(batches.tell(&other, "MOVEMENT", 72).await, StatusCode::OK);
    let second = granted.in_order()[1].clone();
    batches
        .money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at)
             VALUES ('confirmed:payout:{second}', now())"
        ))
        .await;

    assert!(batches.look(pace(1)).await);

    assert_eq!(batches.last_run().await.0, "DONE");
    let work = granted.work().await;
    assert_eq!(work[0]["state"], "STOPPED", "{work:?}");
    assert_eq!(work[0]["payments"], 1);
    assert_eq!(work[0]["stoppedBecause"], "PAYMENT_DIFFERS");
    assert_eq!(work[0]["stoppedAtPayment"], second);
    assert!(work[0]["stoppedAt"].is_string());
    granted
        .is_held("PAYOUTS_DO_NOT_MATCH", json!(["MOVEMENT", "71"]))
        .await;
    assert_eq!(batches.read(&other).await["work"][0]["state"], "DONE");
    assert_eq!(batches.confirmed().await, 3);
    assert!(!batches.look(pace(1)).await);

    granted.told("RETURN", 71).await;
    assert_eq!(granted.moved().await, -PRICE);
    assert!(!batches.look(pace(1)).await);
    assert_eq!(
        granted.states().await[1],
        json!(["REVERSAL", "WAITING", 0, 0])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_lost_a_payment_never_counts_as_done() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let lost = granted.in_order()[2].clone();
    batches
        .money
        .execute(&format!(
            "DELETE FROM payout_batch_item WHERE payment_id = {lost}"
        ))
        .await;
    granted.told("MOVEMENT", 71).await;

    batches.post_the_payments().await;

    let work = granted.work().await;
    assert_eq!(work[0]["state"], "STOPPED", "{work:?}");
    assert_eq!(work[0]["stoppedBecause"], "TOTAL_DIFFERS");
    assert_eq!(work[0]["stoppedAtPayment"], json!(null));
    granted
        .is_held("PAYOUTS_DO_NOT_MATCH", json!(["MOVEMENT", "71"]))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_already_posted_is_passed_only_when_its_entry_and_its_command_are_exact() {
    for spoil in [
        "",
        "DELETE FROM ledger_command WHERE scope = 'PAYOUT_CONFIRMATION' AND business_id = '{id}'",
        "UPDATE ledger_command SET caller = 'another' WHERE business_id = '{id}'
           AND scope = 'PAYOUT_CONFIRMATION'",
        "UPDATE payout_batch_item SET released_at = now() WHERE payment_id = {id}",
        "UPDATE payout_obligation SET control_revision = 1000000 WHERE payment_id = {id}",
    ] {
        let granted = Granted::start().await;
        let batches = &granted.batches;
        granted.told("MOVEMENT", 71).await;
        batches.post_the_payments().await;
        let second = granted.in_order()[1].clone();
        batches
            .money
            .execute(&format!(
                "UPDATE payout_batch_work SET done_at = NULL, through_payment_id = 0, payments = 0,
                   amount = 0;
                 {}",
                spoil.replace("{id}", &second)
            ))
            .await;

        batches.post_the_payments().await;

        let work = granted.work().await;
        assert_eq!(batches.confirmed().await, 3);
        if spoil.is_empty() {
            assert_eq!(work[0]["state"], "DONE", "{work:?}");
        } else {
            assert_eq!(work[0]["stoppedAtPayment"], second, "{spoil}: {work:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_batch_waits_until_every_payout_of_a_refused_one_is_released() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("REFUSAL", 71).await;
    batches.a_day_passes().await;
    let waits = async || {
        let next = batches.make(&granted.merchant, ACCOUNT).await;
        assert_eq!(next["decision"], "WAITS", "{next}");
        assert_eq!(next["reason"], "LAST_BATCH_UNFINISHED");
        assert_eq!(next["waitsFor"], granted.batch["batchId"], "{next}");
        next
    };
    let first = waits().await;
    granted.stops_before("RELEASE", 1).await;
    let second = waits().await;
    assert_eq!(first["since"], second["since"]);
    assert_eq!((first["amount"].clone(), second["amount"].clone()), {
        let released = batches.items(&granted.batch).await[0].1;
        (json!(0), json!(released))
    });

    batches.post_the_payments().await;

    assert_eq!(granted.states().await, [json!(["RELEASE", "DONE", 3, ALL])]);
    let next = batches.made(&granted.merchant).await;
    assert_eq!(names(batches.items(&next).await), granted.in_order());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_already_made_gets_no_grant_until_the_return_of_the_last_one_is_posted() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("MOVEMENT", 71).await;
    batches.post_the_payments().await;
    batches.recorded(&granted.merchant, PRICE).await;
    batches.a_day_passes().await;
    let next = batches.made(&granted.merchant).await;
    granted.told("RETURN", 71).await;

    assert_eq!(batches.dispatch(&next).await.0, StatusCode::CONFLICT);
    let read = batches.read(&next).await;
    assert_eq!(read["waitsFor"], granted.batch["batchId"], "{read}");

    batches.post_the_payments().await;

    assert_eq!(batches.read(&next).await["waitsFor"], json!(null));
    batches.granted(&next).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_batch_ends_before_a_large_one_that_was_there_first() {
    let batches = Batches::with_limits(1_000 * PRICE, 1_000 * PRICE, 1_000 * PRICE).await;
    let (_, large) = batches.granted_batch(&new_member(), &[PRICE; 6]).await;
    let (_, small) = batches.granted_batch(&new_member(), &[PRICE; 2]).await;
    for (batch, number) in [(&large, 71), (&small, 72)] {
        assert_eq!(
            batches.tell(batch, "MOVEMENT", number).await,
            StatusCode::OK
        );
    }

    assert!(batches.look(pace(1)).await);

    assert_eq!(batches.last_run().await, ("DONE".into(), 8, None));
    let order: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT batch_id FROM payout_batch_work ORDER BY done_at")
            .fetch_all(batches.money.database.pool())
            .await
            .unwrap();
    assert_eq!(order[0].to_string(), small["batchId"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_fails_keeps_no_other_batch_waiting() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    let (_, other) = batches.granted_batch(&new_member(), &[PRICE; 2]).await;
    granted.told("MOVEMENT", 71).await;
    assert_eq!(batches.tell(&other, "MOVEMENT", 72).await, StatusCode::OK);
    let id = granted.in_order()[0].clone();
    let holder = batches.keeps_entry(&format!("confirmed:payout:{id}")).await;

    assert!(batches.look(pace(1)).await);

    holder.rollback().await.unwrap();
    assert_eq!(batches.last_run().await.0, "FAILED");
    assert_eq!(batches.read(&other).await["work"][0]["state"], "DONE");
    assert_eq!(granted.states().await[0][1], "WAITING");
    assert_eq!(
        granted.batches.read(&granted.batch).await["held"],
        json!(null)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_batch_books_its_movement_and_its_return_and_stays_held() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("HOLD", 0).await;
    granted.told("MOVEMENT", 71).await;
    granted
        .is_held("TOLD_BY_BANKING", json!(["HOLD", null]))
        .await;
    assert_eq!(granted.moved().await, -ALL);
    batches.post_the_payments().await;
    assert_eq!(batches.confirmed().await, 3);

    granted.told("RETURN", 71).await;
    batches.post_the_payments().await;

    assert_eq!(batches.returned().await, 3);
    granted
        .is_held("TOLD_BY_BANKING", json!(["HOLD", null]))
        .await;
    let read = batches.read(&granted.batch).await;
    assert_eq!(read["state"], "MOVED");
    assert_eq!(read["returnNumber"], "1071");
    granted.balances().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timer_starts_no_run_without_work_and_staff_get_one_of_no_payment() {
    let batches = Batches::start().await;
    assert!(!batches.look(pace(1)).await);
    assert_eq!(batches.runs().await, 0);
    let (status, job) = batches.job("").await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["states"], json!(["IDLE"]), "{job}");

    let (status, asked) = batches
        .job_asked(
            "run-now",
            json!({"requestKey": "run-1", "reasonCode": "OTHER", "reason": "to see it run"}),
        )
        .await;
    assert!(status.is_success(), "{status} {asked}");
    assert!(batches.look(pace(1)).await);

    assert_eq!(batches.last_run().await, ("DONE".into(), 0, None));
    assert_eq!(batches.runs().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payments_are_due_by_the_clock_the_job_reads() {
    let batches = Batches::with_limits(ALL, ALL, ALL).await;
    let yesterday = batches.today().await.previous_day().unwrap();
    batches
        .clock
        .shows(yesterday, time::macros::time!(12:00))
        .await;
    let (_, moved) = batches.granted_batch(&new_member(), &[PRICE; 3]).await;

    assert_eq!(batches.tell(&moved, "MOVEMENT", 71).await, StatusCode::OK);
    batches.post_the_payments().await;

    assert_eq!(batches.confirmed().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_job_posts_nothing_stops_its_open_run_and_goes_on_once_resumed() {
    let granted = Granted::start().await;
    let batches = &granted.batches;
    granted.told("MOVEMENT", 71).await;
    let posting = batches.posting(pace(1));
    let mut connection = batches.money.database.pool().acquire().await.unwrap();
    let begun = jobs::Begun {
        by: jobs::StartedBy::Timer,
        at: sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(batches.money.database.pool())
            .await
            .unwrap(),
    };
    assert!(posting.begin(&mut connection, begun).await.unwrap());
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

    batches.look(pace(1)).await;
    assert_eq!(batches.last_run().await, ("STOPPED".into(), 0, None));
    assert!(!batches.look(pace(1)).await);
    assert_eq!(batches.confirmed().await, 0);

    let (status, asked) = batches
        .job_asked(
            "resume",
            json!({"requestKey": "resume-1", "reasonCode": "OTHER", "reason": "the bank answered"}),
        )
        .await;
    assert!(status.is_success(), "{status} {asked}");
    batches.post_the_payments().await;
    assert_eq!(batches.confirmed().await, 3);
}
