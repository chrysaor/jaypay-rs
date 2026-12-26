mod support;

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use jaypay_common::{
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    staff::StaffReason,
};
use jaypay_top_up_review::Resolution;
use outlast::{
    deadline::Outcome as Woken,
    saga::{Delivery, Saga, deliver},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{
    Postgres,
    ledger::{Gate, MoneyLedger},
    serve,
};
use uuid::Uuid;
use wallet_service::{
    NAME, Settings,
    adapter::{
        banking::{BankingService, ChargeAnswer, ChargeInquiry, RefundAnswer},
        ledger::{Held, LedgerAnswer, LedgerStep, TOP_UPS_ASKED_AT_ONCE},
        money::MoneyService,
        reviews::{Acted, Refused, Reviews},
        top_up::{Begun, Stage, TopUp, TopUpMessage, TopUpOrder, TopUpTiming},
        top_up_reads::{READ_BY_THE_LAP, READ_DUE, own_among, read_due, read_these},
    },
    domain::top_up_check::{Finding, Look, Mark, Progress, Standing, Verdict, judge},
};

const AMOUNT: i64 = 7_000;
const MEMBER: &str = "7";
const TIMING: TopUpTiming = TopUpTiming {
    deadline: Duration::from_secs(60),
    rollback_retry_after: Duration::from_secs(30),
    rollback_attempts: 1,
    ask_after: Duration::from_secs(300),
    asks: 1,
};

#[derive(Clone, Default)]
struct Bank {
    refund: Arc<std::sync::Mutex<Option<&'static str>>>,
    refunds: Gate,
}

impl Bank {
    fn answers_a_refund(&self, outcome: &'static str) {
        *self.refund.lock().unwrap() = Some(outcome);
    }
}

async fn rollback(State(bank): State<Bank>, Json(sent): Json<Value>) -> Response {
    bank.refunds.pass().await;
    let outcome = *bank.refund.lock().unwrap();
    match outcome {
        Some(outcome) => Json(json!({
            "rechargeRequestId": sent["rechargeRequestId"],
            "outcome": outcome,
        }))
        .into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn inquire(Json(sent): Json<Value>) -> Json<Value> {
    Json(json!({
        "requestId": sent["requestId"],
        "outcome": "REFUSED_BUT_MOVED",
        "moneyAmount": AMOUNT,
    }))
}

struct Stack {
    _postgres: Postgres,
    pool: PgPool,
    money: MoneyLedger,
    bank: Bank,
    settings: Settings,
    reviews: Arc<Reviews>,
}

async fn migrated(postgres: &Postgres) -> PgPool {
    let database = postgres.database(&Metrics::default()).await;
    database
        .migrate(wallet_service::migrations())
        .await
        .unwrap();
    database.pool().clone()
}

impl Stack {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let pool = migrated(&postgres).await;
        let money = MoneyLedger::start(&postgres).await;
        let bank = Bank::default();
        let banking = serve(
            Router::new()
                .route("/banking/firmbanking/recharge/rollback", post(rollback))
                .route("/banking/firmbanking/inquire", post(inquire))
                .with_state(bank.clone()),
        )
        .await;
        let settings = Settings {
            membership: Url::parse("http://127.0.0.1:9").unwrap(),
            banking: Url::parse(&banking).unwrap(),
            money: Url::parse(&money.url).unwrap(),
            request_timeout: REQUEST_TIMEOUT,
            timing: TIMING,
            deadline_attempts: 10,
            approval: jaypay_common::approval::Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(3600),
            ledger_pass: wallet_service::adapter::ledger_pass::PassTiming::default(),
            jobs_run: jaypay_common::jobs::Placement::Here,
        };
        let client = HttpClient::new(NAME, Metrics::default(), REQUEST_TIMEOUT).unwrap();
        let reviews = Arc::new(Reviews::new(
            pool.clone(),
            money.ledger.clone(),
            BankingService::new(client.clone(), settings.banking.clone()),
            MoneyService::new(client, settings.money.clone()),
        ));
        Self {
            _postgres: postgres,
            pool,
            money,
            bank,
            settings,
            reviews,
        }
    }

    async fn look(&self, id: &str) -> Look {
        look(&self.pool, id).await
    }

    async fn mark(&self, id: &str) -> Mark {
        match self.look(id).await {
            Look::Read(seen) => seen.mark,
            Look::Unreadable(why) => panic!("{why}"),
        }
    }

    async fn standing(&self, id: &str) -> Standing {
        match self.look(id).await {
            Look::Read(seen) => seen.top_up.standing,
            Look::Unreadable(why) => panic!("{why}"),
        }
    }

    async fn judged(&self, id: &str) -> Verdict {
        let first = self.look(id).await;
        let kept = self.kept(id).await;
        judge(&first, &kept, Some(&self.look(id).await))
    }

    async fn kept(&self, id: &str) -> wallet_service::domain::top_up_check::Records {
        self.money
            .ledger
            .records(&[id.to_owned()])
            .await
            .unwrap()
            .top_ups
            .remove(id)
            .unwrap()
    }

    async fn agrees(&self, id: &str, when: &str) {
        let verdict = self.judged(id).await;
        assert!(matches!(verdict, Verdict::Agrees(_)), "{when}: {verdict:?}");
    }

    async fn moves(&self, id: &str, message: TopUpMessage) {
        let before = self.mark(id).await;
        let mut transaction = self.pool.begin().await.unwrap();
        let delivered = deliver(
            &mut transaction,
            &TopUp::new(TIMING),
            Uuid::new_v4(),
            &message,
        )
        .await
        .unwrap();
        transaction.commit().await.unwrap();
        assert_ne!(delivered, Delivery::Started);
        assert_ne!(self.mark(id).await, before, "{message:?}");
        self.agrees(id, &format!("after {message:?}")).await;
    }

    async fn waits_too_long(&self, id: &str) {
        let before = self.mark(id).await;
        sqlx::query("UPDATE outlast_deadline SET due_at = now() - interval '1 second'")
            .execute(&self.pool)
            .await
            .unwrap();
        let woken = wallet_service::top_up_deadlines(self.pool.clone(), &self.settings)
            .run_once()
            .await
            .unwrap();
        assert!(matches!(woken, Some(Woken::Completed(_))), "{woken:?}");
        assert_ne!(self.mark(id).await, before);
        self.agrees(id, "after its deadline").await;
    }

    async fn carries(&self, id: &str, step: LedgerStep) {
        let before = self.look(id).await;
        self.money.faults.lose_the_next_answer();
        let lost = self.money.ledger.carry(step, id, MEMBER, AMOUNT).await;
        assert!(lost.is_err(), "{lost:?}");
        assert_eq!(self.look(id).await, before, "{step:?} moved wallet-service");
        self.agrees(id, &format!("after the answer of {step:?} was lost"))
            .await;
        self.moves(
            id,
            TopUpMessage::LedgerAnswered {
                request_id: id.to_owned(),
                step,
                answer: LedgerAnswer::Carried,
            },
        )
        .await;
    }

    async fn started(&self) -> String {
        let id = Uuid::new_v4().to_string();
        let mut transaction = self.pool.begin().await.unwrap();
        let begun = TopUp::new(TIMING)
            .start(
                &mut transaction,
                TopUpOrder::new(&id, MEMBER, AMOUNT, "bank", "110"),
            )
            .await
            .unwrap();
        transaction.commit().await.unwrap();
        assert_eq!(begun, Begun::Started);
        self.agrees(&id, "just started").await;
        id
    }

    async fn charging(&self) -> String {
        let id = self.started().await;
        for message in [
            TopUpMessage::MembershipChecked {
                request_id: id.clone(),
                valid: true,
            },
            TopUpMessage::AccountChecked {
                request_id: id.clone(),
                valid: true,
            },
        ] {
            self.moves(&id, message).await;
        }
        let answer = self.money.ledger.claim(&id, MEMBER, AMOUNT).await.unwrap();
        assert_eq!(answer, LedgerAnswer::Carried);
        self.agrees(&id, "after the ledger claimed the id").await;
        self.moves(
            &id,
            TopUpMessage::Claimed {
                request_id: id.clone(),
                answer,
            },
        )
        .await;
        id
    }

    async fn charged(&self, answer: ChargeAnswer) -> String {
        let id = self.charging().await;
        self.moves(
            &id,
            TopUpMessage::Charged {
                request_id: id.clone(),
                answer,
            },
        )
        .await;
        id
    }

    async fn rolling_back(&self) -> String {
        let id = self.charging().await;
        self.waits_too_long(&id).await;
        self.moves(
            &id,
            TopUpMessage::ChargeInquired {
                request_id: id.clone(),
                answer: ChargeInquiry::NotSettled,
            },
        )
        .await;
        self.carries(&id, LedgerStep::Void).await;
        assert_eq!(self.standing(&id).await, Standing::RollingBack);
        id
    }

    async fn asking(&self) -> String {
        let id = self.rolling_back().await;
        self.waits_too_long(&id).await;
        self.carries(&id, LedgerStep::Hold(Held::RefundUnconfirmed))
            .await;
        assert_eq!(self.standing(&id).await, Standing::HeldForARefund);
        id
    }

    async fn refunded(&self, id: &str, answer: RefundAnswer) {
        self.moves(
            id,
            TopUpMessage::RolledBack {
                request_id: id.to_owned(),
                answer,
            },
        )
        .await;
    }

    async fn in_review(&self) -> String {
        let id = self.charged(ChargeAnswer::RefusedButMoved).await;
        self.carries(&id, LedgerStep::Hold(Held::RefusedCharge))
            .await;
        assert!(matches!(self.standing(&id).await, Standing::InReview(_)));
        id
    }

    fn acting(&self, id: &str) -> tokio::task::JoinHandle<Result<Acted, Refused>> {
        let (reviews, id) = (self.reviews.clone(), id.to_owned());
        tokio::spawn(async move { reviews.ask_again(&id, &by_a_person()).await })
    }

    async fn the_lease_is_over(&self, id: &str) {
        let over = sqlx::query(
            "UPDATE top_up_review_pending SET leased_until = now() - interval '1 second' WHERE request_id = $1",
        )
        .bind(id)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(over.rows_affected(), 1);
    }

    async fn observed(&self, id: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM top_up_review_action WHERE request_id = $1 AND observed IS NOT NULL",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn by_a_person() -> StaffReason {
    StaffReason {
        code: "SYSTEM_FAULT",
        note: "The statement of the bank".to_owned(),
        reference: None,
        staff: "operator-kim".to_owned(),
    }
}

async fn look(pool: &PgPool, id: &str) -> Look {
    read_these(pool, &[id.to_owned()])
        .await
        .unwrap()
        .remove(id)
        .unwrap()
}

#[tokio::test]
async fn every_way_of_a_top_up_agrees_with_the_ledger_at_each_step_and_each_step_leaves_a_mark() {
    let stack = Stack::start().await;
    let refund = Held::RefundUnconfirmed;

    let id = stack.charged(ChargeAnswer::Succeeded).await;
    stack.carries(&id, LedgerStep::Credit).await;
    assert_eq!(stack.standing(&id).await, Standing::Credited);

    let id = stack.charged(ChargeAnswer::Refused).await;
    stack.carries(&id, LedgerStep::Void).await;
    assert_eq!(stack.standing(&id).await, Standing::Failed);

    let id = stack.rolling_back().await;
    stack.refunded(&id, RefundAnswer::Finished).await;
    assert_eq!(stack.standing(&id).await, Standing::RolledBack);

    let id = stack.rolling_back().await;
    stack.refunded(&id, RefundAnswer::Refused).await;
    stack.carries(&id, LedgerStep::Hold(refund)).await;
    assert!(matches!(stack.standing(&id).await, Standing::InReview(_)));

    let id = stack.asking().await;
    stack.waits_too_long(&id).await;
    stack.refunded(&id, RefundAnswer::Finished).await;
    stack.carries(&id, LedgerStep::Release(refund)).await;
    assert_eq!(stack.standing(&id).await, Standing::RolledBack);

    let id = stack.asking().await;
    stack.refunded(&id, RefundAnswer::Refused).await;
    stack.carries(&id, LedgerStep::Hold(refund)).await;

    let id = stack.asking().await;
    stack.waits_too_long(&id).await;
    stack.waits_too_long(&id).await;
    stack.carries(&id, LedgerStep::Hold(refund)).await;
    assert!(matches!(stack.standing(&id).await, Standing::InReview(_)));
}

#[tokio::test]
async fn an_action_of_a_review_leaves_a_mark_when_it_begins_and_when_it_ends_and_none_when_it_looks()
 {
    let stack = Stack::start().await;
    let id = stack.in_review().await;
    let waiting = stack.mark(&id).await;
    assert_eq!(waiting.lease, None);

    stack.bank.answers_a_refund("FINISHED");
    stack.bank.refunds.hold_the_next();
    stack.money.faults.steps.hold_the_next();
    let acting = stack.acting(&id);
    stack.bank.refunds.reached().await;
    let begun = stack.mark(&id).await;
    assert_eq!(begun.version, waiting.version);
    assert!(begun.lease.is_some());
    assert!(matches!(
        stack.standing(&id).await,
        Standing::Settling(_, Resolution::Refunded)
    ));
    stack.agrees(&id, "an action began").await;
    let seen = stack.observed(&id).await;

    stack.bank.refunds.let_through();
    stack.money.faults.steps.reached().await;
    assert_eq!(stack.observed(&id).await, seen + 1);
    assert_eq!(stack.mark(&id).await, begun, "an observation is no move");

    stack.money.faults.steps.let_through();
    acting.await.unwrap().unwrap();
    let ended = stack.mark(&id).await;
    assert_eq!((ended.version, ended.lease), (waiting.version + 1, None));
    assert_eq!(stack.standing(&id).await, Standing::RefundedAfterReview);
    stack.agrees(&id, "a person refunded it").await;

    let id = stack.in_review().await;
    let waiting = stack.mark(&id).await;
    stack.bank.answers_a_refund("UNCONFIRMED");
    stack.reviews.ask_again(&id, &by_a_person()).await.unwrap();
    let asked = stack.mark(&id).await;
    assert_eq!((asked.version, asked.lease), (waiting.version + 1, None));
    stack.agrees(&id, "it stays in review").await;

    let id = stack.in_review().await;
    let waiting = stack.mark(&id).await;
    stack
        .reviews
        .resolve(&id, Resolution::Charged, &by_a_person(), None)
        .await
        .unwrap();
    assert_eq!(stack.mark(&id).await.version, waiting.version + 1);
    assert_eq!(stack.standing(&id).await, Standing::CreditedAfterReview);
    stack.agrees(&id, "a person credited it").await;
}

#[tokio::test]
async fn a_release_kept_after_the_ledger_was_asked_and_then_given_up_is_found_by_the_next_look() {
    let stack = Stack::start().await;
    let id = stack.in_review().await;
    stack.bank.answers_a_refund("FINISHED");

    let first = stack.look(&id).await;
    stack.money.faults.steps.hold_the_next();
    let acting = stack.acting(&id);
    stack.money.faults.steps.reached().await;
    let kept = stack.kept(&id).await;
    stack.money.faults.lose_the_next_answer();
    stack.money.faults.steps.let_through();
    assert!(matches!(
        acting.await.unwrap(),
        Err(Refused::RefundNotReleased(_))
    ));
    assert_ne!(stack.look(&id).await, first, "the action is not finished");

    stack.the_lease_is_over(&id).await;
    stack.money.faults.refuse_the_next_step();
    assert!(matches!(
        stack.acting(&id).await.unwrap(),
        Err(Refused::RefundNotReleased(_))
    ));
    let second = stack.look(&id).await;

    assert_eq!(second, first, "the action given up leaves no mark");
    assert_eq!(
        judge(&first, &kept, Some(&second)),
        Verdict::Agrees(Progress::Settled)
    );
    let Verdict::Differs(found) = stack.judged(&id).await else {
        panic!("the release the ledger kept was not found");
    };
    assert_eq!(found.finding, Finding::Unexpected);
}

fn stage_of(stage: &Stage, id: &str) -> Value {
    json!({"order": TopUpOrder::new(id, MEMBER, AMOUNT, "bank", "110"), "stage": stage})
}

async fn history(pool: &PgPool, id: &str, copied: Option<&str>) {
    sqlx::query(
        "INSERT INTO top_up (request_id, membership_id, amount, copied_status) VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(MEMBER)
    .bind(AMOUNT)
    .bind(copied)
    .execute(pool)
    .await
    .unwrap();
}

async fn top_up(pool: &PgPool, id: &str, stage: &Stage) {
    history(pool, id, None).await;
    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version) VALUES ($1, $2, $3, 4)")
        .bind(TopUp::KIND)
        .bind(id)
        .bind(stage_of(stage, id))
        .execute(pool)
        .await
        .unwrap();
}

async fn listed(pool: &PgPool, ids: &[String]) {
    sqlx::query("INSERT INTO top_up_ledger_to_compare (request_id) SELECT unnest($1::text[])")
        .bind(ids)
        .execute(pool)
        .await
        .unwrap();
}

async fn found(pool: &PgPool, ids: &[String], kind: &str, cleared: bool) {
    sqlx::query(
        "WITH pass AS (INSERT INTO top_up_ledger_pass (phase, walk_verified, findings, result, ended_at) \
             VALUES ('ENDED', true, 0, 'PASS', now()) RETURNING pass_id) \
         INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id, cleared_pass_id, cleared_at) \
         SELECT unnest($1::text[]), $2, pass_id, pass_id, \
             CASE WHEN $3 THEN pass_id END, CASE WHEN $3 THEN now() END FROM pass",
    )
    .bind(ids)
    .bind(kind)
    .bind(cleared)
    .execute(pool)
    .await
    .unwrap();
}

async fn read_whole(pool: &PgPool, until: &str, size: usize) -> Vec<(String, bool)> {
    let mut read: Vec<(String, bool)> = Vec::new();
    loop {
        let after = read.last().map(|(id, _)| id.clone());
        let page = read_due(pool, after.as_deref(), until, size).await.unwrap();
        assert!(page.len() <= size);
        if page.is_empty() {
            return read;
        }
        read.extend(page.into_iter().map(|(id, look)| {
            assert!(
                look.iter()
                    .all(|look| matches!(look, Look::Read(seen) if seen.top_up.request_id == id))
            );
            (id, look.is_some())
        }));
    }
}

#[tokio::test]
async fn the_top_ups_listed_or_under_an_open_finding_are_read_in_order_and_whole_up_to_the_last_one_named()
 {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    for number in 0..23 {
        let id = Uuid::new_v4().to_string();
        if number % 4 == 0 {
            history(pool, &id, Some("SUCCEEDED")).await;
        } else {
            top_up(pool, &id, &Stage::Recharged).await;
        }
    }
    let own: Vec<String> = sqlx::query_scalar(
        "SELECT request_id FROM top_up WHERE copied_status IS NULL ORDER BY request_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(own.len(), 17);
    let copied: Vec<String> =
        sqlx::query_scalar("SELECT request_id FROM top_up WHERE copied_status IS NOT NULL")
            .fetch_all(pool)
            .await
            .unwrap();
    let gone = Uuid::new_v4().to_string();

    listed(pool, &own[..8]).await;
    listed(pool, &copied[..1]).await;
    found(pool, &own[6..11], "MISSING", false).await;
    found(pool, &own[6..7], "NOT_COMPARED", false).await;
    found(pool, std::slice::from_ref(&gone), "MISSING", false).await;
    found(pool, &own[11..13], "ENTRY_WITHOUT_A_TOP_UP", false).await;
    found(pool, &own[13..15], "MISMATCH", true).await;
    let mut due: Vec<(String, bool)> = own[..11].iter().map(|id| (id.clone(), true)).collect();
    due.push((gone, false));
    due.push((copied[0].clone(), false));
    due.sort();
    let last = &due[due.len() - 1].0;

    for size in [1, 3, 13, TOP_UPS_ASKED_AT_ONCE] {
        assert_eq!(read_whole(pool, last, size).await, due, "{size}");
        assert_eq!(read_whole(pool, &due[8].0, size).await, due[..9], "{size}");
    }
    let these = read_these(pool, &own[3..6]).await.unwrap();
    assert!(these.keys().eq(&own[3..6]));
    let read = read_due(pool, Some(&own[2]), &own[5], 5).await.unwrap();
    assert!(
        read.into_iter()
            .filter_map(|(id, look)| Some((id, look?)))
            .eq(these)
    );
}

#[tokio::test]
async fn a_top_up_that_cannot_be_read_spoils_no_other() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    for id in ["r-1", "r-2", "r-4", "r-5", "r-6"] {
        top_up(pool, id, &Stage::Recharged).await;
    }
    history(pool, "r-3", None).await;
    for change in [
        "UPDATE outlast_saga SET state = '{\"stage\": \"Lost\"}' WHERE id = 'r-2'",
        "UPDATE top_up SET amount = amount + 1 WHERE request_id = 'r-5'",
        "INSERT INTO top_up_review_action (request_id, action, outcome, staff, reason_code, reason) \
         VALUES ('r-6', 'RESOLVE', 'REFUNDED', 'kim', 'OTHER', 'seen at the bank')",
    ] {
        sqlx::query(change).execute(pool).await.unwrap();
    }

    listed(
        pool,
        &["r-1", "r-2", "r-3", "r-4", "r-5", "r-6"].map(str::to_owned),
    )
    .await;
    let read: Vec<(String, Look)> = read_due(pool, None, "r-6", 10)
        .await
        .unwrap()
        .into_iter()
        .map(|(id, look)| (id, look.unwrap()))
        .collect();

    assert_eq!(read.len(), 6);
    for (id, look) in &read {
        match look {
            Look::Read(seen) => {
                assert!(["r-1", "r-4"].contains(&id.as_str()), "{id}");
                assert_eq!(seen.mark.version, 4);
            }
            Look::Unreadable(why) => {
                assert!(["r-2", "r-3", "r-5", "r-6"].contains(&id.as_str()), "{id}");
                assert!(why.contains(id.as_str()), "{why}");
            }
        }
    }
}

#[tokio::test]
async fn only_top_ups_that_wallet_service_ran_are_its_own() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    top_up(pool, "own", &Stage::Recharged).await;
    history(pool, "without-a-saga", None).await;
    history(pool, "copied", Some("SUCCEEDED")).await;
    let asked = ["own", "without-a-saga", "copied", "unknown"].map(str::to_owned);

    assert_eq!(
        own_among(pool, &asked).await.unwrap(),
        BTreeSet::from(["own".to_owned(), "without-a-saga".to_owned()])
    );
    assert!(own_among(pool, &[]).await.unwrap().is_empty());
    assert!(
        !read_these(pool, &asked)
            .await
            .unwrap()
            .contains_key("copied")
    );
}

#[tokio::test]
async fn a_page_of_the_top_ups_a_pass_reads_is_read_by_its_indexes_whatever_it_is_asked_for() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    for fill in [
        "INSERT INTO top_up (request_id, membership_id, amount) \
         SELECT gen_random_uuid()::text, '7', 7000 FROM generate_series(1, 20000)",
        "INSERT INTO outlast_saga (kind, id, state, version) \
         SELECT 'top-up', request_id, '{}', 1 FROM top_up",
        "INSERT INTO top_up_review_action (request_id, action, outcome, staff, reason_code, reason) \
         SELECT request_id, 'RESOLVE', 'CHARGED', 'kim', 'OTHER', 'seen at the bank' FROM top_up",
        "INSERT INTO top_up_ledger_to_compare (request_id) SELECT request_id FROM top_up",
        "WITH pass AS (INSERT INTO top_up_ledger_pass (phase, walk_verified, findings, result, ended_at) \
             VALUES ('ENDED', true, 0, 'PASS', now()) RETURNING pass_id) \
         INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id) \
         SELECT request_id, 'MISSING', pass_id, pass_id FROM top_up, pass",
        "ANALYZE top_up, outlast_saga, top_up_review_pending, top_up_review_action, \
         top_up_ledger_to_compare, top_up_ledger_finding",
    ] {
        sqlx::raw_sql(fill).execute(pool).await.unwrap();
    }

    let plan: Vec<String> = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "EXPLAIN (GENERIC_PLAN) {READ_DUE}"
    )))
    .fetch_all(pool)
    .await
    .unwrap()
    .iter()
    .map(|row| sqlx::Row::get(row, 0))
    .collect();
    let plan = plan.join("\n");

    assert_eq!(
        plan.matches("Index Cond: ((request_id > $2) AND (request_id <= $3))")
            .count(),
        2,
        "{plan}"
    );
    for table in [
        "top_up",
        "outlast_saga",
        "top_up_review_action",
        "top_up_ledger_to_compare",
        "top_up_ledger_finding",
    ] {
        assert!(!plan.contains(&format!("Seq Scan on {table} ")), "{plan}");
    }
}

