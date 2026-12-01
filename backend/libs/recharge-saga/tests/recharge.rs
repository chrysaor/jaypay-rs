use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use durably_deadline::{DeadlineWorker, Outcome, WorkerConfig};
use durably_outbox::{Backoff, BoxError, Dispatcher, DispatcherConfig, Message, Transport};
use durably_saga::{Delivery, Timeouts, deliver};
use durably_testkit::Postgres;
use recharge_saga::{
    CHECK_MEMBERSHIP, CHECK_REGISTERED_BANK_ACCOUNT, CheckMembership, CheckRegisteredBankAccount,
    FirmBankingStatus, REQUEST_FIRM_BANKING, ROLLBACK_FIRM_BANKING, Recharge, RechargeMessage,
    RechargeRequest, RequestFirmBanking, RollbackFirmBanking, SCHEMA, WALLET_RECHARGED,
    WalletRecharged, request_recharge,
};
use sqlx::PgPool;
use uuid::Uuid;

const MEMBER: &str = "m1";
const ACCOUNT: &str = "1002-m1";

#[derive(Default)]
struct World {
    member_refused: bool,
    member_silent: bool,
    membership_disconnected: bool,
    account_unchecked: bool,
    account_check_silent: bool,
    account_check_disconnected: bool,
    charge_disconnected: bool,
    charge_refused: bool,
    charge_silent: bool,
    charge_held: bool,
    failing_rollbacks: u32,
    silent_rollbacks: u32,
    unconfirmed_refunds: u32,
    refunds_refused: bool,
    held: Vec<RechargeMessage>,
    membership_checks: Vec<String>,
    account_checks: Vec<String>,
    charges: Vec<String>,
    rollbacks: Vec<RollbackFirmBanking>,
    failed_rollbacks: u32,
    wallet_recharged: Vec<WalletRecharged>,
    replies: VecDeque<RechargeMessage>,
}

fn take_one(remaining: &mut u32) -> bool {
    let taken = *remaining > 0;
    *remaining = remaining.saturating_sub(1);
    taken
}

#[derive(Clone, Default)]
struct OtherServices(Arc<Mutex<World>>);

