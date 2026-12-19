mod support;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use banking_service::{
    adapter::{bank::PretendBank, persistence::migrations},
    application::{Bank, BankAnswer},
    domain::{BankLookup, BankTransfer, ExternalBankingInfo, charge_request_id, refund_request_id},
};
use jaypay_common::{database::Database, metrics::Metrics};
use money_service::{DEADLINE_ATTEMPTS, Settings};
use outlast::deadline::Outcome;
use outlast::outbox::Outcome as Sent;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use support::{
    Members, Money, Postgres, Process, RECHARGE_TIMING, TEST_TIMEOUT, change_body, free_port,
    new_request_id,
    toxiproxy::{Toxic, Toxiproxy},
};
use tokio::{
    net::TcpListener,
    time::{Instant, sleep},
};

const LONGER_THAN_THE_TEST: Duration = Duration::from_secs(30);
const EVERY_INTERFACE: &str = "0.0.0.0";

#[derive(Clone)]
struct RecordingBank {
    pretend: Arc<PretendBank>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl RecordingBank {
    fn over(banking: Database) -> Self {
        Self {
            pretend: Arc::new(PretendBank::new(banking)),
            asked: Arc::default(),
        }
    }

    fn asked(&self, request_id: &str) -> usize {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|asked| *asked == request_id)
            .count()
    }

    fn transfers(&self) -> Vec<String> {
        let mut transfers = Vec::new();
        for asked in self.asked.lock().unwrap().iter() {
            if !transfers.contains(asked) {
                transfers.push(asked.clone());
            }
        }
        transfers
    }
}

impl Bank for RecordingBank {
    fn account_info(
        &self,
        bank_name: Option<String>,
        bank_account_number: Option<String>,
    ) -> ExternalBankingInfo {
        self.pretend.account_info(bank_name, bank_account_number)
    }

    async fn send(&self, transfer: &BankTransfer) -> BankAnswer {
        self.asked.lock().unwrap().push(transfer.request_id.clone());
        self.pretend.send(transfer).await
    }

    async fn inquire(&self, request_id: &str) -> Option<BankLookup> {
        self.pretend.inquire(request_id).await
    }

    async fn cancel(&self, request_id: &str) -> Option<BankLookup> {
        self.pretend.cancel(request_id).await
    }
}

struct Stack {
    money: Money,
    bank: RecordingBank,
    banking: Database,
    network: Toxiproxy,
    process: Process,
    member: String,
    id: String,
}

impl Stack {
    async fn start() -> Self {
        Self::start_with(TEST_TIMEOUT).await
    }

