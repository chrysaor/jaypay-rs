mod support;

use std::{
    collections::BTreeMap,
    fmt::{self, Write as _},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use money_service::failpoints::{FailPointRegistry, OF_A_REQUEST};
use proptest::{
    prelude::*,
    sample::select,
    strategy::Union,
    test_runner::{Config, RngSeed, TestCaseError, TestError, TestRunner},
};
use proptest_state_machine::ReferenceStateMachine;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Money, change_body, concurrently, payment_body};
use tokio::{runtime::Runtime, time::timeout};
use uuid::Uuid;

const CASES: u32 = 24;
const SHRINKS: u32 = 150;
const MOST_EVENTS: usize = 30;
const MEMBERS: usize = 2;
const FIRST_MEMBER: u64 = 100_000_000_001;
const MERCHANT: &str = "900000000001";
const A_CASE_ENDS_WITHIN: Duration = Duration::from_secs(120);

const EVERY_ENTRY_BALANCES: &str =
    "every ledger entry balances: its debit lines and its credit lines sum to the same amount";
const LEDGER_AND_WALLET_AGREE: &str = "the ledger and the wallet balance agree for every member";
const MONEY_IS_CONSERVED: &str = "money is conserved inside the system: what came in from the bank, minus what went out to the bank and to fees, equals the wallets and the accounts that hold money in transit";
const NEVER_CREDITS_TWICE: &str =
    "concurrent deposits and repeats of one request never credit twice";
const NEVER_DEBITS_TWICE: &str = "concurrent payments and repeats of one request never debit twice";
const NEVER_BELOW_ZERO: &str = "no wallet goes below zero";
const EVENTS_ADD_UP: &str = "the events of every wallet add up to its balance";
const A_CASE_ENDS: &str = "an order of events ends";

#[derive(Clone, Debug)]
enum Event {
    Deposit {
        member: usize,
        amount: i64,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    DepositAgain {
        deposit: usize,
    },
    Pay {
        member: usize,
        amount: i64,
        fee: i64,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    PayAgain {
        payment: usize,
    },
    PayTwiceAtOnce {
        member: usize,
        amounts: [i64; 2],
    },
}

#[derive(Clone, Debug)]
struct Drawn {
    opening: Vec<i64>,
    deposits: usize,
    payments: usize,
}

struct Orders;

fn death_of_a_request() -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        5 => Just(None),
        1 => select(OF_A_REQUEST).prop_map(Some),
    ]
}

fn payment() -> impl Strategy<Value = (i64, i64)> {
    (1..=600_i64, 0..=20_i64).prop_map(|(amount, percent)| (amount, amount * percent / 100))
}

impl ReferenceStateMachine for Orders {
    type State = Drawn;
    type Transition = Event;

    fn init_state() -> BoxedStrategy<Drawn> {
        proptest::collection::vec(0..=1000_i64, MEMBERS)
            .prop_map(|opening| Drawn {
                opening,
                deposits: 0,
                payments: 0,
            })
            .boxed()
    }