impl OtherServices {
    fn with<T>(&self, change: impl FnOnce(&mut World) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    fn answer(&self, message: &Message) -> Result<(), BoxError> {
        let mut world = self.0.lock().unwrap();
        match message.kind.as_str() {
            CHECK_MEMBERSHIP => {
                let command: CheckMembership = message.payload()?;
                if world.membership_disconnected {
                    return Err("membership-service is not connected".into());
                }
                world.membership_checks.push(command.recharge_id.clone());
                if !world.member_silent {
                    let valid = !world.member_refused;
                    world.replies.push_back(RechargeMessage::MembershipChecked {
                        recharge_id: command.recharge_id,
                        valid,
                    });
                }
            }
            CHECK_REGISTERED_BANK_ACCOUNT => {
                let command: CheckRegisteredBankAccount = message.payload()?;
                if world.account_check_disconnected {
                    return Err("banking-service is not connected".into());
                }
                world.account_checks.push(command.recharge_id.clone());
                if !world.account_check_silent {
                    let checked = !world.account_unchecked;
                    world.replies.push_back(RechargeMessage::AccountChecked {
                        recharge_id: command.recharge_id,
                        checked,
                        firm_banking_id: Uuid::new_v4().to_string(),
                    });
                }
            }
            REQUEST_FIRM_BANKING => {
                let command: RequestFirmBanking = message.payload()?;
                if world.charge_disconnected {
                    return Err("banking-service is not connected".into());
                }
                world.charges.push(command.recharge_id.clone());
                let status = if world.charge_silent {
                    FirmBankingStatus::Unconfirmed
                } else if world.charge_refused {
                    FirmBankingStatus::Refused
                } else {
                    FirmBankingStatus::Succeeded
                };
                let finished = RechargeMessage::ChargeFinished {
                    recharge_id: command.recharge_id,
                    status,
                };
                if world.charge_held {
                    world.held.push(finished);
                } else {
                    world.replies.push_back(finished);
                }
            }
            ROLLBACK_FIRM_BANKING => {
                let command: RollbackFirmBanking = message.payload()?;
                if take_one(&mut world.failing_rollbacks) {
                    world.failed_rollbacks += 1;
                    return Err("banking-service refused the rollback".into());
                }
                let recharge_id = command.recharge_id.clone();
                world.rollbacks.push(command);
                if take_one(&mut world.silent_rollbacks) {
                    return Ok(());
                }
                let reply = if world.refunds_refused {
                    RechargeMessage::RollbackRefused { recharge_id }
                } else if take_one(&mut world.unconfirmed_refunds) {
                    RechargeMessage::RollbackUnconfirmed { recharge_id }
                } else {
                    RechargeMessage::RollbackFinished { recharge_id }
                };
                world.replies.push_back(reply);
            }
            WALLET_RECHARGED => world.wallet_recharged.push(message.payload()?),
            other => return Err(format!("unknown command {other}").into()),
        }
        Ok(())
    }
}

impl Transport for OtherServices {
    fn kinds(&self) -> Vec<String> {
        [
            CHECK_MEMBERSHIP,
            CHECK_REGISTERED_BANK_ACCOUNT,
            REQUEST_FIRM_BANKING,
            ROLLBACK_FIRM_BANKING,
            WALLET_RECHARGED,
        ]
        .map(str::to_owned)
        .to_vec()
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        self.answer(message)
    }
}

fn saga() -> Recharge {
    Recharge {
        deadline: Duration::from_secs(60),
        rollback_retry_after: Duration::from_secs(30),
        rollback_attempts: 2,
    }
}

struct Process {
    pool: PgPool,
    dispatcher: Dispatcher<OtherServices>,
    deadlines: DeadlineWorker<Timeouts<Recharge>>,
}

impl Process {
    async fn start(db: &Postgres, services: &OtherServices) -> Process {
        let pool = db.pool().await;
        let dispatcher = Dispatcher::new(
            pool.clone(),
            services.clone(),
            DispatcherConfig {
                lease: Duration::from_secs(30),
                poll_interval: Duration::from_millis(20),
                backoff: Backoff {
                    first: Duration::from_secs(600),
                    max: Duration::from_secs(600),
                },
            },
        );
        let deadlines =
            DeadlineWorker::new(pool.clone(), Timeouts::new(saga()), WorkerConfig::default());
        Process {
            pool,
            dispatcher,
            deadlines,
        }
    }
}

struct Stack {
    db: Postgres,
    services: OtherServices,
    process: Process,
    request: RechargeRequest,
}

impl Stack {
    async fn start() -> Stack {
        let db = Postgres::start(&migrations()).await;
        let services = OtherServices::default();
        let process = Process::start(&db, &services).await;
        sqlx::query("INSERT INTO wallet (member, balance) VALUES ($1, 0)")
            .bind(MEMBER)
            .execute(&process.pool)
            .await
            .unwrap();
        Stack {
            db,
            services,
            process,
            request: RechargeRequest {
                recharge_id: Uuid::new_v4().to_string(),
                member: MEMBER.to_owned(),
                amount: 700,
                bank_name: "jay-bank".to_owned(),
                bank_account: ACCOUNT.to_owned(),
            },
        }
    }

    fn id(&self) -> &str {
        &self.request.recharge_id
    }

    async fn recharge(&self) -> String {
        let mut tx = self.process.pool.begin().await.unwrap();
        let (_, status) = request_recharge(&mut tx, &saga(), &self.request)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        status
    }

    async fn settle(&self) {
        loop {
            let mut moved = false;
            while self.process.dispatcher.run_once().await.unwrap().is_some() {
                moved = true;
            }
            let replies: Vec<RechargeMessage> = self
                .services
                .with(|world| world.replies.drain(..).collect());
            for reply in replies {
                moved = true;
                let mut tx = self.process.pool.begin().await.unwrap();
                let _ = deliver(&mut tx, &saga(), Uuid::new_v4(), &reply)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
            }
            if !moved {
                return;
            }
        }
    }

    async fn pass_time(&self) {
        sqlx::query("UPDATE durably_deadline SET due_at = now() WHERE failed_at IS NULL")
            .execute(&self.process.pool)
            .await
            .unwrap();
        while let Some(outcome) = self.process.deadlines.run_once().await.unwrap() {
            assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
        }
        self.settle().await;
    }

    async fn retry_failed_sends(&self) {
        sqlx::query("UPDATE durably_outbox SET available_at = now()")
            .execute(&self.process.pool)
            .await
            .unwrap();
        self.settle().await;
    }

    async fn restart(&mut self) {
        let process = Process::start(&self.db, &self.services).await;
        let old = std::mem::replace(&mut self.process, process);
        old.pool.close().await;
    }