    async fn start_with(request_timeout: Duration) -> Self {
        let postgres = Postgres::start().await;
        let banking = database_of_banking_service(&postgres).await;
        let members = Members::default();
        let membership = members.start().await;
        let bank = RecordingBank::over(banking.clone());
        let listener = TcpListener::bind((EVERY_INTERFACE, free_port()))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = banking_service::router(Arc::new(
            banking_service::banking(
                banking.clone(),
                membership.clone(),
                bank.clone(),
                Metrics::default(),
                TEST_TIMEOUT,
            )
            .unwrap(),
        ));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let network = Toxiproxy::before(port).await;
        let settings = Settings {
            membership,
            banking: network.listens.clone(),
            request_timeout,
            recharge: RECHARGE_TIMING,
            deadline_attempts: DEADLINE_ATTEMPTS,
            tiers: support::owner_tiers(),
            approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            top_ups_open: true,
            starts_top_ups: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let money = Money::start_wired(postgres, members, settings).await;
        let process = money.process().await;
        let member = money.member_with_balance(0).await;
        let registered = money
            .client()
            .post(format!("http://127.0.0.1:{port}/banking/account/register"))
            .header("x-jaypay-service", "money-service-tests")
            .json(&json!({
                "membershipId": member,
                "bankName": "KB bank",
                "bankAccountNumber": format!("1002-{member}"),
                "valid": true,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(registered.status(), StatusCode::OK);
        Self {
            money,
            bank,
            banking,
            network,
            process,
            member,
            id: new_request_id(),
        }
    }

    async fn recharge(&self) {
        let (status, body) = self
            .money
            .post_json(
                "/money/increase-eda",
                &change_body(&self.id, &self.member, "700"),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn send_until_the_charge_is_next(&self) {
        loop {
            self.money.new_steps_are_due().await;
            let next: Option<String> =
                sqlx::query_scalar("SELECT kind FROM outlast_outbox ORDER BY id LIMIT 1")
                    .fetch_optional(self.money.database.pool())
                    .await
                    .unwrap();
            if next.as_deref() == Some("request-firm-banking") {
                return;
            }
            assert!(
                self.process.steps.run_once().await.unwrap().is_some(),
                "the charge was never sent, the next step was {next:?}"
            );
        }
    }

    async fn send_next(&self) -> Sent {
        self.money.new_steps_are_due().await;
        self.process.steps.run_once().await.unwrap().unwrap()
    }

    async fn send_the_failed_again(&self) -> Sent {
        self.failed_sends_are_due().await;
        self.process.steps.run_once().await.unwrap().unwrap()
    }

    async fn failed_sends_are_due(&self) {
        self.money
            .execute("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
            .await;
    }

    async fn settle(&self) {
        self.failed_sends_are_due().await;
        self.money.settle(&self.process).await;
    }

    async fn the_deadline_passes(&self) {
        self.money
            .execute("UPDATE outlast_deadline SET due_at = now() - interval '1 minute' WHERE failed_at IS NULL")
            .await;
        while let Some(outcome) = self.process.deadlines.run_once().await.unwrap() {
            assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
        }
    }

    async fn the_top_up_gives_up(&self) {
        self.the_deadline_passes().await;
        self.the_deadline_passes().await;
    }

    async fn failure_of_the_last_send(&self) -> String {
        let failure: String = sqlx::query_scalar(
            "SELECT last_error FROM outlast_outbox WHERE last_error IS NOT NULL",
        )
        .fetch_one(self.money.database.pool())
        .await
        .unwrap();
        failure.to_lowercase()
    }

    async fn status(&self) -> String {
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&self.id)
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn saga_ended(&self) -> bool {
        sqlx::query_scalar(
            "SELECT ended_at IS NOT NULL FROM outlast_saga WHERE kind = 'recharge' AND id = $1",
        )
        .bind(&self.id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn credits(&self) -> i64 {
        self.money
            .count(
                "SELECT count(*) FROM outlast_event WHERE stream_kind = 'wallet' \
                 AND event_type = 'wallet-charged-from-bank' AND payload ->> 'requestId' = $1",
                &self.id,
            )
            .await
    }

    async fn told_that_the_wallet_was_recharged(&self) -> i64 {
        self.money
            .count(
                "SELECT count(*) FROM outlast_event WHERE event_type = 'wallet-charged-from-bank' \
                 AND metadata ->> 'toldFrom' = 'events' AND payload ->> 'requestId' = $1",
                &self.id,
            )
            .await
    }

    async fn review_needed(&self) -> bool {
        sqlx::query_scalar(
            "SELECT review_needed_at IS NOT NULL FROM wallet_change WHERE request_id = $1",
        )
        .bind(&self.id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    fn charge(&self) -> String {
        charge_request_id(&self.id)
    }

    fn refund(&self) -> String {
        refund_request_id(&self.id)
    }

    fn times_the_bank_was_asked_to_charge(&self) -> usize {
        self.bank.asked(&self.charge())
    }

    fn times_the_bank_was_asked_to_refund(&self) -> usize {
        self.bank.asked(&self.refund())
    }

    async fn transfers_of_banking_service(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT concat_ws(' ', status, amount::text) FROM bank_transfer \
             ORDER BY requested_at, request_id",
        )
        .fetch_all(self.banking.pool())
        .await
        .unwrap()
    }

    async fn ended_credited_once(&self) {
        assert_eq!(self.status().await, "SUCCEEDED");
        assert_eq!(self.credits().await, 1);
        assert_eq!(self.money.balance_of(&self.member).await, 700);
        assert_eq!(self.told_that_the_wallet_was_recharged().await, 1);
        assert_eq!(self.bank.transfers(), [self.charge()]);
        assert_eq!(self.transfers_of_banking_service().await, ["SUCCEEDED 700"]);
        self.ended_without_a_review_on_a_ledger_that_balances()
            .await;
    }

    async fn ended_refunded_once(&self) {
        assert_eq!(self.status().await, "FAILED");
        assert_eq!(self.credits().await, 0);
        assert_eq!(self.money.balance_of(&self.member).await, 0);
        assert_eq!(self.told_that_the_wallet_was_recharged().await, 0);
        assert_eq!(self.bank.transfers(), [self.charge(), self.refund()]);
        assert_eq!(self.times_the_bank_was_asked_to_charge(), 1);
        assert_eq!(self.times_the_bank_was_asked_to_refund(), 1);
        assert_eq!(
            self.transfers_of_banking_service().await,
            ["SUCCEEDED 700", "SUCCEEDED 700"]
        );
        self.ended_without_a_review_on_a_ledger_that_balances()
            .await;
    }

    async fn ended_without_a_review_on_a_ledger_that_balances(&self) {
        assert!(self.saga_ended().await);
        assert!(!self.review_needed().await);
        let ledger = self.money.reconciliation().await;
        assert_eq!(ledger["difference"], 0, "{ledger}");
        assert_eq!(ledger["rechargeSuspense"]["balance"], 0, "{ledger}");
        assert_eq!(ledger["rechargeSuspense"]["items"], 0, "{ledger}");
    }

    async fn until_the_bank_was_charged(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.times_the_bank_was_asked_to_charge() == 0 {
            assert!(Instant::now() < deadline, "the bank was never charged");
            sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn database_of_banking_service(postgres: &Postgres) -> Database {
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    sqlx::raw_sql("CREATE DATABASE banking")
        .execute(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();
    let (server, _) = postgres.url.rsplit_once('/').unwrap();
    let database = Database::connect(&format!("{server}/banking"), None, &Metrics::default())
        .await
        .unwrap();
    database.migrate(migrations()).await.unwrap();
    database
}

fn failed_for_the_first_time(sent: &Sent) -> bool {
    matches!(sent, Sent::Retrying { attempt: 1, .. })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_whose_answer_the_network_loses_is_sent_again_and_credits_the_wallet_once() {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.send_until_the_charge_is_next().await;

    stack.network.add(Toxic::AnswersAreLost).await;
    let sent = stack.send_next().await;
    let while_lost = (
        stack.times_the_bank_was_asked_to_charge(),
        stack.transfers_of_banking_service().await,
        stack.status().await,
        stack.credits().await,
        stack.saga_ended().await,
    );
    let failure = stack.failure_of_the_last_send().await;
    stack.network.remove(Toxic::AnswersAreLost).await;
    stack.settle().await;

    assert!(failed_for_the_first_time(&sent), "{sent:?}");
    assert!(failure.contains("timed out"), "{failure}");
    assert_eq!(
        while_lost,
        (
            1,
            vec!["SUCCEEDED 700".to_owned()],
            "PENDING".to_owned(),
            0,
            false
        )
    );
    assert_eq!(stack.times_the_bank_was_asked_to_charge(), 1);
    stack.ended_credited_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_and_then_its_rollback_whose_answers_the_network_loses_are_sent_again_and_refund_the_bank_once()
 {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.send_until_the_charge_is_next().await;

    stack.network.add(Toxic::AnswersAreLost).await;
    let charge = stack.send_next().await;
    stack.the_top_up_gives_up().await;
    let while_the_charge_is_lost = (
        stack.status().await,
        stack.times_the_bank_was_asked_to_charge(),
        stack.times_the_bank_was_asked_to_refund(),
    );
    stack.network.remove(Toxic::AnswersAreLost).await;
    let charge_again = stack.send_the_failed_again().await;
    let inquiry = stack.send_next().await;
    stack.network.add(Toxic::AnswersAreLost).await;
    let rollback = stack.send_next().await;
    let while_the_rollback_is_lost = (
        stack.times_the_bank_was_asked_to_refund(),
        stack.saga_ended().await,
    );
    stack.network.remove(Toxic::AnswersAreLost).await;
    stack.settle().await;

    assert!(failed_for_the_first_time(&charge), "{charge:?}");
    assert_eq!(while_the_charge_is_lost, ("FAILED".to_owned(), 1, 0));
    assert!(
        matches!(charge_again, Sent::Delivered(_)),
        "{charge_again:?}"
    );
    assert!(matches!(inquiry, Sent::Delivered(_)), "{inquiry:?}");
    assert!(failed_for_the_first_time(&rollback), "{rollback:?}");
    assert_eq!(while_the_rollback_is_lost, (1, false));
    stack.ended_refunded_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_whose_answer_the_network_delivers_after_the_top_up_gave_up_is_refunded_once_and_credits_nothing()
 {
    let stack = Stack::start_with(LONGER_THAN_THE_TEST).await;
    stack.recharge().await;
    stack.send_until_the_charge_is_next().await;

    stack.network.add(Toxic::AnswersAreLate).await;
    let (sent, at_the_deadline) = tokio::join!(stack.send_next(), async {
        stack.until_the_bank_was_charged().await;
        stack.the_top_up_gives_up().await;
        let seen = (
            stack.status().await,
            stack.times_the_bank_was_asked_to_refund(),
            stack.network.toxics().await,
        );
        stack.network.remove(Toxic::AnswersAreLate).await;
        seen
    });
    stack.settle().await;

    assert!(matches!(sent, Sent::Delivered(_)), "{sent:?}");
    assert_eq!(
        at_the_deadline,
        ("FAILED".to_owned(), 0, vec!["answers-are-late".to_owned()])
    );
    stack.ended_refunded_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_whose_connection_the_network_resets_is_sent_again_and_credits_the_wallet_once() {
    let stack = Stack::start_with(LONGER_THAN_THE_TEST).await;
    stack.recharge().await;
    stack.send_until_the_charge_is_next().await;

    stack.network.add(Toxic::ConnectionsAreReset).await;
    let sent = stack.send_next().await;
    let while_reset = (
        stack.status().await,
        stack.credits().await,
        stack.saga_ended().await,
    );
    let asked_while_reset = stack.times_the_bank_was_asked_to_charge();
    let failure = stack.failure_of_the_last_send().await;
    stack.network.remove(Toxic::ConnectionsAreReset).await;
    stack.settle().await;

    assert!(failed_for_the_first_time(&sent), "{sent:?}");
    assert!(
        failure.contains("connection") && !failure.contains("timed out"),
        "{failure}"
    );
    assert_eq!(while_reset, ("PENDING".to_owned(), 0, false));
    assert!(asked_while_reset <= 1, "{asked_while_reset}");
    stack.ended_credited_once().await;
}