    fn transitions(drawn: &Drawn) -> BoxedStrategy<Event> {
        let members = 0..drawn.opening.len();
        let mut events = vec![
            (
                4,
                (
                    members.clone(),
                    1..=600_i64,
                    1..=3_usize,
                    death_of_a_request(),
                )
                    .prop_map(|(member, amount, copies, dies_at)| Event::Deposit {
                        member,
                        amount,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ),
            (
                4,
                (
                    members.clone(),
                    payment(),
                    1..=3_usize,
                    death_of_a_request(),
                )
                    .prop_map(|(member, (amount, fee), copies, dies_at)| Event::Pay {
                        member,
                        amount,
                        fee,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ),
            (
                2,
                (members, [1..=600_i64, 1..=600_i64])
                    .prop_map(|(member, amounts)| Event::PayTwiceAtOnce { member, amounts })
                    .boxed(),
            ),
        ];
        if drawn.deposits > 0 {
            events.push((
                2,
                (0..drawn.deposits)
                    .prop_map(|deposit| Event::DepositAgain { deposit })
                    .boxed(),
            ));
        }
        if drawn.payments > 0 {
            events.push((
                2,
                (0..drawn.payments)
                    .prop_map(|payment| Event::PayAgain { payment })
                    .boxed(),
            ));
        }
        Union::new_weighted(events).boxed()
    }

    fn apply(mut drawn: Drawn, event: &Event) -> Drawn {
        match event {
            Event::Deposit { .. } => drawn.deposits += 1,
            Event::Pay { .. } => drawn.payments += 1,
            Event::PayTwiceAtOnce { .. } => drawn.payments += 2,
            _ => {}
        }
        drawn
    }

    fn preconditions(drawn: &Drawn, event: &Event) -> bool {
        match event {
            Event::DepositAgain { deposit } => *deposit < drawn.deposits,
            Event::PayAgain { payment } => *payment < drawn.payments,
            _ => true,
        }
    }
}

#[derive(Debug)]
struct Broken {
    invariant: &'static str,
    detail: String,
}

impl fmt::Display for Broken {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(text, "{}\n{}", self.invariant, self.detail)
    }
}

fn broken(invariant: &'static str, detail: impl Into<String>) -> Result<(), Broken> {
    Err(Broken {
        invariant,
        detail: detail.into(),
    })
}

fn holds(
    invariant: &'static str,
    held: bool,
    detail: impl FnOnce() -> String,
) -> Result<(), Broken> {
    if held {
        Ok(())
    } else {
        broken(invariant, detail())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Applied,
    Refused,
    Lost,
    Other(String),
}

struct Deposit {
    id: String,
    member: usize,
    amount: i64,
    answers: Vec<Answer>,
}

struct Payment {
    id: String,
    member: usize,
    amount: i64,
    fee: i64,
    answers: Vec<Answer>,
}

fn member(index: usize) -> String {
    (FIRST_MEMBER + u64::try_from(index).unwrap()).to_string()
}

struct Stack {
    money: Money,
    failpoints: Arc<FailPointRegistry>,
}

struct Run<'a> {
    stack: &'a Stack,
    opening: Vec<i64>,
    deposits: Vec<Deposit>,
    payments: Vec<Payment>,
}

impl Stack {
    async fn start() -> Self {
        let money = Money::start().await;
        let failpoints = money.settings.failpoints.clone();
        Self { money, failpoints }
    }

    fn pool(&self) -> &PgPool {
        self.money.database.pool()
    }

    async fn starts_empty(&self, opening: &[i64]) {
        self.money
            .execute(
                "DELETE FROM review_action; DELETE FROM ledger_command; DELETE FROM account_balance; DELETE FROM account_balance_recount; DELETE FROM ledger_line; \
                 DELETE FROM ledger_fact; DELETE FROM ledger_entry; \
                 DELETE FROM outlast_outbox; DELETE FROM outlast_inbox; \
                 DELETE FROM outlast_event; DELETE FROM wallet_change; DELETE FROM wallet",
            )
            .await;
        for (index, balance) in opening.iter().enumerate() {
            let member = member(index);
            let (status, _) = self
                .money
                .post_json(
                    "/money/create-member-money",
                    &json!({ "membershipId": member }).to_string(),
                )
                .await;
            assert_eq!(status, StatusCode::OK);
            if *balance > 0 {
                self.money
                    .applied(
                        "/money/increase",
                        &format!("opening-{index}"),
                        &member,
                        *balance,
                    )
                    .await;
            }
        }
    }

    async fn dying_at<T>(&self, point: Option<&'static str>, work: impl Future<Output = T>) -> T {
        if let Some(point) = point {
            fail_parallel::cfg(self.failpoints.clone(), point, "panic").unwrap();
        }
        let done = work.await;
        if let Some(point) = point {
            fail_parallel::remove(self.failpoints.clone(), point);
        }
        done
    }

    fn deposit_request(&self, deposit: &Deposit) -> reqwest::RequestBuilder {
        self.money
            .client()
            .post(format!("{}/money/increase", self.money.service))
            .header("content-type", "application/json")
            .body(change_body(
                &deposit.id,
                &member(deposit.member),
                &deposit.amount.to_string(),
            ))
    }

    fn payment_request(&self, payment: &Payment) -> reqwest::RequestBuilder {
        self.money
            .client()
            .post(format!("{}/money/decrease", self.money.service))
            .header("content-type", "application/json")
            .body(payment_body(
                &payment.id,
                &member(payment.member),
                MERCHANT,
                payment.amount,
                &payment.fee.to_string(),
            ))
    }

    async fn sums(&self, sql: &'static str) -> Vec<(String, i64)> {
        sqlx::query_as(sql).fetch_all(self.pool()).await.unwrap()
    }

    async fn lines(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar(sql)
            .fetch_all(self.pool())
            .await
            .unwrap()
    }

    async fn conditions(&self) -> String {
        let mut text = String::new();
        for (title, sql) in [
            (
                "wallets",
                "SELECT format('member %s holds %s', membership_id, balance) FROM wallet \
                 ORDER BY membership_id",
            ),
            (
                "wallet changes",
                "SELECT format('%s %s %s of member %s is %s', request_id, change_type, amount, \
                 membership_id, status) FROM wallet_change ORDER BY requested_at, request_id",
            ),
            (
                "ledger lines",
                "SELECT format('%s: %s %s %s', entry_key, account_type, account_owner, amount) \
                 FROM ledger_line ORDER BY line_id",
            ),
        ] {
            let _ = writeln!(text, "{title}:");
            for line in self.lines(sql).await {
                let _ = writeln!(text, "  {line}");
            }
        }
        text
    }

    async fn runs(
        &self,
        drawn: &Drawn,
        events: &[Event],
        seen: Option<&AtomicUsize>,
    ) -> Result<(), Broken> {
        self.starts_empty(&drawn.opening).await;
        let mut run = Run {
            stack: self,
            opening: drawn.opening.clone(),
            deposits: Vec::new(),
            payments: Vec::new(),
        };
        let checked = async {
            run.holds_after_every_event().await?;
            for event in events {
                if let Some(seen) = seen {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
                run.applies(event).await;
                run.holds_after_every_event().await?;
            }
            run.settles().await;
            run.holds_after_every_event().await?;
            run.holds_once_settled().await
        };
        let outcome = timeout(A_CASE_ENDS_WITHIN, checked)
            .await
            .unwrap_or_else(|_| broken(A_CASE_ENDS, format!("not within {A_CASE_ENDS_WITHIN:?}")));
        for point in OF_A_REQUEST {
            fail_parallel::remove(self.failpoints.clone(), point);
        }
        match outcome {
            Ok(()) => Ok(()),
            Err(mut failure) => {
                let _ = write!(failure.detail, "\n{}", self.conditions().await);
                Err(failure)
            }
        }
    }
}

async fn answer_of(request: reqwest::RequestBuilder) -> Answer {
    let Ok(answer) = request.send().await else {
        return Answer::Lost;
    };
    let status = answer.status();
    let text = answer.text().await.unwrap_or_default();
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status == StatusCode::SERVICE_UNAVAILABLE && body["error"] == "RECORD_BUSY" {
        return Answer::Lost;
    }
    match (status, body["moneyChangingResultStatus"].as_i64()) {
        (StatusCode::OK, Some(1)) => Answer::Applied,
        (StatusCode::OK, Some(2)) => Answer::Refused,
        _ => Answer::Other(format!("{status} {text}")),
    }
}

impl Run<'_> {
    async fn deposits(&mut self, deposit: usize, copies: usize, dies_at: Option<&'static str>) {
        let stack = self.stack;
        let asked = &self.deposits[deposit];
        let answers = stack
            .dying_at(
                dies_at,
                concurrently(copies, || answer_of(stack.deposit_request(asked))),
            )
            .await;
        self.deposits[deposit].answers.extend(answers);
    }

    fn new_payment(&mut self, member: usize, amount: i64, fee: i64) -> usize {
        self.payments.push(Payment {
            id: format!("payment-{}", self.payments.len()),
            member,
            amount,
            fee,
            answers: Vec::new(),
        });
        self.payments.len() - 1
    }

    async fn pays(&mut self, payment: usize, copies: usize, dies_at: Option<&'static str>) {
        let stack = self.stack;
        let asked = &self.payments[payment];
        let answers = stack
            .dying_at(
                dies_at,
                concurrently(copies, || answer_of(stack.payment_request(asked))),
            )
            .await;
        self.payments[payment].answers.extend(answers);
    }

    async fn applies(&mut self, event: &Event) {
        let stack = self.stack;
        match *event {
            Event::Deposit {
                member,
                amount,
                copies,
                dies_at,
            } => {
                self.deposits.push(Deposit {
                    id: format!("deposit-{}", self.deposits.len()),
                    member,
                    amount,
                    answers: Vec::new(),
                });
                let copies = if dies_at.is_some() { 1 } else { copies };
                self.deposits(self.deposits.len() - 1, copies, dies_at)
                    .await;
            }
            Event::DepositAgain { deposit } => self.deposits(deposit, 1, None).await,
            Event::Pay {
                member,
                amount,
                fee,
                copies,
                dies_at,
            } => {
                let payment = self.new_payment(member, amount, fee);
                let copies = if dies_at.is_some() { 1 } else { copies };
                self.pays(payment, copies, dies_at).await;
            }
            Event::PayAgain { payment } => self.pays(payment, 1, None).await,
            Event::PayTwiceAtOnce { member, amounts } => {
                let first = self.new_payment(member, amounts[0], 0);
                let second = self.new_payment(member, amounts[1], 0);
                let (one, other) = tokio::join!(
                    answer_of(stack.payment_request(&self.payments[first])),
                    answer_of(stack.payment_request(&self.payments[second])),
                );
                self.payments[first].answers.push(one);
                self.payments[second].answers.push(other);
            }
        }
    }

    async fn settles(&mut self) {
        for deposit in 0..self.deposits.len() {
            self.deposits(deposit, 1, None).await;
        }
        for payment in 0..self.payments.len() {
            self.pays(payment, 1, None).await;
        }
    }

    async fn holds_after_every_event(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let unbalanced = stack
            .lines(
                "SELECT format('%s has debits of %s and credits of %s', entry_key, \
                 COALESCE(sum(amount) FILTER (WHERE amount > 0), 0), \
                 COALESCE(-sum(amount) FILTER (WHERE amount < 0), 0)) \
                 FROM ledger_line GROUP BY entry_key HAVING sum(amount) <> 0 ORDER BY entry_key",
            )
            .await;
        holds(EVERY_ENTRY_BALANCES, unbalanced.is_empty(), || {
            unbalanced.join("\n")
        })?;

        let apart = stack
            .lines(
                "SELECT format('member %s holds %s and the ledger says %s', w.membership_id, \
                 w.balance, l.balance) FROM wallet w CROSS JOIN LATERAL ( \
                 SELECT COALESCE(-sum(amount), 0) AS balance FROM ledger_line \
                 WHERE account_type = 'WALLET' AND account_owner = w.membership_id::text) l \
                 WHERE w.balance <> l.balance ORDER BY w.membership_id",
            )
            .await;
        holds(LEDGER_AND_WALLET_AGREE, apart.is_empty(), || {
            apart.join("\n")
        })?;

        let below = stack
            .lines(
                "SELECT format('member %s holds %s', membership_id, balance) FROM wallet \
                 WHERE balance < 0",
            )
            .await;
        holds(NEVER_BELOW_ZERO, below.is_empty(), || below.join("\n"))?;

        let accounts: BTreeMap<String, i64> = stack
            .sums("SELECT account_type, sum(amount)::bigint FROM ledger_line GROUP BY account_type")
            .await
            .into_iter()
            .collect();
        let debit = |account: &str| accounts.get(account).copied().unwrap_or_default();
        let wallets: i64 =
            sqlx::query_scalar("SELECT COALESCE(sum(balance), 0)::bigint FROM wallet")
                .fetch_one(stack.pool())
                .await
                .unwrap();
        let came_in = debit("BANK") + debit("DIRECT_TOP_UP_CLEARING");
        let fees = -debit("FEE_REVENUE");
        let in_transit = -debit("MERCHANT_PAYABLES")
            - debit("RECHARGE_SUSPENSE")
            - debit("BANK_TRANSFER_CLEARING");
        holds(
            MONEY_IS_CONSERVED,
            came_in - fees == wallets + in_transit,
            || {
                format!(
                    "in the ledger {came_in} came in net of what went out and {fees} went to \
                     fees, the wallets hold {wallets} and {in_transit} is in transit"
                )
            },
        )?;

        let debited = stack
            .sums(
                "SELECT entry_key, sum(amount)::bigint FROM ledger_line \
                 WHERE account_type = 'WALLET' AND amount > 0 GROUP BY entry_key",
            )
            .await;
        for (entry, amount) in debited {
            let asked = self.payments.iter().find(|payment| payment.id == entry);
            holds(
                NEVER_DEBITS_TWICE,
                asked.is_some_and(|payment| payment.amount == amount),
                || format!("the entry {entry} debits wallets by {amount}"),
            )?;
        }

        let credited = stack
            .sums(
                "SELECT entry_key, -sum(amount)::bigint FROM ledger_line \
                 WHERE account_type = 'WALLET' AND amount < 0 GROUP BY entry_key",
            )
            .await;
        for (entry, amount) in credited {
            let asked = self
                .deposits
                .iter()
                .map(|deposit| (deposit.id.clone(), deposit.amount))
                .chain(
                    self.opening
                        .iter()
                        .enumerate()
                        .map(|(index, opening)| (format!("opening-{index}"), *opening)),
                )
                .find(|(id, _)| *id == entry);
            holds(
                NEVER_CREDITS_TWICE,
                asked.is_some_and(|(_, asked)| asked == amount),
                || format!("the entry {entry} credits wallets by {amount}"),
            )?;
        }
        Ok(())
    }

    async fn holds_once_settled(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let mut expected = self.opening.clone();
        let mut deposited = 0;
        for deposit in &self.deposits {
            let outcomes: Vec<&Answer> = deposit
                .answers
                .iter()
                .filter(|answer| **answer != Answer::Lost)
                .collect();
            holds(
                NEVER_CREDITS_TWICE,
                !outcomes.is_empty() && outcomes.iter().all(|answer| **answer == Answer::Applied),
                || format!("{} was answered {:?}", deposit.id, deposit.answers),
            )?;
            expected[deposit.member] += deposit.amount;
            deposited += deposit.amount;
        }
        let mut payables = 0;
        let mut fees = 0;
        for payment in &self.payments {
            let outcomes: Vec<&Answer> = payment
                .answers
                .iter()
                .filter(|answer| **answer != Answer::Lost)
                .collect();
            let debited = outcomes.first() == Some(&&Answer::Applied);
            holds(
                NEVER_DEBITS_TWICE,
                !outcomes.is_empty()
                    && outcomes.iter().all(|answer| answer == &outcomes[0])
                    && !matches!(outcomes[0], Answer::Other(_)),
                || format!("{} was answered {:?}", payment.id, payment.answers),
            )?;
            if debited {
                expected[payment.member] -= payment.amount;
                payables += payment.amount - payment.fee;
                fees += payment.fee;
            }
        }
        let mut wallets = 0;
        for (index, expected) in expected.iter().enumerate() {
            let balance = stack.money.balance_of(&member(index)).await;
            wallets += balance;
            holds(NEVER_DEBITS_TWICE, balance == *expected, || {
                format!(
                    "member {} holds {balance}, and {expected} is the opening balance plus the \
                     deposits minus the payments that were answered as debited",
                    member(index)
                )
            })?;
        }

        let opened: i64 = self.opening.iter().sum();
        holds(
            MONEY_IS_CONSERVED,
            opened + deposited - fees == wallets + payables,
            || {
                format!(
                    "{opened} was there at the start, {deposited} was deposited and {fees} went \
                     to fees, while the wallets hold {wallets} and the merchants are owed \
                     {payables}"
                )
            },
        )?;

        let (status, mismatches) = stack.money.get("/ledger/wallet-events/mismatches").await;
        holds(
            EVENTS_ADD_UP,
            status == StatusCode::OK && mismatches["mismatchedWalletCount"] == 0,
            || format!("{status} {mismatches}"),
        )
    }
}

fn config() -> Config {
    let mut config = Config {
        failure_persistence: None,
        ..Config::default()
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = CASES;
    }
    if std::env::var_os("PROPTEST_MAX_SHRINK_ITERS").is_none() {
        config.max_shrink_iters = SHRINKS;
    }
    if config.rng_seed == RngSeed::Random {
        config.rng_seed = RngSeed::Fixed(Uuid::new_v4().as_u64_pair().0);
    }
    config
}

#[test]
fn any_order_of_deposits_payments_repeats_and_crashes_keeps_the_money_right() {
    let config = config();
    let again = format!(
        "PROPTEST_RNG_SEED={} PROPTEST_CASES={} cargo test -p money-service --test orders_of_events",
        config.rng_seed, config.cases
    );
    let runtime = Runtime::new().unwrap();
    let stack = runtime.block_on(Stack::start());
    let outcome = TestRunner::new(config).run(
        &Orders::sequential_strategy(1..=MOST_EVENTS),
        |(drawn, events, seen)| {
            runtime
                .block_on(stack.runs(&drawn, &events, seen.as_deref()))
                .map_err(|failure| TestCaseError::fail(failure.to_string()))
        },
    );
    runtime.block_on(async move { drop(stack) });
    match outcome {
        Ok(()) => {}
        Err(TestError::Fail(reason, (drawn, events, _))) => {
            let mut order = String::new();
            for (index, event) in events.iter().enumerate() {
                let _ = writeln!(order, "  {}. {event:?}", index + 1);
            }
            panic!(
                "An order of events broke an invariant: {reason}\n\
                 The shortest order that breaks it, with opening balances of {:?}:\n{order}\
                 Run it again with: {again}",
                drawn.opening
            );
        }
        Err(TestError::Abort(reason)) => panic!("{reason}\nRun it again with: {again}"),
    }
}