    async fn status(&self) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(self.id())
            .fetch_optional(&self.process.pool)
            .await
            .unwrap()
    }

    async fn reason(&self) -> Option<String> {
        sqlx::query_scalar("SELECT reason FROM wallet_change WHERE request_id = $1")
            .bind(self.id())
            .fetch_one(&self.process.pool)
            .await
            .unwrap()
    }

    async fn balance(&self) -> i64 {
        sqlx::query_scalar::<_, i64>("SELECT balance FROM wallet WHERE member = $1")
            .bind(MEMBER)
            .fetch_optional(&self.process.pool)
            .await
            .unwrap()
            .unwrap_or(0)
    }

    async fn saga_ended(&self) -> bool {
        sqlx::query_scalar(
            "SELECT ended_at IS NOT NULL FROM durably_saga WHERE kind = 'recharge' AND id = $1",
        )
        .bind(self.id())
        .fetch_one(&self.process.pool)
        .await
        .unwrap()
    }

    async fn seconds_until_the_deadline(&self) -> f64 {
        sqlx::query_scalar(
            "SELECT extract(epoch FROM d.due_at - now())::float8 \
             FROM durably_saga s JOIN durably_deadline d ON d.id = s.deadline_id \
             WHERE s.kind = 'recharge' AND s.id = $1",
        )
        .bind(self.id())
        .fetch_one(&self.process.pool)
        .await
        .unwrap()
    }

    fn count(&self, of: impl FnOnce(&World) -> usize) -> usize {
        self.services.with(|world| of(world))
    }

    fn membership_checks(&self) -> usize {
        self.count(|world| world.membership_checks.len())
    }

    fn account_checks(&self) -> usize {
        self.count(|world| world.account_checks.len())
    }

    fn charges(&self) -> usize {
        self.count(|world| world.charges.len())
    }

    fn rollbacks(&self) -> usize {
        self.count(|world| world.rollbacks.len())
    }

    fn failed_rollbacks(&self) -> u32 {
        self.services.with(|world| world.failed_rollbacks)
    }

    fn wallet_recharged(&self) -> Vec<WalletRecharged> {
        self.services.with(|world| world.wallet_recharged.clone())
    }
}