#[tokio::test]
async fn a_page_of_the_old_top_ups_a_lap_reads_is_read_by_its_indexes_beside_many_listed_ones() {
    let postgres = Postgres::start().await;
    let pool = &migrated(&postgres).await;
    for fill in [
        "INSERT INTO top_up (request_id, membership_id, amount) \
         SELECT gen_random_uuid()::text, '7', 7000 FROM generate_series(1, 20000)",
        "INSERT INTO outlast_saga (kind, id, state, version) \
         SELECT 'top-up', request_id, '{}', 1 FROM top_up",
        "INSERT INTO top_up_review_action (request_id, action, outcome, staff, reason_code, reason) \
         SELECT request_id, 'RESOLVE', 'CHARGED', 'kim', 'OTHER', 'seen at the bank' FROM top_up",
        "INSERT INTO top_up_ledger_to_compare (request_id) SELECT request_id FROM top_up WHERE request_id < '8'",
        "WITH lap AS (INSERT INTO top_up_ledger_lap (top_ups_until) SELECT max(request_id) FROM top_up RETURNING lap_id) \
         INSERT INTO top_up_ledger_pass (phase, lap_id, lap_read_since) SELECT 'LOOKING_AGAIN', lap_id, now() FROM lap",
        "ANALYZE top_up, outlast_saga, top_up_review_pending, top_up_review_action, \
         top_up_ledger_to_compare, top_up_ledger_pass, top_up_ledger_lap",
    ] {
        sqlx::raw_sql(fill).execute(pool).await.unwrap();
    }

    let plan: Vec<String> = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "EXPLAIN (GENERIC_PLAN) {READ_BY_THE_LAP}"
    )))
    .fetch_all(pool)
    .await
    .unwrap()
    .iter()
    .map(|row| sqlx::Row::get(row, 0))
    .collect();
    let plan = plan.join("\n");

    assert!(
        plan.contains(
            "Index Cond: ((request_id > lap.top_ups_read_to) AND (request_id <= lap.top_ups_until))"
        ),
        "{plan}"
    );
    for table in [
        "top_up",
        "outlast_saga",
        "top_up_review_action",
        "top_up_ledger_to_compare",
    ] {
        assert!(!plan.contains(&format!("Seq Scan on {table} ")), "{plan}");
    }
}
