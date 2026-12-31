mod support;

use std::{sync::Arc, time::Duration};

use banking_service::NAME;
use banking_service::{
    adapter::{bank::PretendBank, old_payout_sender, web},
    application::TransferFailed,
    domain::{BankTransfer, OLD_PAYOUT_REQUEST_PREFIX, StaffReason, TransferStatus},
    failpoints::{FailPointRegistry, TRANSFER_AFTER_BANK, TRANSFER_BEFORE_BANK},
};
use jaypay_common::{
    database::Database,
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use reqwest::StatusCode;
use support::{
    Banking, Members, Postgres, TEST_TIMEOUT,
    backup::{Backup, Bank},
    company_sends, generated,
    identity::{PAYMENT, REMITTANCE, proven, subject},
    new_request_id,
};
use tokio::{task::JoinHandle, time::sleep};

const SHORT_OF_A_LOCK_WAIT: Duration = Duration::from_millis(400);
const INQUIRE: &str = "/banking/firmbanking/inquire";
const BOOKED: &str = "SELECT count(*) FILTER (WHERE money_moved)::text || ' of ' || count(*)::text \
     FROM pretend_bank_received_transfer WHERE request_id = $1";
const KEPT: &str = "SELECT status || ' ' || (sending_until IS NOT NULL)::text \
                    FROM bank_transfer WHERE request_id = $1";
const REFUSED: &str = "SELECT refused::text || ' ' || coalesce(last_refused_request_id, '') \
                       FROM old_payout_sender_closure";
const CLOSURES: &str = "SELECT count(*)::text FROM old_payout_sender_closure";

fn old_payout() -> String {
    format!("{OLD_PAYOUT_REQUEST_PREFIX}{}", generated(12))
}

fn to(request_id: &str) -> BankTransfer {
    company_sends(request_id, "KB bank", "561", 3000)
}

fn staff() -> StaffReason {
    StaffReason {
        code: "CUTOVER".to_owned(),
        note: "The payouts leave in batches from now on".to_owned(),
        reference: Some(generated(12)),
        staff: "operator-kim".to_owned(),
    }
}

struct Sender {
    banking: Arc<web::Banking<PretendBank>>,
    failpoints: Arc<FailPointRegistry>,
    database: Database,
}

impl Sender {
    async fn on(postgres: &Postgres, members: &Members) -> Self {
        let database = postgres.database_that_waits_for_locks().await;
        database.migrate(postgres.migrations()).await.unwrap();
        let failpoints = Arc::<FailPointRegistry>::default();
        let banking = banking_service::banking(
            database.clone(),
            members.start().await,
            PretendBank::new(database.clone(), support::business_zone()),
            Metrics::default(),
            TEST_TIMEOUT,
        )
        .unwrap()
        .with_failpoints(failpoints.clone());
        Self {
            banking: Arc::new(banking),
            failpoints,
            database,
        }
    }

    fn sends(&self, transfer: &BankTransfer) -> JoinHandle<Result<TransferStatus, TransferFailed>> {
        let banking = self.banking.clone();
        let transfer = transfer.clone();
        tokio::spawn(async move {
            banking
                .transfer(&transfer)
                .await
                .map(|recorded| recorded.status())
        })
    }

    async fn sent(&self, transfer: &BankTransfer) -> Result<TransferStatus, TransferFailed> {
        self.sends(transfer).await.unwrap()
    }

    fn sleeps_before_the_bank(&self) {
        fail_parallel::cfg(self.failpoints.clone(), TRANSFER_BEFORE_BANK, "pause").unwrap();
    }

    fn wakes(&self) {
        fail_parallel::cfg(self.failpoints.clone(), TRANSFER_BEFORE_BANK, "off").unwrap();
    }

    async fn closes(&self) {
        old_payout_sender::close(&self.database, &staff(), "payment-service")
            .await
            .unwrap();
    }

    async fn one(&self, sql: &'static str, request_id: &str) -> Option<String> {
        sqlx::query_scalar(sql)
            .bind(request_id)
            .fetch_optional(self.database.pool())
            .await
            .unwrap()
    }

    async fn all(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar(sql)
            .fetch_all(self.database.pool())
            .await
            .unwrap()
    }

    async fn holds_the_lease_of(&self, request_id: &str) {
        for _ in 0..200 {
            if self.one(KEPT, request_id).await.as_deref() == Some("PENDING true") {
                return;
            }
            sleep(Duration::from_millis(25)).await;
        }
        panic!("no sender took the lease of {request_id}");
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.wakes();
    }
}

struct Two {
    one: Sender,
    other: Sender,
    _members: Members,
    _postgres: Postgres,
}

impl Two {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let members = Members::new();
        Self {
            one: Sender::on(&postgres, &members).await,
            other: Sender::on(&postgres, &members).await,
            _members: members,
            _postgres: postgres,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sender_that_slept_with_the_lease_books_nothing_after_the_closure() {
    let two = Two::start().await;
    let payout = to(&old_payout());
    two.one.sleeps_before_the_bank();
    let slept = two.one.sends(&payout);
    two.one.holds_the_lease_of(&payout.request_id).await;

    two.other.closes().await;
    two.one.wakes();

    assert_eq!(
        slept.await.unwrap(),
        Err(TransferFailed::OldPayoutSenderClosed)
    );
    assert_eq!(
        two.one.one(BOOKED, &payout.request_id).await.as_deref(),
        Some("0 of 0")
    );
    assert_eq!(
        two.one.one(KEPT, &payout.request_id).await.as_deref(),
        Some("PENDING false")
    );
    assert_eq!(
        two.other.sent(&payout).await,
        Err(TransferFailed::OldPayoutSenderClosed)
    );
    assert_eq!(
        two.one.one(BOOKED, &payout.request_id).await.as_deref(),
        Some("0 of 0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_booked_before_the_closure_moved_once_and_is_still_answered() {
    let two = Two::start().await;
    let payout = to(&old_payout());
    assert_eq!(two.one.sent(&payout).await, Ok(TransferStatus::Succeeded));

    two.other.closes().await;

    assert_eq!(two.other.sent(&payout).await, Ok(TransferStatus::Succeeded));
    assert_eq!(
        two.one.one(BOOKED, &payout.request_id).await.as_deref(),
        Some("1 of 1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_the_bank_moved_whose_answer_was_lost_is_not_sent_again_and_the_inquiry_settles_it()
 {
    let two = Two::start().await;
    let payout = to(&old_payout());
    fail_parallel::cfg(two.one.failpoints.clone(), TRANSFER_AFTER_BANK, "panic").unwrap();
    assert!(two.one.sends(&payout).await.is_err());
    sqlx::query("UPDATE bank_transfer SET sending_until = NULL WHERE request_id = $1")
        .bind(&payout.request_id)
        .execute(two.one.database.pool())
        .await
        .unwrap();
    assert_eq!(
        two.one.one(KEPT, &payout.request_id).await.as_deref(),
        Some("PENDING false")
    );

    two.other.closes().await;

    assert_eq!(
        two.other.sent(&payout).await,
        Err(TransferFailed::OldPayoutSenderClosed)
    );
    two.other.banking.inquire(&payout.request_id).await.unwrap();
    assert_eq!(
        two.other.one(KEPT, &payout.request_id).await.as_deref(),
        Some("SUCCEEDED false")
    );
    assert_eq!(
        two.one.one(BOOKED, &payout.request_id).await.as_deref(),
        Some("1 of 1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_booking_that_waits_for_a_closure_under_way_books_nothing() {
    let two = Two::start().await;
    let payout = to(&old_payout());
    two.one.sleeps_before_the_bank();
    let slept = two.one.sends(&payout);
    two.one.holds_the_lease_of(&payout.request_id).await;
    let mut another_closure = two.other.database.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO old_payout_sender_closure (staff, reason_code, reason, service) \
         VALUES ('operator-lee', 'CUTOVER', 'It is rolled back', 'payment-service')",
    )
    .execute(&mut *another_closure)
    .await
    .unwrap();
    let other = two.other.database.clone();
    let closing =
        tokio::spawn(
            async move { old_payout_sender::close(&other, &staff(), "payment-service").await },
        );
    sleep(SHORT_OF_A_LOCK_WAIT).await;
    assert!(!closing.is_finished());

    two.one.wakes();
    sleep(SHORT_OF_A_LOCK_WAIT).await;
    assert!(
        !slept.is_finished(),
        "the booking did not wait for the closure"
    );
    assert_eq!(
        two.one.one(BOOKED, &payout.request_id).await.as_deref(),
        Some("0 of 0")
    );
    another_closure.rollback().await.unwrap();
    closing.await.unwrap().unwrap();

    assert_eq!(
        slept.await.unwrap(),
        Err(TransferFailed::OldPayoutSenderClosed)
    );
    assert_eq!(
        two.one.one(BOOKED, &payout.request_id).await.as_deref(),
        Some("0 of 0")
    );
    assert_eq!(
        two.one.all(REFUSED).await,
        [format!("1 {}", payout.request_id)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closure_waits_for_a_booking_under_way_and_that_payout_moved_once() {
    let two = Two::start().await;
    let payout = to(&old_payout());
    let mut the_bank_is_busy = two.other.database.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO pretend_bank_received_transfer (request_id, bank_decision, money_moved) \
         VALUES ($1, 'ACCEPTED', false)",
    )
    .bind(&payout.request_id)
    .execute(&mut *the_bank_is_busy)
    .await
    .unwrap();
    let booking = two.one.sends(&payout);
    two.one.holds_the_lease_of(&payout.request_id).await;
    sleep(SHORT_OF_A_LOCK_WAIT).await;
    let other = two.other.database.clone();
    let closing =
        tokio::spawn(
            async move { old_payout_sender::close(&other, &staff(), "payment-service").await },
        );
    sleep(SHORT_OF_A_LOCK_WAIT).await;
    assert!(
        !closing.is_finished(),
        "the closure did not wait for the booking"
    );

    the_bank_is_busy.rollback().await.unwrap();

    assert_eq!(booking.await.unwrap(), Ok(TransferStatus::Succeeded));
    closing.await.unwrap().unwrap();
    assert_eq!(
        two.one.one(BOOKED, &payout.request_id).await.as_deref(),
        Some("1 of 1")
    );
    assert_eq!(
        two.other.sent(&to(&old_payout())).await,
        Err(TransferFailed::OldPayoutSenderClosed)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_closure_is_kept_when_two_instances_close() {
    let two = Two::start().await;
    let (one, other) = (two.one.database.clone(), two.other.database.clone());
    let first =
        tokio::spawn(
            async move { old_payout_sender::close(&one, &staff(), "payment-service").await },
        );
    let second =
        tokio::spawn(
            async move { old_payout_sender::close(&other, &staff(), "payment-service").await },
        );

    let (first, second) = (
        first.await.unwrap().unwrap(),
        second.await.unwrap().unwrap(),
    );

    assert_eq!(first, second);
    assert_eq!(two.one.all(CLOSURES).await, ["1"]);
}

#[tokio::test]
async fn a_new_payout_of_the_old_sender_is_refused_after_the_closure_and_leaves_no_row() {
    let banking = Banking::start().await;
    let before = old_payout();
    let (status, answer) = banking.transfer(&before, "561", "3000").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    old_payout_sender::close(&banking.database, &staff(), "payment-service")
        .await
        .unwrap();
    let after = old_payout();

    for _ in 0..2 {
        let (status, answer) = banking.transfer(&after, "561", "3000").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "OLD_PAYOUT_SENDER_CLOSED");
        assert!(answer.get("transferStatus").is_none(), "{answer}");
    }

    assert_eq!(banking.status_of(&after).await, None);
    assert_eq!(banking.bank.reached(&after), 0);
    assert_eq!(banking.rows(REFUSED).await, [format!("2 {after}")]);
    let (status, answer) = banking.transfer(&before, "561", "3000").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["transferStatus"], "SUCCEEDED");
    assert_eq!(banking.bank.sent(&before), 1);
    let (status, answer) = banking
        .post_json(INQUIRE, &format!(r#"{{"requestId": "{after}"}}"#))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "NO_TRANSFER");
}

#[tokio::test]
async fn a_remittance_a_top_up_and_any_other_transfer_pass_after_the_closure() {
    let banking = Banking::start().await;
    old_payout_sender::close(&banking.database, &staff(), "payment-service")
        .await
        .unwrap();
    let other = new_request_id();
    let remittance = format!("remittance-{}", new_request_id());

    for request_id in [&other, &remittance] {
        let (status, answer) = banking.transfer(request_id, "561", "3000").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["transferStatus"], "SUCCEEDED");
    }
    let (status, answer) = banking.charge(&new_request_id(), "561", 3000).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(banking.rows(REFUSED).await, ["0 "]);
}

const TRANSFERS: &str = "/banking/old-payout-sender/transfers";

async fn proved(banking: &Banking, request_ids: &[&str]) -> (StatusCode, serde_json::Value) {
    let asked: Vec<String> = request_ids
        .iter()
        .map(|request_id| format!("requestId={request_id}"))
        .collect();
    banking
        .get(&format!("{TRANSFERS}?{}", asked.join("&")))
        .await
}

#[tokio::test]
async fn the_transfers_of_the_old_sender_are_proved_by_the_record_and_the_bank_only_after_the_closure()
 {
    let banking = Banking::start().await;
    let (moved, refused, lost, never) = (old_payout(), old_payout(), old_payout(), old_payout());
    banking.transfer(&moved, "561", "3000").await;
    banking.bank.refuse("562");
    banking.transfer(&refused, "562", "3000").await;
    banking.bank.lose_answers("563");
    banking.transfer(&lost, "563", "3000").await;
    let all = [
        moved.as_str(),
        refused.as_str(),
        lost.as_str(),
        never.as_str(),
    ];

    let (status, open) = proved(&banking, &all).await;

    assert_eq!(status, StatusCode::OK, "{open}");
    assert_eq!(open["closed"], false);
    let of = |answer: &serde_json::Value| -> Vec<String> {
        answer["transfers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|transfer| {
                format!(
                    "{} {} {}",
                    transfer["kept"].as_str().unwrap_or("-"),
                    transfer["bank"].as_str().unwrap_or("-"),
                    transfer["proved"].as_str().unwrap()
                )
            })
            .collect()
    };
    assert_eq!(
        of(&open),
        [
            "SUCCEEDED LANDED MOVED",
            "FAILED REFUSED NOTHING",
            "PENDING LANDED NOTHING",
            "- NEVER_RECEIVED NOTHING",
        ]
    );
    assert_eq!(open["transfers"][0]["requestId"], moved);

    old_payout_sender::close(&banking.database, &staff(), "payment-service")
        .await
        .unwrap();
    let (_, closed) = proved(&banking, &all).await;

    assert_eq!(closed["closed"], true);
    assert_eq!(
        of(&closed),
        [
            "SUCCEEDED LANDED MOVED",
            "FAILED REFUSED NOT_SENT",
            "PENDING LANDED NOTHING",
            "- NEVER_RECEIVED NOT_SENT",
        ]
    );
    banking.bank.answers_inquiry(&never, None);
    let (_, silent) = proved(&banking, &[&never]).await;
    assert_eq!(of(&silent), ["- - NOTHING"]);
    assert_eq!(
        banking.answer_of_the_bank(&lost).await.unwrap(),
        "PENDING - - - - - false"
    );
    assert_eq!(banking.status_of(&never).await, None);
}

#[tokio::test]
async fn only_transfers_of_the_old_sender_are_asked_about_and_not_by_a_member() {
    let banking = Banking::start().await;
    let other = new_request_id();
    let old = old_payout();
    let many: Vec<String> = (0..101).map(|_| old_payout()).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();

    for asked in [
        vec![],
        vec![other.as_str()],
        vec![old.as_str(), "not a key"],
        many,
    ] {
        let (status, answer) = proved(&banking, &asked).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"], "INVALID_OLD_TRANSFERS_ASKED");
    }
    let (status, answer) = banking
        .get_as(&format!("{TRANSFERS}?requestId={old}"), "7")
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "OLD_TRANSFERS_NOT_FOR_A_MEMBER");
}

#[tokio::test]
async fn payment_service_reads_what_the_old_transfers_prove_with_a_proven_identity_and_no_other_service()
 {
    let postgres = Postgres::start().await;
    let members = Members::new();
    let sender = Sender::on(&postgres, &members).await;
    let (verifier, [payment, remittance]) =
        proven(NAME, [&subject(PAYMENT), &subject(REMITTANCE)]).await;
    let guarded = Guard::proven(NAME, &Metrics::default(), verifier);
    let address = support::serve(guard(
        banking_service::router(sender.banking.clone()),
        guarded,
    ))
    .await;
    let asked = |token: reqwest::header::HeaderValue| {
        reqwest::Client::new()
            .get(format!(
                "http://{address}{TRANSFERS}?requestId={}",
                old_payout()
            ))
            .header(TOKEN_HEADER, token)
            .send()
    };

    let answered = asked(payment).await.unwrap();
    assert_eq!(answered.status(), StatusCode::OK);
    let answer: serde_json::Value = answered.json().await.unwrap();
    assert_eq!(answer["closed"], false, "{answer}");
    assert_eq!(
        asked(remittance).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}

const CLOSURE: &str = "/banking/old-payout-sender/closure";
const KEPT_CLOSURE: &str = "SELECT staff || ' ' || reason_code || ' ' || coalesce(reference, '-') \
     || ' ' || service FROM old_payout_sender_closure";

fn closing(staff: &str, reference: &str) -> serde_json::Value {
    serde_json::json!({
        "runId": "0198f6a0-0000-7000-8000-000000000001", "staff": staff,
        "reasonCode": "SYSTEM_FAULT", "reason": "The payouts leave in batches from now on",
        "reference": reference,
    })
}

struct Guarded {
    address: std::net::SocketAddr,
    sender: Sender,
    payment: reqwest::header::HeaderValue,
    remittance: reqwest::header::HeaderValue,
}

impl Guarded {
    async fn on(postgres: &Postgres) -> Self {
        let members = Members::new();
        let sender = Sender::on(postgres, &members).await;
        let (verifier, [payment, remittance]) =
            proven(NAME, [&subject(PAYMENT), &subject(REMITTANCE)]).await;
        let guarded = Guard::proven(NAME, &Metrics::default(), verifier);
        let address = support::serve(guard(
            banking_service::router(sender.banking.clone()),
            guarded,
        ))
        .await;
        Self {
            address,
            sender,
            payment,
            remittance,
        }
    }

    async fn closes(
        &self,
        token: &reqwest::header::HeaderValue,
        body: &serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let answered = reqwest::Client::new()
            .post(format!("http://{}{CLOSURE}", self.address))
            .header(TOKEN_HEADER, token)
            .json(body)
            .send()
            .await
            .unwrap();
        (
            answered.status(),
            answered.json().await.unwrap_or(serde_json::Value::Null),
        )
    }

    async fn reads(&self, token: &reqwest::header::HeaderValue) -> (StatusCode, serde_json::Value) {
        let answered = reqwest::Client::new()
            .get(format!("http://{}{CLOSURE}", self.address))
            .header(TOKEN_HEADER, token)
            .send()
            .await
            .unwrap();
        (
            answered.status(),
            answered.json().await.unwrap_or(serde_json::Value::Null),
        )
    }

    async fn kept(&self) -> Vec<String> {
        sqlx::query_scalar(KEPT_CLOSURE)
            .fetch_all(self.sender.database.pool())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn payment_service_closes_the_old_sender_and_everyone_who_asks_later_is_told_the_first_closure()
 {
    let postgres = Postgres::start().await;
    let guarded = Guarded::on(&postgres).await;

    let (status, before) = guarded.reads(&guarded.payment).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before, serde_json::json!({"closed": false}));

    let (status, first) = guarded
        .closes(&guarded.payment, &closing("operator-kim", "cutover-1073"))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["decision"], "CLOSED", "{first}");
    assert_eq!(first["staff"], "operator-kim");
    assert_eq!(first["reasonCode"], "SYSTEM_FAULT");
    assert_eq!(first["reference"], "cutover-1073");
    assert_eq!(first["service"], "payment-service");
    assert!(first["closedAt"].is_string(), "{first}");

    let (_, again) = guarded
        .closes(&guarded.payment, &closing("operator-kim", "cutover-1073"))
        .await;
    let (status, other) = guarded
        .closes(&guarded.payment, &closing("operator-lee", "another"))
        .await;

    assert_eq!(again, first);
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other, first);
    assert_eq!(
        guarded.kept().await,
        ["operator-kim SYSTEM_FAULT cutover-1073 payment-service"]
    );
    let (_, read) = guarded.reads(&guarded.payment).await;
    assert_eq!(read["closed"], true, "{read}");
    assert_eq!(read["closedAt"], first["closedAt"]);
    assert_eq!(read["staff"], "operator-kim");
    assert_eq!(read["refused"], 0);
    assert_eq!(read["lastRefusedAt"], serde_json::Value::Null);
}

#[tokio::test]
async fn no_other_service_and_no_caller_without_a_proven_identity_closes_the_old_sender_or_reads_the_closure()
 {
    let postgres = Postgres::start().await;
    let guarded = Guarded::on(&postgres).await;
    let named_only = support::serve(guard(
        banking_service::router(guarded.sender.banking.clone()),
        Guard::declared(NAME, &Metrics::default()),
    ))
    .await;

    let (closing_of_another, _) = guarded
        .closes(
            &guarded.remittance,
            &closing("operator-kim", "cutover-1073"),
        )
        .await;
    let (reading_of_another, _) = guarded.reads(&guarded.remittance).await;
    let declared = reqwest::Client::new()
        .post(format!("http://{named_only}{CLOSURE}"))
        .header("x-jaypay-service", "payment-service")
        .json(&closing("operator-kim", "cutover-1073"))
        .send()
        .await
        .unwrap()
        .status();
    let declared_read = reqwest::Client::new()
        .get(format!("http://{named_only}{CLOSURE}"))
        .header("x-jaypay-service", "payment-service")
        .send()
        .await
        .unwrap()
        .status();

    assert_eq!(closing_of_another, StatusCode::FORBIDDEN);
    assert_eq!(reading_of_another, StatusCode::FORBIDDEN);
    assert_eq!(declared, StatusCode::FORBIDDEN);
    assert_eq!(declared_read, StatusCode::FORBIDDEN);
    for unreadable in [
        serde_json::json!({"runId": "not-a-run", "staff": "kim", "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
        serde_json::json!({"runId": "0198f6a0-0000-7000-8000-000000000001", "staff": " ", "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
        serde_json::json!({"runId": "0198f6a0-0000-7000-8000-000000000001", "staff": "kim", "reasonCode": "SYSTEM_FAULT", "reason": ""}),
        serde_json::json!({"runId": "0198f6a0-0000-7000-8000-000000000001", "staff": "kim", "reasonCode": "SYSTEM_FAULT", "reason": "r", "more": 1}),
    ] {
        let (status, _) = guarded.closes(&guarded.payment, &unreadable).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unreadable}");
    }
    assert_eq!(guarded.kept().await, Vec::<String>::new());
}

#[tokio::test]
async fn a_closing_that_is_not_sent_as_json_closes_nothing() {
    let postgres = Postgres::start().await;
    let guarded = Guarded::on(&postgres).await;

    let status = reqwest::Client::new()
        .post(format!("http://{}{CLOSURE}", guarded.address))
        .header(TOKEN_HEADER, &guarded.payment)
        .header("content-type", "text/plain")
        .body(closing("operator-kim", "cutover-1073").to_string())
        .send()
        .await
        .unwrap()
        .status();

    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(guarded.kept().await, Vec::<String>::new());
}

fn proofs(answer: &serde_json::Value) -> Vec<String> {
    answer["transfers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|transfer| {
            format!(
                "{} {} {}",
                transfer["kept"].as_str().unwrap_or("-"),
                transfer["bank"].as_str().unwrap_or("-"),
                transfer["proved"].as_str().unwrap()
            )
        })
        .collect()
}

#[tokio::test]
async fn a_bank_restored_from_before_the_closure_books_an_old_payout_until_it_is_closed_again() {
    let banking = Banking::start().await;
    let before_the_closure = Backup::of(&banking.postgres).await;
    banking.closes_the_old_payout_sender().await;
    let (refused, booked, refused_again) = (old_payout(), old_payout(), old_payout());
    let (status, _) = banking.transfer(&refused, "561", "3000").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    before_the_closure
        .restore(&banking.postgres, Bank::KeepsWhatItReceived)
        .await;

    assert_eq!(banking.rows(CLOSURES).await, ["0"]);
    let (_, open) = proved(&banking, &[&refused]).await;
    assert_eq!(open["closed"], false);
    assert_eq!(proofs(&open), ["- NEVER_RECEIVED NOTHING"]);
    let (status, answer) = banking.transfer(&booked, "561", "3000").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(banking.bank.sent(&booked), 1);

    banking.closes_the_old_payout_sender().await;

    let (status, answer) = banking.transfer(&refused_again, "561", "3000").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "OLD_PAYOUT_SENDER_CLOSED");
    assert_eq!(banking.bank.sent(&refused_again), 0);
    assert_eq!(banking.rows(CLOSURES).await, ["1"]);
    let (_, closed) = proved(&banking, &[&refused, &booked, &refused_again]).await;
    assert_eq!(closed["closed"], true);
    assert_eq!(
        proofs(&closed),
        [
            "- NEVER_RECEIVED NOT_SENT",
            "SUCCEEDED LANDED MOVED",
            "- NEVER_RECEIVED NOT_SENT",
        ]
    );
}

#[tokio::test]
async fn a_payout_that_moved_after_the_backup_is_never_proved_not_sent_while_the_bank_remembers_it()
{
    let banking = Banking::start().await;
    let before_the_payout = Backup::of(&banking.postgres).await;
    let moved = old_payout();
    let (status, _) = banking.transfer(&moved, "561", "3000").await;
    assert_eq!(status, StatusCode::OK);
    banking.closes_the_old_payout_sender().await;
    let (_, kept) = proved(&banking, &[&moved]).await;
    assert_eq!(proofs(&kept), ["SUCCEEDED LANDED MOVED"]);

    before_the_payout
        .restore(&banking.postgres, Bank::KeepsWhatItReceived)
        .await;

    assert_eq!(banking.status_of(&moved).await, None);
    let (_, open) = proved(&banking, &[&moved]).await;
    assert_eq!(open["closed"], false);
    assert_eq!(proofs(&open), ["- LANDED NOTHING"]);
    let (status, inquired) = banking.inquire(&moved).await;
    assert_eq!(status, StatusCode::OK, "{inquired}");
    assert_eq!(inquired["outcome"], "NO_TRANSFER", "{inquired}");

    banking.closes_the_old_payout_sender().await;

    let (_, closed) = proved(&banking, &[&moved]).await;
    assert_eq!(closed["closed"], true);
    assert_eq!(proofs(&closed), ["- LANDED NOTHING"]);
    let (status, _) = banking.transfer(&moved, "561", "3000").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(banking.bank.sent(&moved), 1);
}

#[tokio::test]
async fn the_same_old_payout_sent_to_a_restored_bank_that_is_open_reaches_the_bank_again_under_its_key()
 {
    let banking = Banking::start().await;
    let before_the_payout = Backup::of(&banking.postgres).await;
    let moved = old_payout();
    let (status, _) = banking.transfer(&moved, "561", "3000").await;
    assert_eq!(status, StatusCode::OK);
    banking.closes_the_old_payout_sender().await;

    before_the_payout
        .restore(&banking.postgres, Bank::KeepsWhatItReceived)
        .await;
    let (status, again) = banking.transfer(&moved, "561", "3000").await;

    assert_eq!(status, StatusCode::OK, "{again}");
    let delivered: Vec<_> = banking
        .bank
        .delivered()
        .into_iter()
        .map(|transfer| transfer.request_id)
        .collect();
    assert_eq!(delivered, [moved.clone(), moved]);
}