fn migrations() -> Vec<&'static str> {
    let mut migrations = Vec::new();
    migrations.extend_from_slice(durably_outbox::MIGRATIONS);
    migrations.extend_from_slice(durably_inbox::MIGRATIONS);
    migrations.extend_from_slice(durably_deadline::MIGRATIONS);
    migrations.extend_from_slice(durably_saga::MIGRATIONS);
    migrations.push(SCHEMA);
    migrations
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_the_bank_confirms_credits_the_wallet_once() {
    let stack = Stack::start().await;

    let first = stack.recharge().await;
    stack.settle().await;
    let repeat = stack.recharge().await;
    stack.settle().await;

    assert_eq!(first, "pending");
    assert_eq!(stack.status().await.as_deref(), Some("succeeded"));
    assert_eq!(stack.balance().await, 700);
    assert_eq!(repeat, "succeeded");
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.membership_checks(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_the_bank_confirms_tells_other_services_once_that_the_wallet_was_increased() {
    let stack = Stack::start().await;

    stack.recharge().await;
    stack.settle().await;
    stack.recharge().await;
    stack.settle().await;

    assert_eq!(
        stack.wallet_recharged(),
        vec![WalletRecharged {
            recharge_id: stack.id().to_owned(),
            member: MEMBER.to_owned(),
            amount: 700,
        }]
    );
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_the_bank_refuses_fails_and_leaves_the_balance() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_refused = true);

    stack.recharge().await;
    stack.settle().await;
    let repeat = stack.recharge().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(repeat, "failed");
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.rollbacks(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_the_bank_refuses_reports_why_it_failed() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_refused = true);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(
        stack.reason().await.as_deref(),
        Some("The bank refused the charge")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_of_a_member_membership_does_not_confirm_reports_why_it_failed() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.member_refused = true);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(
        stack.reason().await.as_deref(),
        Some("membership-service did not confirm the member")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_of_a_member_without_a_wallet_opens_a_wallet() {
    let stack = Stack::start().await;
    sqlx::query("DELETE FROM wallet")
        .execute(&stack.process.pool)
        .await
        .unwrap();

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("succeeded"));
    assert_eq!(stack.balance().await, 700);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_of_a_credited_recharge_after_the_member_and_the_account_change_answers_the_first_result_without_charging_again()
 {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.settle().await;
    stack.services.with(|world| {
        world.member_refused = true;
        world.account_unchecked = true;
        world.charge_refused = true;
    });

    let repeat = stack.recharge().await;
    stack.settle().await;

    assert_eq!(repeat, "succeeded");
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.balance().await, 700);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_request_rolls_back_stores_nothing_and_the_repeat_credits_once() {
    let stack = Stack::start().await;
    let mut tx = stack.process.pool.begin().await.unwrap();
    let _ = request_recharge(&mut tx, &saga(), &stack.request)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    stack.settle().await;
    let stored = stack.status().await;
    let checks = stack.membership_checks();

    stack.recharge().await;
    stack.settle().await;
    let repeat = stack.recharge().await;

    assert_eq!(stored, None);
    assert_eq!(checks, 0);
    assert_eq!(stack.status().await.as_deref(), Some("succeeded"));
    assert_eq!(repeat, "succeeded");
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.balance().await, 700);
}

#[test]
fn reads_a_message_and_a_command_with_a_field_this_release_does_not_know() {
    let message: RechargeMessage = serde_json::from_str(
        r#"{"MembershipChecked":{"recharge_id":"r","valid":true,"added_later":7}}"#,
    )
    .unwrap();
    let command: CheckMembership =
        serde_json::from_str(r#"{"recharge_id":"r","member":"1","added_later":7}"#).unwrap();

    assert_eq!(
        message,
        RechargeMessage::MembershipChecked {
            recharge_id: "r".to_owned(),
            valid: true,
        }
    );
    assert_eq!(
        command,
        CheckMembership {
            recharge_id: "r".to_owned(),
            member: "1".to_owned(),
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_charge_the_bank_confirms_after_the_deadline_is_rolled_back_without_telling_that_the_wallet_was_increased()
 {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_held = true);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let status = stack.status().await;
    let rollbacks = stack.rollbacks();
    stack.services.with(|world| {
        let held = std::mem::take(&mut world.held);
        world.replies.extend(held);
    });
    stack.settle().await;

    assert_eq!(status.as_deref(), Some("failed"));
    assert_eq!(rollbacks, 1);
    assert!(stack.wallet_recharged().is_empty());
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.status().await.as_deref(), Some("failed"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_of_a_member_that_membership_does_not_confirm_fails_before_the_bank() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.member_refused = true);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.account_checks(), 0);
    assert_eq!(stack.charges(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_membership_never_answers_fails_at_the_deadline_before_the_bank() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.member_silent = true);
    stack.recharge().await;
    stack.settle().await;
    let before = stack.status().await;

    stack.pass_time().await;

    assert_eq!(before.as_deref(), Some("pending"));
    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.account_checks(), 0);
    assert_eq!(stack.charges(), 0);
    assert_eq!(stack.rollbacks(), 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_membership_check_cannot_be_delivered_fails_at_the_deadline_before_the_bank()
 {
    let stack = Stack::start().await;
    stack
        .services
        .with(|world| world.membership_disconnected = true);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.account_checks(), 0);
    assert_eq!(stack.charges(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_from_an_account_that_fails_the_check_stops_before_the_bank_and_fails() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.account_unchecked = true);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.charges(), 0);
    assert_eq!(
        stack.reason().await.as_deref(),
        Some("The bank account did not pass the check")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_the_bank_never_confirms_fails_at_the_deadline_and_is_rolled_back() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_silent = true);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_that_misses_its_deadline_reports_the_deadline() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_silent = true);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(
        stack.reason().await.as_deref(),
        Some("The recharge did not finish before its deadline")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_of_a_recharge_the_member_check_refused_stays_failed_after_the_member_is_confirmed_again()
 {
    let stack = Stack::start().await;
    stack.services.with(|world| world.member_refused = true);
    stack.recharge().await;
    stack.settle().await;
    stack.services.with(|world| world.member_refused = false);

    let repeat = stack.recharge().await;
    stack.settle().await;

    assert_eq!(repeat, "failed");
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.charges(), 0);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_account_check_is_never_answered_fails_at_the_deadline_without_a_charge() {
    let stack = Stack::start().await;
    stack
        .services
        .with(|world| world.account_check_silent = true);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let repeat = stack.recharge().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.account_checks(), 1);
    assert_eq!(stack.charges(), 0);
    assert_eq!(stack.balance().await, 0);
    assert_eq!(repeat, "failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_account_check_cannot_be_delivered_fails_at_the_deadline_without_a_charge()
{
    let stack = Stack::start().await;
    stack
        .services
        .with(|world| world.account_check_disconnected = true);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.charges(), 0);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_of_a_recharge_the_account_check_refused_stays_failed_after_the_account_passes() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.account_unchecked = true);
    stack.recharge().await;
    stack.settle().await;
    stack.services.with(|world| world.account_unchecked = false);

    let repeat = stack.recharge().await;
    stack.settle().await;

    assert_eq!(repeat, "failed");
    assert_eq!(stack.account_checks(), 1);
    assert_eq!(stack.charges(), 0);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_charge_cannot_be_delivered_fails_at_the_deadline_and_its_rollback_waits_for_the_charge()
 {
    let stack = Stack::start().await;
    stack
        .services
        .with(|world| world.charge_disconnected = true);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let status = stack.status().await;
    let while_disconnected = (stack.charges(), stack.rollbacks());
    stack
        .services
        .with(|world| world.charge_disconnected = false);
    stack.retry_failed_sends().await;

    assert_eq!(status.as_deref(), Some("failed"));
    assert_eq!(while_disconnected, (0, 0));
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.wallet_recharged().is_empty());
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_while_the_charge_is_unanswered_charges_nothing_again_and_the_deadline_rolls_the_charge_back_once()
 {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_held = true);
    stack.recharge().await;
    stack.settle().await;
    let charged = stack.charges();

    let while_waiting = stack.recharge().await;
    stack.settle().await;
    stack.pass_time().await;
    let after_the_deadline = stack.recharge().await;
    stack.settle().await;

    assert_eq!(charged, 1);
    assert_eq!(while_waiting, "pending");
    assert_eq!(after_the_deadline, "failed");
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_rollback_answer_is_lost_is_rolled_back_again_and_is_not_charged_again() {
    let stack = Stack::start().await;
    stack.services.with(|world| {
        world.charge_silent = true;
        world.silent_rollbacks = 1;
    });
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let status = stack.status().await;
    stack.pass_time().await;
    stack.services.with(|world| world.charge_silent = false);
    let repeat = stack.recharge().await;
    stack.settle().await;

    assert_eq!(status.as_deref(), Some("failed"));
    assert_eq!(stack.rollbacks(), 2);
    assert_eq!(repeat, "failed");
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.wallet_recharged().is_empty());
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rollback_banking_service_refuses_is_sent_again_until_banking_service_takes_it() {
    let stack = Stack::start().await;
    stack.services.with(|world| {
        world.charge_silent = true;
        world.failing_rollbacks = 1;
    });
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let refused = (stack.failed_rollbacks(), stack.rollbacks());
    stack.retry_failed_sends().await;

    assert_eq!(refused, (1, 0));
    assert_eq!(stack.rollbacks(), 1);
    assert_eq!(stack.failed_rollbacks(), 1);
    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.balance().await, 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rollback_that_is_never_taken_stops_after_its_attempts_and_leaves_the_recharge_rollback_unconfirmed()
 {
    let stack = Stack::start().await;
    stack.services.with(|world| {
        world.charge_silent = true;
        world.failing_rollbacks = u32::MAX;
    });
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    stack.pass_time().await;
    stack.retry_failed_sends().await;
    let before_the_last_attempt = stack.status().await;
    stack.pass_time().await;
    let repeat = stack.recharge().await;

    assert_eq!(before_the_last_attempt.as_deref(), Some("failed"));
    assert_eq!(
        stack.status().await.as_deref(),
        Some("rollback_unconfirmed")
    );
    assert_eq!(stack.failed_rollbacks(), 2);
    assert_eq!(repeat, "rollback_unconfirmed");
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rollback_whose_refund_the_bank_has_not_confirmed_is_sent_again_until_the_refund_is_confirmed()
 {
    let stack = Stack::start().await;
    stack.services.with(|world| {
        world.charge_silent = true;
        world.unconfirmed_refunds = 1;
    });
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let first_wait = stack.seconds_until_the_deadline().await;
    let ended_after_one = stack.saga_ended().await;
    stack.pass_time().await;

    assert!((25.0..=30.0).contains(&first_wait), "{first_wait}");
    assert!(!ended_after_one);
    assert_eq!(stack.rollbacks(), 2);
    assert!(stack.saga_ended().await);
    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert_eq!(stack.charges(), 1);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rollback_whose_refund_is_never_confirmed_stops_after_its_attempts_and_leaves_the_recharge_rollback_unconfirmed()
 {
    let stack = Stack::start().await;
    stack.services.with(|world| {
        world.charge_silent = true;
        world.unconfirmed_refunds = u32::MAX;
    });
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    stack.pass_time().await;
    let second_wait = stack.seconds_until_the_deadline().await;
    let attempts: Vec<u32> = stack.services.with(|world| {
        world
            .rollbacks
            .iter()
            .map(|rollback| rollback.attempt)
            .collect()
    });
    stack.pass_time().await;

    assert!((55.0..=60.0).contains(&second_wait), "{second_wait}");
    assert_eq!(attempts, vec![1, 2]);
    assert_eq!(
        stack.status().await.as_deref(),
        Some("rollback_unconfirmed")
    );
    assert_eq!(stack.rollbacks(), 2);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rollback_whose_refund_the_bank_refuses_leaves_the_recharge_rollback_unconfirmed_without_sending_it_again()
 {
    let stack = Stack::start().await;
    stack.services.with(|world| {
        world.charge_silent = true;
        world.refunds_refused = true;
    });
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    stack.pass_time().await;

    assert_eq!(
        stack.status().await.as_deref(),
        Some("rollback_unconfirmed")
    );
    assert!(stack.saga_ended().await);
    assert_eq!(stack.rollbacks(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_waiting_for_the_bank_while_every_process_restarts_still_fails_and_is_rolled_back_once()
 {
    let mut stack = Stack::start().await;
    stack.services.with(|world| world.charge_held = true);
    stack.recharge().await;
    stack.settle().await;

    stack.restart().await;
    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert!(stack.saga_ended().await);
    assert_eq!(stack.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_whose_deadline_several_processes_run_at_once_is_rolled_back_once() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_held = true);
    stack.recharge().await;
    stack.settle().await;
    let other = Process::start(&stack.db, &stack.services).await;
    sqlx::query("UPDATE durably_deadline SET due_at = now()")
        .execute(&stack.process.pool)
        .await
        .unwrap();

    let (first, second) = tokio::join!(
        stack.process.deadlines.run_once(),
        other.deadlines.run_once()
    );
    stack.settle().await;

    let outcomes = [first.unwrap(), second.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Some(Outcome::Completed(_))))
            .count(),
        1,
        "{outcomes:?}"
    );
    assert_eq!(stack.status().await.as_deref(), Some("failed"));
    assert!(stack.saga_ended().await);
    assert_eq!(stack.rollbacks(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rollback_whose_processes_restart_between_its_retries_is_still_sent_up_to_its_attempts() {
    let mut stack = Stack::start().await;
    stack.services.with(|world| {
        world.charge_silent = true;
        world.silent_rollbacks = u32::MAX;
    });
    stack.recharge().await;
    stack.settle().await;
    stack.pass_time().await;

    stack.restart().await;
    stack.pass_time().await;
    stack.restart().await;
    stack.pass_time().await;

    assert_eq!(
        stack.status().await.as_deref(),
        Some("rollback_unconfirmed")
    );
    assert_eq!(stack.rollbacks(), 2);
    assert!(stack.saga_ended().await);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recharge_requested_before_any_process_sends_its_commands_is_still_processed() {
    let mut stack = Stack::start().await;
    stack.recharge().await;
    let before = stack.membership_checks();

    stack.restart().await;
    stack.settle().await;

    assert_eq!(before, 0);
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.status().await.as_deref(), Some("succeeded"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_delivered_twice_moves_the_recharge_once() {
    let stack = Stack::start().await;
    stack.services.with(|world| world.charge_held = true);
    stack.recharge().await;
    stack.settle().await;
    let reply = stack.services.with(|world| world.held.remove(0));
    let reply_id = Uuid::new_v4();

    let mut deliveries = Vec::new();
    for _ in 0..2 {
        let mut tx = stack.process.pool.begin().await.unwrap();
        deliveries.push(deliver(&mut tx, &saga(), reply_id, &reply).await.unwrap());
        tx.commit().await.unwrap();
    }
    stack.settle().await;

    assert_eq!(deliveries, vec![Delivery::Handled, Delivery::Duplicate]);
    assert_eq!(stack.balance().await, 700);
    assert_eq!(stack.wallet_recharged().len(), 1);
}
