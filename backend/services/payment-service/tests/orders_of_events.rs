mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Write as _},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_business_zone::banking_day_after;
use jaypay_common::{
    database::Database,
    flow::{FlowEvents, WaitingSteps},
    metrics::Metrics,
    server::App,
};
use payment_service::{
    Neighbours, Payments, Settlement,
    failpoints::{
        FailPointRegistry, OF_A_BATCH, OF_A_REFUND, OF_A_REFUND_SWEEP, OF_A_REQUEST,
        OF_A_REVIEW_RETRY, OF_A_SWEEP,
    },
};
use proptest::{
    prelude::*,
    sample::select,
    strategy::Union,
    test_runner::{Config, RngSeed, TestCaseError, TestError, TestRunner},
};
use proptest_state_machine::ReferenceStateMachine;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{
    Postgres, TEST_SWEEP,
    money::{BALANCED, Money},
    payment as payment_body, serve, test_policy, url,
};
use time::{Date, Month};
use tokio::{runtime::Runtime, sync::watch, task::JoinError, time::timeout};
use uuid::Uuid;

const CASES: u32 = 128;
const SHRINKS: u32 = 300;
const MOST_EVENTS: usize = 30;
const PAYERS: usize = 2;
const MERCHANTS: usize = 2;
const FIRST_PAYER: i64 = 100_000_000_001;
const FIRST_MERCHANT: i64 = 900_000_000_001;
const FEE_RATES_THAT_LEAVE_A_PAYOUT: [i64; 6] = [0, 1, 250, 300, 333, 1000];
const RUNS_TO_SETTLE: usize = 3;
const NOTHING_JOURNALLED: u64 = 100;
const STAFF: &str = "operator-1";
const A_CASE_ENDS_WITHIN: Duration = Duration::from_secs(120);

const DEBITED_AT_MOST_ONCE: &str = "the payer is debited at most once per payment, by its price";
const PAID_OUT_AT_MOST_ONCE: &str = "a payout lands at the bank at most once per payment, over all the batches that took it, and a batch lands at most once, by the sum of the stored payouts of its payments, for the merchant and on the account the ledger made it for";
const FEE_AND_PAYOUT_ADD_UP: &str =
    "the fee and the payout of every payment add up to the price that was asked";
const NO_BATCH_AFTER_AN_UNANSWERED_ONE: &str = "a payment is taken into another batch only after the bank refused the batch that held it without moving the money";
const PAYOUT_STOP_HOLDS: &str = "no batch goes to the bank while a payout stop is in force, and no batch is made while a payout stop is in force or the ledger is off or unread";
const SWITCHED_OFF_IS_NOT_PAID: &str = "no batch is made for a merchant that was switched off before the run read its list, and none of its batches goes to the bank";
const STATUS_AND_MONEY_AGREE: &str = "the status of a payment agrees with the money: a payout lands only after the ledger recorded it, a batch is kept as moved or refused only as the bank acted, SETTLED has one landed and confirmed payout in a batch kept as moved, PAID has a debit and at most one landed payout, REQUESTED has no payout, FAILED has neither a debit nor a payout";
const MONEY_IS_CONSERVED: &str = "money is conserved: what the payers were debited and not refunded equals the payouts that landed, the fees and the payouts still owed, less what the merchants owe for refunds after their payouts";
const ANSWERS_STAY_TRUE: &str = "an answer about a payment stays true";
const EVERY_PAYMENT_ENDS: &str =
    "every payment ends as FAILED or SETTLED, or waits where a person finds it";
const REFUNDED_WITHIN_THE_PAYMENT: &str = "the refunds of a payment add up to at most its price and its fee, each reaches the payer once and only through the ledger, a refund after the payout is owed by the merchant and a payout keeps back no more than the merchant owes, and a refund the ledger recorded is never refused";
const A_STEP_IS_PUBLISHED_ONCE: &str = "the flow of a payment holds its accepted request, the debit of its payer and its payout at most once, and the start of its settlement at most once for each batch that took it";
const NO_REFUSAL_IS_PUBLISHED: &str = "the flow of a payment holds no refused payout, because the payments of a refused batch stay paid for the next batch";
const SETTLING_AGAIN_MOVES_NO_MONEY: &str =
    "settling a payment again that the ledger refused sends nothing to the bank";
const NO_WORKER_PANICS: &str = "a worker without a fail point does not panic";
const A_CASE_ENDS: &str = "an order of events ends";
const EVERY_MERCHANT_RECONCILES: &str = "once every payment ended, the payments of every merchant reconcile with the ledger and the payouts, and no mismatch stays open";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Answering {
    #[default]
    Answers,
    DoesNotAnswer,
    LosesTheAnswer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Recording {
    #[default]
    Answers,
    DoesNotAnswer,
    LosesTheAnswer,
    Refuses,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Confirming {
    #[default]
    AtOnce,
    Later,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Transferring {
    #[default]
    Confirms,
    Refuses,
    Processes,
    DoesNotAnswer,
    LosesTheAnswer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Inquiring {
    #[default]
    Answers,
    DoesNotAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Landed,
    Refused,
    Processing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Told {
    Open,
    Moved,
    Refused,
}

impl Told {
    fn state(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Moved => "MOVED",
            Self::Refused => "REFUSED",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reconciling {
    #[default]
    Balanced,
    Off,
    DoesNotAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    BeforeTheBankActs,
    AfterTheBankActs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meanwhile {
    AnotherRunSettles,
    EveryMerchantChangesItsAccountAndAnotherRunSettles,
    EveryMerchantIsSwitchedOff,
    EveryPaymentIsRefunded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Debit {
    payer: String,
    merchant: String,
    amount: i64,
    fee: i64,
    applied: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Recorded {
    debit: String,
    merchant: String,
    amount: i64,
    offset: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Refunded {
    payment: String,
    debit: String,
    payer: String,
    merchant: String,
    amount: i64,
    fee: i64,
    after_payout: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Batch {
    merchant: String,
    account: String,
    day: String,
    amount: i64,
    payments: Vec<String>,
    made: usize,
    told: Told,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Transfer {
    account: String,
    amount: i64,
    outcome: Outcome,
}

#[derive(Clone, Debug)]
struct Landing {
    id: String,
    account: String,
    amount: i64,
}

#[derive(Clone, Default)]
struct Books {
    debiting: Answering,
    recording: Recording,
    confirming: Confirming,
    refunding: Answering,
    transferring: Transferring,
    inquiring: Inquiring,
    reconciling: Reconciling,
    balances: BTreeMap<String, i64>,
    accounts: BTreeMap<String, u32>,
    debits: BTreeMap<String, Debit>,
    recorded: BTreeMap<String, Recorded>,
    refused: BTreeSet<String>,
    batches: BTreeMap<String, Batch>,
    confirmed: BTreeSet<String>,
    refunds: BTreeMap<String, Refunded>,
    transfers: BTreeMap<String, Transfer>,
    landings: Vec<Landing>,
    asked: Vec<String>,
    wallet_complaints: Vec<String>,
    ledger_complaints: Vec<String>,
    refund_complaints: Vec<String>,
    bank_complaints: Vec<String>,
}

impl Books {
    fn debit(&mut self, id: &str, asked: Debit) -> Option<bool> {
        if let Some(first) = self.debits.get(id) {
            let same = Debit {
                applied: first.applied,
                ..asked.clone()
            };
            if *first != same {
                self.wallet_complaints
                    .push(format!("{id} was asked as {asked:?} after {first:?}"));
                return None;
            }
            return Some(first.applied);
        }
        let applied = match self.balances.get_mut(&asked.payer) {
            Some(balance) if *balance >= asked.amount => {
                *balance -= asked.amount;
                true
            }
            _ => false,
        };
        self.debits
            .insert(id.to_owned(), Debit { applied, ..asked });
        Some(applied)
    }

    fn receivable_of(&self, merchant: &str) -> i64 {
        self.refunds
            .values()
            .filter(|refund| refund.after_payout && refund.merchant == merchant)
            .map(|refund| refund.amount - refund.fee)
            .sum::<i64>()
            - self
                .recorded
                .values()
                .filter(|recorded| recorded.merchant == merchant)
                .map(|recorded| recorded.offset)
                .sum::<i64>()
    }

    fn stale_quote(&self, asked: &Recorded) -> bool {
        let Some(debit) = self.debits.get(&asked.debit) else {
            return false;
        };
        let original = debit.amount - debit.fee;
        let returned: i64 = self
            .refunds
            .values()
            .filter(|refund| refund.debit == asked.debit && !refund.after_payout)
            .map(|refund| refund.amount - refund.fee)
            .sum();
        debit.applied
            && debit.merchant == asked.merchant
            && asked.amount <= original
            && asked.amount > original - returned
    }

    fn record(&mut self, payment: &str, asked: Recorded) -> bool {
        if !self.recorded.contains_key(payment)
            && (asked.offset < 0
                || asked.offset > asked.amount
                || asked.offset > self.receivable_of(&asked.merchant))
        {
            self.refund_complaints.push(format!(
                "the payout of payment {payment} keeps back {} while merchant {} owes {}",
                asked.offset,
                asked.merchant,
                self.receivable_of(&asked.merchant)
            ));
            return false;
        }
        match self.recorded.get(payment) {
            Some(first) if *first != asked => {
                self.ledger_complaints.push(format!(
                    "the payout of payment {payment} was recorded as {asked:?} after {first:?}"
                ));
                false
            }
            Some(_) => true,
            None => {
                if !self
                    .debits
                    .get(&asked.debit)
                    .is_some_and(|debit| debit.applied)
                {
                    self.ledger_complaints.push(format!(
                        "the payout of payment {payment} was recorded and its debit {} never took the money",
                        asked.debit
                    ));
                }
                self.recorded.insert(payment.to_owned(), asked);
                true
            }
        }
    }

    fn refund(&mut self, key: &str, asked: Refunded) -> Result<bool, &'static str> {
        if let Some(first) = self.refunds.get(key) {
            let same = Refunded {
                after_payout: first.after_payout,
                ..asked.clone()
            };
            if *first == same {
                return Ok(first.after_payout);
            }
            self.refund_complaints
                .push(format!("{key} was asked as {asked:?} after {first:?}"));
            return Err("REFUND_RECORDED_OTHERWISE");
        }
        let Some(debit) = self
            .debits
            .get(&asked.debit)
            .filter(|debit| debit.applied)
            .cloned()
        else {
            self.refund_complaints.push(format!(
                "{key} names the debit {}, which took no money",
                asked.debit
            ));
            return Err("PAYMENT_DEBIT_NOT_IN_LEDGER");
        };
        let (amount, fee) = self
            .refunds
            .values()
            .filter(|refund| refund.payment == asked.payment)
            .fold((asked.amount, asked.fee), |(amount, fee), refund| {
                (amount + refund.amount, fee + refund.fee)
            });
        if debit.payer != asked.payer
            || debit.merchant != asked.merchant
            || asked.amount < 1
            || asked.fee < 0
            || asked.fee > asked.amount
            || amount > debit.amount
            || fee > debit.fee
        {
            self.refund_complaints.push(format!(
                "{key} was asked as {asked:?}, which the debit {debit:?} does not cover"
            ));
            return Err("REFUND_OVER_THE_PAYMENT");
        }
        *self.balances.entry(asked.payer.clone()).or_default() += asked.amount;
        let after_payout = self.recorded.contains_key(&asked.payment);
        self.refunds.insert(
            key.to_owned(),
            Refunded {
                after_payout,
                ..asked
            },
        );
        Ok(after_payout)
    }

    fn refunded_to(&self, payment: i64) -> (i64, i64) {
        let payment = payment.to_string();
        self.refunds
            .values()
            .filter(|refund| refund.payment == payment)
            .fold((0, 0), |(amount, fee), refund| {
                (amount + refund.amount, fee + refund.fee)
            })
    }

    fn payout_recorded(&mut self, merchant: &str, term: &Value) -> Value {
        let payment = text(&term["paymentId"]);
        let asked = Recorded {
            debit: text(&term["debitRequestId"]),
            merchant: merchant.to_owned(),
            amount: term["amount"].as_i64().unwrap_or_default(),
            offset: term["offset"].as_i64().unwrap_or_default(),
        };
        let before = self.recorded.contains_key(&payment);
        let error = if self.recording == Recording::Refuses && !before {
            self.refused.insert(payment.clone());
            Some("NO_BANK_ACCOUNT")
        } else if asked.amount < 1 {
            Some("INVALID_AMOUNT")
        } else if asked.offset < 0 || asked.offset > asked.amount {
            Some("INVALID_OFFSET")
        } else if !before && self.stale_quote(&asked) {
            Some("PAYOUT_QUOTE_STALE")
        } else if !self.record(&payment, asked) {
            Some("PAYOUT_RECORDED_OTHERWISE")
        } else {
            None
        };
        if let Some(error) = error {
            return json!({"paymentId": payment, "error": error});
        }
        let kept = &self.recorded[&payment];
        json!({
            "paymentId": payment,
            "recorded": if before { "BEFORE" } else { "NOW" },
            "entryKey": format!("payout:{payment}"),
            "debitRequestId": kept.debit,
            "merchantId": kept.merchant,
            "currency": "KRW",
            "amount": kept.amount,
            "owed": kept.amount,
            "offset": kept.offset,
            "sent": kept.amount - kept.offset,
            "controlRevision": null,
        })
    }

    fn account_of(&self, merchant: &str) -> String {
        (self.accounts.get(merchant).copied().unwrap_or_default() + 1).to_string()
    }

    fn in_a_batch_that_counts(&self, payment: &str) -> bool {
        self.batches.values().any(|batch| {
            batch.told != Told::Refused && batch.payments.iter().any(|taken| taken == payment)
        })
    }

    fn shown(&self, id: &str) -> Option<Value> {
        let batch = self.batches.get(id)?;
        let moved = batch.told == Told::Moved;
        let confirmed = moved
            && batch
                .payments
                .iter()
                .all(|payment| self.confirmed.contains(payment));
        Some(json!({
            "batchId": id,
            "merchantId": batch.merchant,
            "currency": "KRW",
            "payoutDay": batch.day,
            "amount": batch.amount,
            "payments": batch.payments.len(),
            "madeAt": format!("2027-01-01T00:{:02}:{:02}Z", batch.made / 60 % 60, batch.made % 60),
            "state": batch.told.state(),
            "transactionNumber": moved.then(|| (batch.made + 1).to_string()),
            "returnNumber": null,
            "held": null,
            "work": if confirmed {
                json!([{"kind": "CONFIRMATION", "state": "DONE"}])
            } else {
                json!([])
            },
        }))
    }

    fn page(&self, id: &str) -> Option<Value> {
        let payments: Vec<Value> = self
            .batches
            .get(id)?
            .payments
            .iter()
            .map(|payment| json!({ "paymentId": payment }))
            .collect();
        Some(json!({"batch": self.shown(id)?, "payments": payments, "next": null}))
    }

    fn batch_that_answers(&self, merchant: &str, day: &str) -> Option<Value> {
        let of_the_merchant = || {
            self.batches
                .iter()
                .filter(|(_, batch)| batch.merchant == merchant)
        };
        let open = of_the_merchant()
            .find(|(_, batch)| batch.told == Told::Open)
            .map(|(id, _)| ("OPEN_BATCH", id));
        let of_the_day = of_the_merchant()
            .find(|(_, batch)| batch.day == day)
            .map(|(id, _)| ("BATCH_OF_THE_DAY", id));
        let (decision, id) = open.or(of_the_day)?;
        Some(json!({"decision": decision, "batch": self.shown(id)?}))
    }

    fn makes_a_batch(&mut self, merchant: &str, day: &str, account: &str) -> Value {
        let mut payments: Vec<(i64, i64)> = self
            .recorded
            .iter()
            .filter(|(payment, recorded)| {
                recorded.merchant == merchant && !self.in_a_batch_that_counts(payment)
            })
            .filter_map(|(payment, recorded)| {
                Some((payment.parse().ok()?, recorded.amount - recorded.offset))
            })
            .filter(|(_, sent)| *sent > 0)
            .collect();
        payments.sort_unstable();
        if payments.is_empty() {
            return json!({"decision": "NOTHING_TO_SEND"});
        }
        let designated = self.account_of(merchant);
        if account != designated {
            self.ledger_complaints.push(format!(
                "a batch of merchant {merchant} was asked for the account {account}, and its payout account is {designated}"
            ));
        }
        let id = Uuid::now_v7().to_string();
        self.batches.insert(
            id.clone(),
            Batch {
                merchant: merchant.to_owned(),
                account: account.to_owned(),
                day: day.to_owned(),
                amount: payments.iter().map(|(_, sent)| sent).sum(),
                payments: payments
                    .iter()
                    .map(|(payment, _)| payment.to_string())
                    .collect(),
                made: self.batches.len(),
                told: Told::Open,
            },
        );
        json!({"decision": "BATCH_OF_THE_DAY", "batch": self.shown(&id)})
    }

    fn the_bank_takes(&mut self, id: &str, merchant: &str, amount: i64) {
        let Some(batch) = self.batches.get(id) else {
            self.bank_complaints.push(format!(
                "the bank was asked to send the batch {id}, which the ledger did not make"
            ));
            return;
        };
        if batch.merchant != merchant || batch.amount != amount {
            self.bank_complaints.push(format!(
                "the bank was asked to send the batch {id} to {merchant} by {amount}, and the ledger made it as {batch:?}"
            ));
            return;
        }
        if batch.told != Told::Open || self.transfers.contains_key(id) {
            return;
        }
        let outcome = match self.transferring {
            Transferring::Refuses => Outcome::Refused,
            Transferring::Processes => Outcome::Processing,
            _ => Outcome::Landed,
        };
        let (account, amount) = (batch.account.clone(), batch.amount);
        self.transfers.insert(
            id.to_owned(),
            Transfer {
                account: account.clone(),
                amount,
                outcome,
            },
        );
        if outcome == Outcome::Landed {
            self.lands(id, &account, amount);
        }
    }

    fn the_ledger_learns_of(&mut self, id: &str) {
        let Some(outcome) = self.transfers.get(id).map(|transfer| transfer.outcome) else {
            return;
        };
        let Some(batch) = self
            .batches
            .get_mut(id)
            .filter(|batch| batch.told == Told::Open)
        else {
            return;
        };
        match outcome {
            Outcome::Landed => {
                batch.told = Told::Moved;
                if self.confirming == Confirming::AtOnce {
                    self.confirmed.extend(batch.payments.iter().cloned());
                }
            }
            Outcome::Refused => batch.told = Told::Refused,
            Outcome::Processing => {}
        }
    }

    fn confirms_what_moved(&mut self) {
        for batch in self.batches.values() {
            if batch.told == Told::Moved {
                self.confirmed.extend(batch.payments.iter().cloned());
            }
        }
    }

    fn lands(&mut self, id: &str, account: &str, amount: i64) {
        self.landings.push(Landing {
            id: id.to_owned(),
            account: account.to_owned(),
            amount,
        });
    }

    fn finishes_processing(&mut self) {
        let processing: Vec<(String, String, i64)> = self
            .transfers
            .iter_mut()
            .filter(|(_, transfer)| transfer.outcome == Outcome::Processing)
            .map(|(id, transfer)| {
                transfer.outcome = Outcome::Landed;
                (id.clone(), transfer.account.clone(), transfer.amount)
            })
            .collect();
        for (id, account, amount) in processing {
            self.lands(&id, &account, amount);
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Gate {
    armed: Option<Held>,
    parked: bool,
}

#[derive(Clone)]
struct World {
    books: Arc<Mutex<Books>>,
    gate: watch::Sender<Gate>,
    money: Arc<Money>,
}

impl World {
    fn beside(money: Arc<Money>) -> Self {
        Self {
            books: Arc::default(),
            gate: watch::Sender::new(Gate::default()),
            money,
        }
    }

    async fn the_payout_control_follows_the_ledger(&self) {
        match self.with(|books| books.reconciling) {
            Reconciling::Balanced => self.money.the_ledger_is(true).await,
            Reconciling::Off => self.money.the_ledger_is(false).await,
            Reconciling::DoesNotAnswer => {}
        }
    }

    async fn start(&self) -> jaypay_common::http_client::Url {
        url(serve(
            Router::new()
                .route("/memberships/{member}", get(membership))
                .route("/money/decrease", post(decrease))
                .route("/ledger/payout-batches/payouts", post(record_payouts))
                .route("/ledger/payout-batches/readiness", post(batch_readiness))
                .route("/ledger/payout-batches", post(make_batch))
                .route("/ledger/payout-batches/{batch}", get(read_batch))
                .route("/ledger/payment-entries", get(journal))
                .route("/ledger/refund-decisions", post(record_refund))
                .route("/ledger/reconciliation", get(reconciliation))
                .route("/ledger/merchants", get(merchant_ledgers))
                .route("/banking/account/{member}", get(account))
                .route("/banking/info", post(account_confirmed))
                .route("/banking/payout-accounts/{member}", get(payout_account))
                .route("/banking/payout-batches/prepare", post(prepare_batch))
                .route("/banking/payout-batches/inquire", post(inquire_batch))
                .with_state(self.clone())
                .merge(self.money.routes()),
        )
        .await)
    }

    fn with<T>(&self, read: impl FnOnce(&mut Books) -> T) -> T {
        read(&mut self.books.lock().unwrap())
    }

    fn opens_again(&self, opening: &[i64]) {
        self.with(|books| {
            *books = Books {
                balances: opening
                    .iter()
                    .enumerate()
                    .map(|(index, balance)| (payer(index).to_string(), *balance))
                    .collect(),
                ..Books::default()
            };
        });
        self.gate.send_replace(Gate::default());
    }

    fn answers_again(&self) {
        self.with(|books| {
            books.debiting = Answering::Answers;
            books.recording = Recording::Answers;
            books.confirming = Confirming::AtOnce;
            books.refunding = Answering::Answers;
            books.transferring = Transferring::Confirms;
            books.inquiring = Inquiring::Answers;
            books.reconciling = Reconciling::Balanced;
            books.finishes_processing();
            books.confirms_what_moved();
        });
    }

    fn a_merchant_changes_its_account(&self, merchant: usize) {
        self.with(|books| {
            *books
                .accounts
                .entry(self::merchant(merchant).to_string())
                .or_default() += 1;
        });
    }

    fn sent(&self) -> usize {
        self.with(|books| books.asked.len())
    }

    fn made(&self) -> usize {
        self.with(|books| books.batches.len())
    }

    fn holds_the_next_call(&self, held: Held) {
        self.gate.send_replace(Gate {
            armed: Some(held),
            parked: false,
        });
    }

    fn holds_no_call(&self) {
        self.gate.send_modify(|gate| gate.armed = None);
    }

    fn lets_go(&self) {
        self.gate.send_replace(Gate::default());
    }

    async fn holds_a_call(&self) {
        let _ = self.gate.subscribe().wait_for(|gate| gate.parked).await;
    }

    async fn park(&self, at: Held) {
        let parked = self.gate.send_if_modified(|gate| {
            let here = gate.armed == Some(at) && !gate.parked;
            if here {
                *gate = Gate {
                    armed: None,
                    parked: true,
                };
            }
            here
        });
        if parked {
            let _ = self.gate.subscribe().wait_for(|gate| !gate.parked).await;
        }
    }
}

fn unavailable() -> Response {
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

async fn membership(Path(member): Path<String>) -> Response {
    let corporate = member
        .parse::<i64>()
        .is_ok_and(|number| number >= FIRST_MERCHANT);
    Json(json!({
        "membershipId": member,
        "name": "Member",
        "email": "member@example.com",
        "address": "Seocho",
        "valid": true,
        "corp": corporate,
    }))
    .into_response()
}

async fn decrease(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let id = text(&request["requestId"]);
    let amount = request["amount"].as_i64().unwrap_or_default();
    let asked = Debit {
        payer: text(&request["targetMembershipId"]),
        merchant: text(&request["merchantId"]),
        amount,
        fee: request["fee"].as_i64().unwrap_or_default(),
        applied: false,
    };
    world.with(|books| {
        if books.debiting == Answering::DoesNotAnswer {
            return unavailable();
        }
        let applied = books.debit(&id, asked);
        if books.debiting == Answering::LosesTheAnswer {
            return unavailable();
        }
        match applied {
            Some(applied) => Json(json!({
                "moneyChangingRequestId": id,
                "moneyChangingType": 2,
                "moneyChangingResultStatus": if applied { 1 } else { 2 },
                "amount": amount,
            }))
            .into_response(),
            None => refused(StatusCode::CONFLICT, "REQUEST_ID_REUSED"),
        }
    })
}

async fn record_payouts(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let merchant = text(&request["merchantId"]);
    let terms = request["payments"].as_array().cloned().unwrap_or_default();
    world.with(|books| {
        if books.recording == Recording::DoesNotAnswer {
            return unavailable();
        }
        let payments: Vec<Value> = terms
            .iter()
            .map(|term| books.payout_recorded(&merchant, term))
            .collect();
        if books.recording == Recording::LosesTheAnswer {
            return unavailable();
        }
        Json(json!({"merchantId": merchant, "payments": payments})).into_response()
    })
}

async fn batch_readiness(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let merchant = text(&request["merchantId"]);
    let day = text(&request["payoutDay"]);
    world.with(|books| {
        if books.recording == Recording::DoesNotAnswer {
            return unavailable();
        }
        Json(
            books
                .batch_that_answers(&merchant, &day)
                .unwrap_or_else(|| json!({"decision": "READY"})),
        )
        .into_response()
    })
}

async fn make_batch(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let merchant = text(&request["merchantId"]);
    let day = text(&request["payoutDay"]);
    let account = text(&request["accountId"]);
    world.with(|books| {
        if books.recording == Recording::DoesNotAnswer {
            return unavailable();
        }
        let answer = books
            .batch_that_answers(&merchant, &day)
            .unwrap_or_else(|| books.makes_a_batch(&merchant, &day, &account));
        if books.recording == Recording::LosesTheAnswer {
            return unavailable();
        }
        Json(answer).into_response()
    })
}

async fn read_batch(State(world): State<World>, Path(batch): Path<String>) -> Response {
    world.with(|books| {
        if books.recording == Recording::DoesNotAnswer {
            return unavailable();
        }
        match books.page(&batch) {
            Some(page) => Json(page).into_response(),
            None => refused(StatusCode::NOT_FOUND, "NO_BATCH"),
        }
    })
}

async fn journal(
    State(world): State<World>,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    if world.with(|books| books.recording == Recording::DoesNotAnswer) {
        return unavailable();
    }
    let place = |name: &str| {
        asked
            .iter()
            .find(|(asked, _)| asked == name)
            .map(|(_, value)| value.clone())
    };
    let until = place("until")
        .and_then(|until| until.parse::<u64>().ok())
        .unwrap_or(NOTHING_JOURNALLED);
    Json(json!({
        "entries": [],
        "refundEntries": [],
        "payoutEntries": [],
        "ofAnotherFlow": 0,
        "after": place("after"),
        "until": until.to_string(),
        "next": null,
        "read": 0,
        "counted": 0,
        "countedOfPayments": 0,
        "countedOfRefunds": 0,
        "watermark": until.max(NOTHING_JOURNALLED).to_string(),
        "incarnation": null,
        "entriesWithoutATransactionId": false,
    }))
    .into_response()
}

async fn record_refund(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let payment = text(&request["paymentId"]);
    let refund = text(&request["refundId"]);
    let key = format!("refund:{payment}:{refund}");
    let asked = Refunded {
        payment: payment.clone(),
        debit: text(&request["debitRequestId"]),
        payer: text(&request["payerId"]),
        merchant: text(&request["merchantId"]),
        amount: request["amount"].as_i64().unwrap_or_default(),
        fee: request["fee"].as_i64().unwrap_or_default(),
        after_payout: false,
    };
    world.with(|books| {
        if books.refunding == Answering::DoesNotAnswer {
            return unavailable();
        }
        let recorded = books.refund(&key, asked.clone());
        if books.refunding == Answering::LosesTheAnswer {
            return unavailable();
        }
        match recorded {
            Ok(after_payout) => Json(json!({
                "paymentId": payment,
                "refundId": refund,
                "entryKey": key,
                "amount": asked.amount,
                "fee": asked.fee,
                "afterPayout": after_payout,
            }))
            .into_response(),
            Err(error) => refused(StatusCode::CONFLICT, error),
        }
    })
}

async fn reconciliation(State(world): State<World>) -> Response {
    let difference = match world.with(|books| books.reconciling) {
        Reconciling::Balanced => 0,
        Reconciling::Off => 5,
        Reconciling::DoesNotAnswer => return unavailable(),
    };
    world.the_payout_control_follows_the_ledger().await;
    if difference != 0 {
        world.money.reconciles().await;
    }
    Json(json!({
        "difference": difference,
        "unbalancedEntries": 0,
        "mismatchedWalletCount": 0,
    }))
    .into_response()
}

fn payment_of(key: &str) -> Option<i64> {
    key.strip_prefix("payment-")
        .and_then(|rest| rest.strip_suffix("-decrease"))
        .unwrap_or(key)
        .parse()
        .ok()
}

async fn merchant_ledgers(
    State(world): State<World>,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let up_to = asked
        .iter()
        .find(|(name, _)| name == "upTo")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .unwrap_or(i64::MAX);
    let counted = |key: &str| payment_of(key).is_none_or(|payment| payment <= up_to);
    world.with(|books| {
        if books.reconciling == Reconciling::DoesNotAnswer {
            return unavailable();
        }
        let mut fee_revenue = 0;
        let mut merchants: BTreeMap<String, [i64; 5]> = BTreeMap::new();
        for (key, debit) in &books.debits {
            if debit.applied && counted(key) {
                fee_revenue += debit.fee;
                merchants.entry(debit.merchant.clone()).or_default()[0] += debit.amount - debit.fee;
            }
        }
        for (payment, recorded) in &books.recorded {
            if counted(payment) {
                let held = merchants.entry(recorded.merchant.clone()).or_default();
                held[0] -= recorded.amount;
                held[4] -= recorded.offset;
                if books.confirmed.contains(payment) {
                    held[2] += recorded.amount - recorded.offset;
                } else {
                    held[1] += recorded.amount - recorded.offset;
                }
            }
        }
        for refund in books.refunds.values() {
            if counted(&refund.payment) {
                fee_revenue -= refund.fee;
                let held = merchants.entry(refund.merchant.clone()).or_default();
                if refund.after_payout {
                    held[4] += refund.amount - refund.fee;
                } else {
                    held[0] -= refund.amount - refund.fee;
                }
                if refund.amount > refund.fee {
                    held[3] += 1;
                }
            }
        }
        Json(json!({
            "feeRevenue": fee_revenue,
            "merchants": merchants
                .iter()
                .map(|(merchant, [payables, open, confirmed, refunds, receivable])| json!({
                    "merchantId": merchant,
                    "payables": payables,
                    "openPayouts": open,
                    "confirmedPayouts": confirmed,
                    "refunds": refunds,
                    "receivable": receivable,
                }))
                .collect::<Vec<_>>(),
            "nextAfter": null,
        }))
        .into_response()
    })
}

async fn account(Path(member): Path<String>) -> Response {
    Json(json!({
        "registeredBankAccountId": "1",
        "membershipId": member,
        "bankName": "jay-bank",
        "bankAccountNumber": format!("{member}-0"),
        "linkedStatusIsValid": true,
    }))
    .into_response()
}

async fn account_confirmed() -> Response {
    Json(json!({ "valid": true, "holderConfirmed": true })).into_response()
}

async fn payout_account(State(world): State<World>, Path(member): Path<String>) -> Response {
    let account = world.with(|books| books.account_of(&member));
    Json(json!({
        "merchantId": member,
        "accountId": account,
        "revision": 1,
        "designatedAt": "2026-01-05T00:00:00Z",
        "eligibleAt": "2026-01-07T00:00:00Z",
    }))
    .into_response()
}

async fn prepare_batch(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let id = text(&request["batchId"]);
    let merchant = text(&request["merchantId"]);
    let amount = request["amount"].as_i64().unwrap_or_default();
    world.with(|books| books.asked.push(id.clone()));
    world.park(Held::BeforeTheBankActs).await;
    let transferring = world.with(|books| books.transferring);
    if transferring == Transferring::DoesNotAnswer {
        return unavailable();
    }
    world.with(|books| books.the_bank_takes(&id, &merchant, amount));
    world.park(Held::AfterTheBankActs).await;
    if transferring == Transferring::LosesTheAnswer {
        return unavailable();
    }
    world.with(|books| books.the_ledger_learns_of(&id));
    StatusCode::ACCEPTED.into_response()
}

async fn inquire_batch(State(world): State<World>, Json(request): Json<Value>) -> Response {
    let id = text(&request["batchId"]);
    world.with(|books| {
        if books.inquiring == Inquiring::DoesNotAnswer {
            return unavailable();
        }
        books.the_ledger_learns_of(&id);
        StatusCode::ACCEPTED.into_response()
    })
}

#[derive(Clone, Debug)]
enum Event {
    Pay {
        payer: usize,
        merchant: usize,
        price: i64,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    PayAgain {
        payment: usize,
    },
    PayTwiceAtOnce {
        payer: usize,
        merchants: [usize; 2],
        prices: [i64; 2],
    },
    WalletIsToppedUp {
        payer: usize,
        amount: i64,
    },
    MoneyDebits(Answering),
    Sweeps {
        at_once: usize,
    },
    SweepDies {
        at: &'static str,
    },
    OperatorRetries {
        payment: usize,
        dies_at: Option<&'static str>,
    },
    OperatorSettlesAgain {
        payment: usize,
    },
    Settles {
        runs: usize,
        on_the_next_payout_day: bool,
    },
    SettlementDies {
        at: &'static str,
        passes_first: usize,
        on_the_next_payout_day: bool,
    },
    RunStalls {
        held: Held,
        meanwhile: Meanwhile,
    },
    BankTransfers(Transferring),
    BankAnswersInquiries(Inquiring),
    BankFinishesProcessing,
    LedgerRecords(Recording),
    LedgerConfirms(Confirming),
    LedgerReconciles(Reconciling),
    AdminLiftsTheStop,
    MerchantChangesItsAccount {
        merchant: usize,
    },
    MerchantIsSwitched {
        merchant: usize,
        on: bool,
        fee_rate: i64,
    },
    StaffRefund {
        payment: usize,
        amount: Option<i64>,
        copies: usize,
        dies_at: Option<&'static str>,
    },
    LedgerRefunds(Answering),
    RefundsAreSwept {
        dies_at: Option<&'static str>,
    },
}

#[derive(Clone, Debug)]
struct Drawn {
    opening: Vec<i64>,
    payments: usize,
}

struct Orders;

fn death_at(points: &'static [&'static str]) -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        5 => Just(None),
        1 => select(points).prop_map(Some),
    ]
}

fn answering() -> impl Strategy<Value = Answering> {
    select(vec![
        Answering::Answers,
        Answering::DoesNotAnswer,
        Answering::LosesTheAnswer,
    ])
}

fn recording() -> impl Strategy<Value = Recording> {
    select(vec![
        Recording::Answers,
        Recording::DoesNotAnswer,
        Recording::LosesTheAnswer,
        Recording::Refuses,
    ])
}

fn on_the_next_payout_day() -> impl Strategy<Value = bool> {
    prop_oneof![
        3 => Just(true),
        1 => Just(false),
    ]
}

fn points_of_a_run() -> Vec<&'static str> {
    OF_A_BATCH.to_vec()
}

fn every_point() -> impl Iterator<Item = &'static str> {
    points_of_a_run()
        .into_iter()
        .chain(OF_A_REQUEST.iter().copied())
        .chain(OF_A_SWEEP.iter().copied())
        .chain(OF_A_REVIEW_RETRY.iter().copied())
        .chain(OF_A_REFUND.iter().copied())
        .chain(OF_A_REFUND_SWEEP.iter().copied())
}

impl ReferenceStateMachine for Orders {
    type State = Drawn;
    type Transition = Event;

    fn init_state() -> BoxedStrategy<Drawn> {
        proptest::collection::vec(0..=1000_i64, PAYERS)
            .prop_map(|opening| Drawn {
                opening,
                payments: 0,
            })
            .boxed()
    }

    fn transitions(drawn: &Drawn) -> BoxedStrategy<Event> {
        let payers = 0..PAYERS;
        let merchants = 0..MERCHANTS;
        let mut events = vec![
            (
                6,
                (
                    payers.clone(),
                    merchants.clone(),
                    1..=600_i64,
                    1..=3_usize,
                    death_at(OF_A_REQUEST),
                )
                    .prop_map(|(payer, merchant, price, copies, dies_at)| Event::Pay {
                        payer,
                        merchant,
                        price,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ),
            (
                1,
                (
                    payers.clone(),
                    [merchants.clone(), merchants.clone()],
                    [1..=600_i64, 1..=600_i64],
                )
                    .prop_map(|(payer, merchants, prices)| Event::PayTwiceAtOnce {
                        payer,
                        merchants,
                        prices,
                    })
                    .boxed(),
            ),
            (
                1,
                (payers, 1..=600_i64)
                    .prop_map(|(payer, amount)| Event::WalletIsToppedUp { payer, amount })
                    .boxed(),
            ),
            (2, answering().prop_map(Event::MoneyDebits).boxed()),
            (
                4,
                (1..=3_usize)
                    .prop_map(|at_once| Event::Sweeps { at_once })
                    .boxed(),
            ),
            (
                1,
                select(OF_A_SWEEP)
                    .prop_map(|at| Event::SweepDies { at })
                    .boxed(),
            ),
            (
                8,
                (1..=4_usize, on_the_next_payout_day())
                    .prop_map(|(runs, on_the_next_payout_day)| Event::Settles {
                        runs,
                        on_the_next_payout_day,
                    })
                    .boxed(),
            ),
            (
                3,
                (
                    select(points_of_a_run()),
                    0..=1_usize,
                    on_the_next_payout_day(),
                )
                    .prop_map(
                        |(at, passes_first, on_the_next_payout_day)| Event::SettlementDies {
                            at,
                            passes_first,
                            on_the_next_payout_day,
                        },
                    )
                    .boxed(),
            ),
            (
                2,
                (
                    select(vec![Held::BeforeTheBankActs, Held::AfterTheBankActs]),
                    select(vec![
                        Meanwhile::AnotherRunSettles,
                        Meanwhile::EveryMerchantChangesItsAccountAndAnotherRunSettles,
                        Meanwhile::EveryMerchantIsSwitchedOff,
                        Meanwhile::EveryPaymentIsRefunded,
                    ]),
                )
                    .prop_map(|(held, meanwhile)| Event::RunStalls { held, meanwhile })
                    .boxed(),
            ),
            (
                3,
                select(vec![
                    Transferring::Confirms,
                    Transferring::Refuses,
                    Transferring::Processes,
                    Transferring::DoesNotAnswer,
                    Transferring::LosesTheAnswer,
                ])
                .prop_map(Event::BankTransfers)
                .boxed(),
            ),
            (
                1,
                select(vec![Inquiring::Answers, Inquiring::DoesNotAnswer])
                    .prop_map(Event::BankAnswersInquiries)
                    .boxed(),
            ),
            (1, Just(Event::BankFinishesProcessing).boxed()),
            (2, recording().prop_map(Event::LedgerRecords).boxed()),
            (
                1,
                select(vec![Confirming::AtOnce, Confirming::Later])
                    .prop_map(Event::LedgerConfirms)
                    .boxed(),
            ),
            (1, answering().prop_map(Event::LedgerRefunds).boxed()),
            (
                2,
                death_at(OF_A_REFUND_SWEEP)
                    .prop_map(|dies_at| Event::RefundsAreSwept { dies_at })
                    .boxed(),
            ),
            (
                1,
                select(vec![
                    Reconciling::Balanced,
                    Reconciling::Off,
                    Reconciling::DoesNotAnswer,
                ])
                .prop_map(Event::LedgerReconciles)
                .boxed(),
            ),
            (1, Just(Event::AdminLiftsTheStop).boxed()),
            (
                2,
                merchants
                    .clone()
                    .prop_map(|merchant| Event::MerchantChangesItsAccount { merchant })
                    .boxed(),
            ),
            (
                1,
                (
                    merchants,
                    any::<bool>(),
                    select(FEE_RATES_THAT_LEAVE_A_PAYOUT.to_vec()),
                )
                    .prop_map(|(merchant, on, fee_rate)| Event::MerchantIsSwitched {
                        merchant,
                        on,
                        fee_rate,
                    })
                    .boxed(),
            ),
        ];
        if drawn.payments > 0 {
            events.push((
                2,
                (0..drawn.payments)
                    .prop_map(|payment| Event::PayAgain { payment })
                    .boxed(),
            ));
            events.push((
                1,
                (0..drawn.payments, death_at(OF_A_REVIEW_RETRY))
                    .prop_map(|(payment, dies_at)| Event::OperatorRetries { payment, dies_at })
                    .boxed(),
            ));
            events.push((
                2,
                (0..drawn.payments)
                    .prop_map(|payment| Event::OperatorSettlesAgain { payment })
                    .boxed(),
            ));
            events.push((
                4,
                (
                    0..drawn.payments,
                    proptest::option::of(1..=600_i64),
                    1..=2_usize,
                    death_at(OF_A_REFUND),
                )
                    .prop_map(|(payment, amount, copies, dies_at)| Event::StaffRefund {
                        payment,
                        amount,
                        copies,
                        dies_at,
                    })
                    .boxed(),
            ));
        }
        Union::new_weighted(events).boxed()
    }

    fn apply(mut drawn: Drawn, event: &Event) -> Drawn {
        match event {
            Event::Pay { .. } => drawn.payments += 1,
            Event::PayTwiceAtOnce { .. } => drawn.payments += 2,
            _ => {}
        }
        drawn
    }

    fn preconditions(drawn: &Drawn, event: &Event) -> bool {
        match event {
            Event::PayAgain { payment }
            | Event::OperatorRetries { payment, .. }
            | Event::OperatorSettlesAgain { payment }
            | Event::StaffRefund { payment, .. } => *payment < drawn.payments,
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

fn no_panic<T>(joined: Result<T, JoinError>) -> Result<(), Broken> {
    match joined {
        Err(death) if death.is_panic() => broken(NO_WORKER_PANICS, death.to_string()),
        _ => Ok(()),
    }
}

fn payer(index: usize) -> i64 {
    FIRST_PAYER + i64::try_from(index).unwrap()
}

fn merchant(index: usize) -> i64 {
    FIRST_MERCHANT + i64::try_from(index).unwrap()
}

fn payment_of_debit(id: &str) -> Option<i64> {
    id.strip_prefix("payment-")?
        .strip_suffix("-decrease")?
        .parse()
        .ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Paid,
    Failed,
    NotConfirmed,
    MerchantSuspended,
    Lost,
    Other(String),
}

struct Asked {
    request_id: String,
    payer: usize,
    merchant: usize,
    price: i64,
    answers: Vec<Answer>,
}

#[derive(Debug, sqlx::FromRow)]
struct Stored {
    id: i64,
    request_id: String,
    payer: i64,
    merchant: i64,
    price: i64,
    fee: i64,
    payout: i64,
    status: String,
    sweeps: i32,
    refunded: i64,
    refunded_fee: i64,
    owed: Option<i64>,
    kept: Option<i64>,
}

impl Stored {
    fn due(&self) -> i64 {
        self.payout - (self.refunded - self.refunded_fee)
    }

    fn sent(&self) -> i64 {
        self.owed
            .map_or_else(|| self.due(), |owed| owed - self.kept.unwrap_or(0))
    }

    fn owes_no_payout(&self) -> bool {
        self.owed.is_none() && self.due() == 0
    }
}

#[derive(Debug, sqlx::FromRow)]
struct RefundRow {
    id: i64,
    payment: i64,
    amount: i64,
    fee_back: i64,
    status: String,
    entry_key: Option<String>,
}

#[derive(Debug)]
struct Kept {
    id: String,
    merchant: i64,
    amount: i64,
    payments: i64,
    outcome: Option<String>,
    linked: bool,
    taken: Vec<i64>,
}

impl Kept {
    fn counts(&self) -> bool {
        matches!(self.outcome.as_deref(), None | Some("MOVED"))
    }
}

struct Before {
    stopped: bool,
    reconciling: Reconciling,
    sent: usize,
    batches: BTreeSet<String>,
    switched_off: BTreeSet<i64>,
}

struct Stack {
    payments: Arc<Payments>,
    settlement: Arc<Settlement>,
    service: String,
    database: Database,
    world: World,
    failpoints: [Arc<FailPointRegistry>; 2],
    client: reqwest::Client,
    steps: Mutex<WaitingSteps>,
    _postgres: Postgres,
}

struct Run<'a> {
    stack: &'a Stack,
    opening: Vec<i64>,
    topped_up: Vec<i64>,
    asked: Vec<Asked>,
    refunds_asked: usize,
    refunds_answered_succeeded: BTreeSet<i64>,
    published: BTreeMap<(String, String), usize>,
    refusals: BTreeMap<String, usize>,
}

fn is_published_once(step: &str, outcome: &str) -> bool {
    match step {
        "PAYER_DEBITED" => true,
        "PAYMENT_REQUESTED" | "SETTLEMENT_STARTED" | "MERCHANT_PAID_OUT" => outcome == "SUCCEEDED",
        _ => false,
    }
}

async fn at_once<T, F>(copies: usize, work: impl Fn() -> F) -> Vec<Result<T, JoinError>>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let running: Vec<_> = (0..copies).map(|_| tokio::spawn(work())).collect();
    let mut done = Vec::with_capacity(copies);
    for task in running {
        done.push(task.await);
    }
    done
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
    let said = body["paymentStatus"]
        .as_str()
        .or(body["error"].as_str())
        .unwrap_or_default();
    match (status, said) {
        (StatusCode::OK, "PAID" | "SETTLED") => Answer::Paid,
        (StatusCode::OK, "FAILED") => Answer::Failed,
        (StatusCode::SERVICE_UNAVAILABLE, "PAYMENT_NOT_CONFIRMED") => Answer::NotConfirmed,
        (StatusCode::BAD_REQUEST, "MERCHANT_SUSPENDED") => Answer::MerchantSuspended,
        _ => Answer::Other(format!("{status} {text}")),
    }
}

impl Stack {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let control = Arc::new(Money::beside(&postgres, BALANCED).await);
        let world = World::beside(control.clone());
        let neighbour = world.start().await;
        let money = neighbour.clone();
        let metrics = Metrics::default();
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        database.migrate(postgres.migrations()).await.unwrap();
        support::batches::clock_moves(database.pool()).await;
        let database = Database::connect(&postgres.url, None, &metrics)
            .await
            .unwrap();
        let (flow, steps) = FlowEvents::waiting();
        let neighbours = Neighbours {
            membership: neighbour.clone(),
            banking: neighbour.clone(),
            money: neighbour,
        };
        let policy = test_policy();
        let store = payment_service::store(
            database.clone(),
            &metrics,
            policy.zone.clone(),
            payment_service::PayoutsRunIn::Service,
        );
        let settlement = Arc::new(
            payment_service::settlement(
                store.clone(),
                neighbours.of_the_payouts(),
                flow.clone(),
                metrics.clone(),
                &policy,
            )
            .unwrap(),
        );
        let payments = Arc::new(
            payment_service::payments(
                store,
                neighbours,
                flow,
                metrics.clone(),
                policy,
                support::test_encryption(),
            )
            .unwrap(),
        );
        control.is_adopted_by(&settlement).await;
        let (router, _) = support::staffed_router(
            payments.clone(),
            settlement.clone(),
            database.pool().clone(),
            money,
            &metrics,
        );
        let app = App::with_database(router, metrics, database.clone());
        Self {
            failpoints: [payments.failpoints(), settlement.failpoints()],
            payments,
            settlement,
            service: format!("http://{}", serve(app.service).await),
            database,
            world,
            client: support::settlement_manager_client(),
            steps: Mutex::new(steps),
            _postgres: postgres,
        }
    }

    fn pool(&self) -> &PgPool {
        self.database.pool()
    }

    fn takes_flow_steps(&self) -> Vec<Value> {
        let mut steps = self.steps.lock().unwrap();
        let mut taken = Vec::new();
        while let Ok((step, _)) = steps.try_recv() {
            taken.push(serde_json::to_value(step).unwrap());
        }
        taken
    }

    async fn the_clock_shows(&self, day: Date) {
        sqlx::query(
            "UPDATE public.moved_clock \
             SET by = (($1::date + time '10:00') AT TIME ZONE 'Asia/Tokyo') - pg_catalog.clock_timestamp()",
        )
        .bind(day)
        .execute(self.pool())
        .await
        .unwrap();
    }

    async fn the_next_payout_day_begins(&self) {
        let today: Date = sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Tokyo')::date")
            .fetch_one(self.pool())
            .await
            .unwrap();
        self.the_clock_shows(banking_day_after(today, 1).unwrap())
            .await;
    }

    async fn starts_empty(&self, opening: &[i64]) {
        self.the_clock_shows(Date::from_calendar_date(2027, Month::January, 12).unwrap())
            .await;
        sqlx::query(
            "TRUNCATE refund, payment, merchant, merchant_admission, payout_batch, \
             payout_batch_payment, payout_batch_wait, payout_preparation, payout_effect_permit, \
             review_action, merchant_reconciliation_mismatch, merchant_reconciliation_run \
             RESTART IDENTITY CASCADE",
        )
        .execute(self.pool())
        .await
        .unwrap();
        self.world.opens_again(opening);
        self.world.money.stops_nothing().await;
        for index in 0..MERCHANTS {
            self.admits(index).await;
        }
        let mut steps = self.steps.lock().unwrap();
        while steps.try_recv().is_ok() {}
    }

    async fn dying_at<T>(
        &self,
        point: Option<(&'static str, usize)>,
        work: impl Future<Output = T>,
    ) -> T {
        if let Some((point, passes_first)) = point {
            let how = if passes_first == 0 {
                "panic".to_owned()
            } else {
                format!("{passes_first}*off->panic")
            };
            for failpoints in &self.failpoints {
                fail_parallel::cfg(failpoints.clone(), point, &how).unwrap();
            }
        }
        let done = work.await;
        if let Some((point, _)) = point {
            for failpoints in &self.failpoints {
                fail_parallel::remove(failpoints.clone(), point);
            }
        }
        done
    }

    fn request(&self, asked: &Asked) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/payment/request", self.service))
            .header("content-type", "application/json")
            .body(payment_body(
                &asked.request_id,
                &payer(asked.payer).to_string(),
                &merchant(asked.merchant).to_string(),
                &asked.price.to_string(),
            ))
    }

    async fn sweeps(&self, copies: usize) -> Result<(), Broken> {
        let payments = &self.payments;
        for swept in at_once(copies, || {
            let payments = payments.clone();
            async move { payments.sweep().await.is_ok() }
        })
        .await
        {
            no_panic(swept)?;
        }
        Ok(())
    }

    async fn a_sweep_dies(&self, at: &'static str) {
        let payments = self.payments.clone();
        let _ = self
            .dying_at(
                Some((at, 0)),
                tokio::spawn(async move { payments.sweep().await.is_ok() }),
            )
            .await;
    }

    async fn settles(&self, runs: usize) -> Result<(), Broken> {
        let settlement = &self.settlement;
        for run in at_once(runs, || {
            let settlement = settlement.clone();
            async move {
                settlement
                    .pay_merchants_by_batch(&support::batches::tokyo(), &support::Unleased)
                    .await
                    .is_ok()
            }
        })
        .await
        {
            no_panic(run)?;
        }
        Ok(())
    }

    async fn a_run_dies(&self, at: &'static str, passes_first: usize) {
        let settlement = self.settlement.clone();
        let _ = self
            .dying_at(
                Some((at, passes_first)),
                tokio::spawn(async move {
                    settlement
                        .pay_merchants_by_batch(&support::batches::tokyo(), &support::Unleased)
                        .await
                        .is_ok()
                }),
            )
            .await;
    }

    async fn a_run_stalls(&self, held: Held, meanwhile: Meanwhile) -> Result<(), Broken> {
        self.the_next_payout_day_begins().await;
        self.world.holds_the_next_call(held);
        let settlement = self.settlement.clone();
        let mut stalled = tokio::spawn(async move {
            settlement
                .pay_merchants_by_batch(&support::batches::tokyo(), &support::Unleased)
                .await
                .is_ok()
        });
        let ended = tokio::select! {
            ended = &mut stalled => Some(ended),
            () = self.world.holds_a_call() => None,
        };
        self.world.holds_no_call();
        let ended = match ended {
            Some(ended) => ended,
            None => match meanwhile {
                Meanwhile::AnotherRunSettles => {
                    let another = self.settles(1).await;
                    self.world.lets_go();
                    let ended = stalled.await;
                    another?;
                    ended
                }
                Meanwhile::EveryMerchantChangesItsAccountAndAnotherRunSettles => {
                    for merchant in 0..MERCHANTS {
                        self.world.a_merchant_changes_its_account(merchant);
                    }
                    let another = self.settles(1).await;
                    self.world.lets_go();
                    let ended = stalled.await;
                    another?;
                    ended
                }
                Meanwhile::EveryMerchantIsSwitchedOff => {
                    let switched_on = self.merchants().await;
                    for merchant in 0..MERCHANTS {
                        self.switches(merchant, false, None).await;
                    }
                    self.world.lets_go();
                    let ended = stalled.await;
                    let (sent, made) = (self.world.sent(), self.world.made());
                    let later = self.settles(1).await;
                    let sent_later = self.world.sent() - sent;
                    let made_later = self.world.made() - made;
                    for merchant in 0..MERCHANTS {
                        let (on, fee_rate) = switched_on
                            .get(&merchant)
                            .map_or((true, None), |(on, fee_rate)| (*on, Some(*fee_rate)));
                        self.switches(merchant, on, fee_rate).await;
                    }
                    later?;
                    holds(
                        SWITCHED_OFF_IS_NOT_PAID,
                        sent_later == 0 && made_later == 0,
                        || {
                            format!(
                                "a run that started after every merchant was switched off made {made_later} batches and sent {sent_later} to the bank"
                            )
                        },
                    )?;
                    ended
                }
                Meanwhile::EveryPaymentIsRefunded => {
                    let refunded = self.refunds_every_payment().await;
                    self.world.lets_go();
                    let ended = stalled.await;
                    refunded?;
                    ended
                }
            },
        };
        self.world.lets_go();
        no_panic(ended)
    }

    async fn merchants(&self) -> BTreeMap<usize, (bool, i64)> {
        let mut stored = BTreeMap::new();
        for index in 0..MERCHANTS {
            let found: Option<(String, i32)> = sqlx::query_as(
                "SELECT merchant_status, fee_rate_basis_points FROM merchant \
                 WHERE merchant_id = $1",
            )
            .bind(merchant(index))
            .fetch_optional(self.pool())
            .await
            .unwrap();
            if let Some((status, fee_rate)) = found {
                stored.insert(index, (status == "ACTIVE", i64::from(fee_rate)));
            }
        }
        stored
    }

    async fn admits(&self, index: usize) {
        let answer = self
            .client
            .put(format!(
                "{}/merchants/{}/admission",
                self.service,
                merchant(index)
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({
                "businessNumber": support::business_number(u32::try_from(index).unwrap() + 1),
                "representativeName": "Kim Representative",
                "termsAccepted": true,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
    }

    async fn switches(&self, index: usize, on: bool, fee_rate: Option<i64>) {
        let fee_rate = match fee_rate {
            Some(fee_rate) => fee_rate,
            None => self
                .merchants()
                .await
                .get(&index)
                .map_or(i64::from(test_policy().fee_rate.basis_points()), |stored| {
                    stored.1
                }),
        };
        let answer = self
            .client
            .put(format!("{}/merchants/{}", self.service, merchant(index)))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({
                "feeRateBasisPoints": fee_rate,
                "merchantStatus": if on { "ACTIVE" } else { "SUSPENDED" },
                "reasonCode": "OTHER",
                "reason": "The merchant is switched as the order of events says",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
    }

    async fn lifts_the_stop(&self) -> StatusCode {
        self.world.the_payout_control_follows_the_ledger().await;
        let lift = self
            .world
            .money
            .naming_the_block(
                json!({ "reasonCode": "OTHER", "reason": "The ledger was looked at" }),
            )
            .await;
        self.client
            .post(format!("{}/settlement/payout-stop/lift", self.service))
            .header("x-jaypay-staff", STAFF)
            .json(&lift)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn negative_merchants(&self) -> BTreeSet<i64> {
        self.get("/settlement/negative-balances").await["merchants"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|negative| negative["merchantId"].as_str()?.parse().ok())
            .collect()
    }

    async fn refunds_every_payment(&self) -> Result<(), Broken> {
        for payment in self.stored().await.values() {
            if !matches!(payment.status.as_str(), "PAID" | "SETTLED") {
                continue;
            }
            let answer = self
                .client
                .post(format!("{}/payments/{}/refunds", self.service, payment.id))
                .header("x-jaypay-staff", STAFF)
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&json!({"reason": "DUPLICATE", "memo": "the payout waits for the bank"}))
                .send()
                .await;
            let status = answer.as_ref().map(reqwest::Response::status);
            holds(
                ANSWERS_STAY_TRUE,
                matches!(
                    status,
                    Err(_) | Ok(StatusCode::CREATED | StatusCode::CONFLICT)
                ),
                || {
                    format!(
                        "the refund of payment {} while a payout waits for the bank was answered {status:?}",
                        payment.id
                    )
                },
            )?;
        }
        Ok(())
    }

    async fn get(&self, path: &str) -> Value {
        let answer = self
            .client
            .get(format!("{}{path}", self.service))
            .header("x-jaypay-service", support::TEST_SERVICE)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        answer.json().await.unwrap()
    }

    async fn settles_again(&self, payment: i64) -> StatusCode {
        self.client
            .post(format!(
                "{}/settlement/unpaid-payments/{payment}/settle-again",
                self.service
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "the ledger answers again", "reference": "LEDGER-CASE-7"}))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn unpaid(&self) -> BTreeMap<i64, Value> {
        self.get("/settlement/unpaid-payments").await["payments"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|waiting| Some((waiting["paymentId"].as_i64()?, waiting.clone())))
            .collect()
    }

    async fn stopped(&self) -> bool {
        !self.world.money.open_blocks().await.is_empty()
    }

    async fn before(&self) -> Before {
        let switched_off: Vec<i64> = sqlx::query_scalar(
            "SELECT merchant_id FROM merchant WHERE merchant_status <> 'ACTIVE'",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        let (reconciling, sent, batches) = self.world.with(|books| {
            (
                books.reconciling,
                books.asked.len(),
                books.batches.keys().cloned().collect(),
            )
        });
        Before {
            stopped: self.stopped().await,
            reconciling,
            sent,
            batches,
            switched_off: switched_off.into_iter().collect(),
        }
    }

    async fn sent_only_what_it_may(&self, before: &Before) -> Result<(), Broken> {
        let (sent, made) = self.world.with(|books| {
            let made: Vec<(String, String)> = books
                .batches
                .iter()
                .filter(|(id, _)| !before.batches.contains(*id))
                .map(|(id, batch)| (id.clone(), batch.merchant.clone()))
                .collect();
            let sent: Vec<(String, Option<String>)> = books.asked[before.sent..]
                .iter()
                .map(|id| {
                    (
                        id.clone(),
                        books.batches.get(id).map(|batch| batch.merchant.clone()),
                    )
                })
                .collect();
            (sent, made)
        });
        let switched_off_before = |merchant: &str| {
            merchant
                .parse()
                .is_ok_and(|merchant: i64| before.switched_off.contains(&merchant))
        };
        holds(
            PAYOUT_STOP_HOLDS,
            sent.is_empty() || !before.stopped,
            || format!("{sent:?} went to the bank, while a stop was in force"),
        )?;
        holds(
            PAYOUT_STOP_HOLDS,
            made.is_empty() || (!before.stopped && before.reconciling == Reconciling::Balanced),
            || {
                format!(
                    "the batches {made:?} were made, while a stop in force was {} and the ledger was {:?}",
                    before.stopped, before.reconciling
                )
            },
        )?;
        for (id, merchant) in &made {
            holds(
                SWITCHED_OFF_IS_NOT_PAID,
                !switched_off_before(merchant),
                || {
                    format!(
                        "the batch {id} was made for the merchant {merchant}, and {:?} were switched off before",
                        before.switched_off
                    )
                },
            )?;
        }
        for (id, merchant) in &sent {
            holds(
                SWITCHED_OFF_IS_NOT_PAID,
                merchant
                    .as_deref()
                    .is_some_and(|merchant| !switched_off_before(merchant)),
                || {
                    format!(
                        "the batch {id} went to the bank for the merchant {merchant:?}, and {:?} were switched off before",
                        before.switched_off
                    )
                },
            )?;
        }
        Ok(())
    }

    async fn stored(&self) -> BTreeMap<i64, Stored> {
        let rows: Vec<Stored> = sqlx::query_as(
            "SELECT payment_id AS id, request_id, request_membership_id AS payer, \
             franchise_id AS merchant, request_price AS price, fee, payout, \
             payment_status AS status, sweep_attempts AS sweeps, refunded_amount AS refunded, \
             refunded_fee, payout_owed AS owed, payout_offset AS kept FROM payment ORDER BY payment_id",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        rows.into_iter()
            .map(|payment| (payment.id, payment))
            .collect()
    }

    async fn refunds(&self) -> Vec<RefundRow> {
        sqlx::query_as(
            "SELECT refund_id AS id, payment_id AS payment, amount, fee_back, \
             refund_status AS status, ledger_entry_key AS entry_key FROM refund ORDER BY refund_id",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    async fn refunds_sweep(&self) -> Result<(), Broken> {
        let payments = self.payments.clone();
        no_panic(tokio::spawn(async move { payments.sweep_refunds().await.is_ok() }).await)
    }

    async fn the_database_clock_passes_the_last_refund_try(&self) {
        while let Some(ahead) = sqlx::query_scalar::<_, f64>(
            "SELECT EXTRACT(EPOCH FROM max(last_tried_at) - now())::float8 FROM refund \
             WHERE refund_status = 'REQUESTED' HAVING max(last_tried_at) > now()",
        )
        .fetch_optional(self.pool())
        .await
        .unwrap()
        {
            tokio::time::sleep(Duration::from_secs_f64(ahead)).await;
        }
    }

    async fn a_refund_sweep_dies(&self, at: &'static str) {
        let payments = self.payments.clone();
        let _ = self
            .dying_at(
                Some((at, 0)),
                tokio::spawn(async move { payments.sweep_refunds().await.is_ok() }),
            )
            .await;
    }

    async fn batches(&self) -> Vec<Kept> {
        type Row = (String, i64, i64, i64, Option<String>, bool, Vec<i64>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT payout_batch.batch_id::text, payout_batch.merchant_id, payout_batch.amount, \
             payout_batch.payments, payout_batch.outcome, payout_batch.linked_at IS NOT NULL, \
             coalesce(array_agg(payout_batch_payment.payment_id \
               ORDER BY payout_batch_payment.payment_id) \
               FILTER (WHERE payout_batch_payment.payment_id IS NOT NULL), '{}') \
             FROM payout_batch LEFT JOIN payout_batch_payment \
               ON payout_batch_payment.batch_id = payout_batch.batch_id \
             GROUP BY payout_batch.batch_id ORDER BY payout_batch.made_at, payout_batch.batch_id",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        rows.into_iter()
            .map(
                |(id, merchant, amount, payments, outcome, linked, taken)| Kept {
                    id,
                    merchant,
                    amount,
                    payments,
                    outcome,
                    linked,
                    taken,
                },
            )
            .collect()
    }

    async fn conditions(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "payments:");
        for payment in self.stored().await.values() {
            let _ = writeln!(text, "  {payment:?}");
        }
        let _ = writeln!(text, "refunds:");
        for refund in self.refunds().await {
            let _ = writeln!(text, "  {refund:?}");
        }
        let _ = writeln!(text, "batches kept:");
        for batch in self.batches().await {
            let _ = writeln!(text, "  {batch:?}");
        }
        let _ = writeln!(
            text,
            "merchants, switched on and their fee rate: {:?}",
            self.merchants().await
        );
        let _ = writeln!(text, "a payout stop is in force: {}", self.stopped().await);
        self.world.with(|books| {
            let _ = writeln!(text, "the wallets: {:?}", books.balances);
            let _ = writeln!(text, "the debits:");
            for (id, debit) in &books.debits {
                let _ = writeln!(text, "  {id}: {debit:?}");
            }
            let _ = writeln!(text, "the ledger recorded: {:?}", books.recorded);
            let _ = writeln!(text, "the ledger confirmed: {:?}", books.confirmed);
            let _ = writeln!(text, "the ledger refunded: {:?}", books.refunds);
            let _ = writeln!(
                text,
                "the ledger refused the payouts of: {:?}",
                books.refused
            );
            let _ = writeln!(text, "the ledger made:");
            for (id, batch) in &books.batches {
                let _ = writeln!(text, "  {id}: {batch:?}");
            }
            let _ = writeln!(text, "the bank:");
            for (id, transfer) in &books.transfers {
                let _ = writeln!(text, "  {id}: {transfer:?}");
            }
            let _ = writeln!(text, "  landed {:?}", books.landings);
            let _ = writeln!(text, "  was asked {:?}", books.asked);
            let _ = writeln!(text, "  accounts {:?}", books.accounts);
            let _ = writeln!(
                text,
                "complaints: {:?} {:?} {:?} {:?}",
                books.wallet_complaints,
                books.ledger_complaints,
                books.refund_complaints,
                books.bank_complaints
            );
        });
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
            topped_up: vec![0; drawn.opening.len()],
            asked: Vec::new(),
            refunds_asked: 0,
            refunds_answered_succeeded: BTreeSet::new(),
            published: BTreeMap::new(),
            refusals: BTreeMap::new(),
        };
        let checked = async {
            run.holds_after_every_event().await?;
            for event in events {
                if let Some(seen) = seen {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
                let before = self.before().await;
                run.applies(event).await?;
                self.sent_only_what_it_may(&before).await?;
                run.holds_after_every_event().await?;
            }
            run.settles().await?;
            run.holds_after_every_event().await?;
            run.waits_where_a_person_finds_it().await?;
            run.operators_act().await?;
            run.holds_after_every_event().await?;
            run.holds_once_everything_ended().await
        };
        let outcome = timeout(A_CASE_ENDS_WITHIN, checked)
            .await
            .unwrap_or_else(|_| broken(A_CASE_ENDS, format!("not within {A_CASE_ENDS_WITHIN:?}")));
        for point in every_point() {
            for failpoints in &self.failpoints {
                fail_parallel::remove(failpoints.clone(), point);
            }
        }
        self.world.lets_go();
        match outcome {
            Ok(()) => Ok(()),
            Err(mut failure) => {
                let _ = write!(failure.detail, "\n{}", self.conditions().await);
                Err(failure)
            }
        }
    }
}

impl Run<'_> {
    fn new_payment(&mut self, payer: usize, merchant: usize, price: i64) -> usize {
        self.asked.push(Asked {
            request_id: format!("order-{}", self.asked.len() + 1),
            payer,
            merchant,
            price,
            answers: Vec::new(),
        });
        self.asked.len() - 1
    }

    async fn pays(&mut self, payment: usize, copies: usize, dies_at: Option<&'static str>) {
        let stack = self.stack;
        let asked = &self.asked[payment];
        let answers = stack
            .dying_at(
                dies_at.map(|point| (point, 0)),
                at_once(copies, || answer_of(stack.request(asked))),
            )
            .await;
        self.asked[payment]
            .answers
            .extend(answers.into_iter().map(|answer| {
                answer.unwrap_or_else(|death| Answer::Other(format!("the request died: {death}")))
            }));
    }

    async fn payment_id_of(&self, payment: usize) -> Option<i64> {
        sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
            .bind(&self.asked[payment].request_id)
            .fetch_optional(self.stack.pool())
            .await
            .unwrap()
    }

    async fn an_operator_retries(
        &self,
        payment: usize,
        dies_at: Option<&'static str>,
    ) -> Result<(), Broken> {
        let stack = self.stack;
        let Some(id) = self.payment_id_of(payment).await else {
            return Ok(());
        };
        let retry = stack
            .client
            .post(format!("{}/payment/reviews/{id}/retry", stack.service))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "money-service answers again"}))
            .send();
        let answer = stack
            .dying_at(dies_at.map(|point| (point, 0)), retry)
            .await
            .map(|answer| answer.status());
        holds(
            ANSWERS_STAY_TRUE,
            matches!(answer, Err(_) | Ok(StatusCode::OK | StatusCode::CONFLICT)),
            || format!("the retry of payment {id} was answered {answer:?}"),
        )
    }

    async fn an_operator_settles_again(&self, payment: usize) -> Result<(), Broken> {
        let stack = self.stack;
        let Some(id) = self.payment_id_of(payment).await else {
            return Ok(());
        };
        let at_the_bank = |books: &mut Books| {
            (
                books.asked.len(),
                books.transfers.len(),
                books.landings.len(),
            )
        };
        let before = stack.world.with(at_the_bank);
        let answer = stack.settles_again(id).await;
        holds(
            ANSWERS_STAY_TRUE,
            matches!(
                answer,
                StatusCode::OK | StatusCode::CONFLICT | StatusCode::SERVICE_UNAVAILABLE
            ),
            || format!("settling payment {id} again was answered {answer}"),
        )?;
        let after = stack.world.with(at_the_bank);
        holds(SETTLING_AGAIN_MOVES_NO_MONEY, before == after, || {
            format!(
                "the bank was asked, held transfers and saw landings {before:?} times before payment {id} was settled again and {after:?} times after"
            )
        })
    }

    async fn staff_refund(
        &mut self,
        payment: usize,
        amount: Option<i64>,
        copies: usize,
        dies_at: Option<&'static str>,
    ) -> Result<(), Broken> {
        let stack = self.stack;
        let Some(id) = self.payment_id_of(payment).await else {
            return Ok(());
        };
        self.refunds_asked += 1;
        let key = format!("refund-{}", self.refunds_asked);
        let mut body = json!({"reason": "REQUESTED_BY_CUSTOMER", "memo": "the customer asked"});
        if let Some(amount) = amount {
            body["amount"] = json!(amount);
        }
        let copies = if dies_at.is_some() { 1 } else { copies };
        let answers = stack
            .dying_at(
                dies_at.map(|point| (point, 0)),
                at_once(copies, || {
                    let sent = stack
                        .client
                        .post(format!("{}/payments/{id}/refunds", stack.service))
                        .header("x-jaypay-staff", STAFF)
                        .header("Idempotency-Key", &key)
                        .json(&body)
                        .send();
                    async move {
                        let answer = sent.await.ok()?;
                        let status = answer.status();
                        let body: Value = answer.json().await.unwrap_or(Value::Null);
                        Some((status, body))
                    }
                }),
            )
            .await;
        let mut taken = BTreeSet::new();
        for answer in answers {
            let Ok(Some((status, body))) = answer else {
                continue;
            };
            let refund_status = body["refundStatus"].as_str().unwrap_or_default();
            let error = body["error"].as_str().unwrap_or_default();
            if status == StatusCode::SERVICE_UNAVAILABLE && error == "RECORD_BUSY" {
                continue;
            }
            let expected = match status {
                StatusCode::CREATED => matches!(refund_status, "SUCCEEDED" | "REQUESTED"),
                StatusCode::CONFLICT => matches!(
                    error,
                    "PAYMENT_NOT_PAID" | "REFUND_OVER_THE_PAYMENT" | "REFUND_LIMIT_REACHED"
                ),
                _ => false,
            };
            holds(ANSWERS_STAY_TRUE, expected, || {
                format!("the refund {key} of payment {id} was answered {status} {body}")
            })?;
            if status == StatusCode::CREATED {
                let refund = body["refundId"].as_i64().unwrap_or_default();
                taken.insert(refund);
                if refund_status == "SUCCEEDED" {
                    self.refunds_answered_succeeded.insert(refund);
                }
            }
        }
        holds(REFUNDED_WITHIN_THE_PAYMENT, taken.len() <= 1, || {
            format!("the refund {key} of payment {id} was taken as {taken:?}")
        })
    }

    async fn applies(&mut self, event: &Event) -> Result<(), Broken> {
        let stack = self.stack;
        match *event {
            Event::Pay {
                payer,
                merchant,
                price,
                copies,
                dies_at,
            } => {
                let payment = self.new_payment(payer, merchant, price);
                let copies = if dies_at.is_some() { 1 } else { copies };
                self.pays(payment, copies, dies_at).await;
            }
            Event::PayAgain { payment } => self.pays(payment, 1, None).await,
            Event::PayTwiceAtOnce {
                payer,
                merchants,
                prices,
            } => {
                let first = self.new_payment(payer, merchants[0], prices[0]);
                let second = self.new_payment(payer, merchants[1], prices[1]);
                let (one, other) = tokio::join!(
                    answer_of(stack.request(&self.asked[first])),
                    answer_of(stack.request(&self.asked[second])),
                );
                self.asked[first].answers.push(one);
                self.asked[second].answers.push(other);
            }
            Event::WalletIsToppedUp { payer, amount } => {
                self.topped_up[payer] += amount;
                stack.world.with(|books| {
                    *books
                        .balances
                        .entry(self::payer(payer).to_string())
                        .or_default() += amount;
                });
            }
            Event::MoneyDebits(debiting) => stack.world.with(|books| books.debiting = debiting),
            Event::Sweeps { at_once } => stack.sweeps(at_once).await?,
            Event::SweepDies { at } => stack.a_sweep_dies(at).await,
            Event::OperatorRetries { payment, dies_at } => {
                self.an_operator_retries(payment, dies_at).await?;
            }
            Event::OperatorSettlesAgain { payment } => {
                self.an_operator_settles_again(payment).await?;
            }
            Event::Settles {
                runs,
                on_the_next_payout_day,
            } => {
                if on_the_next_payout_day {
                    stack.the_next_payout_day_begins().await;
                }
                stack.settles(runs).await?;
            }
            Event::SettlementDies {
                at,
                passes_first,
                on_the_next_payout_day,
            } => {
                if on_the_next_payout_day {
                    stack.the_next_payout_day_begins().await;
                }
                stack.a_run_dies(at, passes_first).await;
            }
            Event::RunStalls { held, meanwhile } => stack.a_run_stalls(held, meanwhile).await?,
            Event::BankTransfers(transferring) => {
                stack.world.with(|books| books.transferring = transferring);
            }
            Event::BankAnswersInquiries(inquiring) => {
                stack.world.with(|books| books.inquiring = inquiring);
            }
            Event::BankFinishesProcessing => stack.world.with(Books::finishes_processing),
            Event::LedgerRecords(recording) => {
                stack.world.with(|books| books.recording = recording);
            }
            Event::LedgerConfirms(confirming) => stack.world.with(|books| {
                books.confirming = confirming;
                if confirming == Confirming::AtOnce {
                    books.confirms_what_moved();
                }
            }),
            Event::LedgerReconciles(reconciling) => {
                stack.world.with(|books| books.reconciling = reconciling);
            }
            Event::AdminLiftsTheStop => {
                let answer = stack.lifts_the_stop().await;
                holds(
                    ANSWERS_STAY_TRUE,
                    matches!(answer, StatusCode::OK | StatusCode::CONFLICT),
                    || format!("the lift of the payout stop was answered {answer}"),
                )?;
            }
            Event::MerchantChangesItsAccount { merchant } => {
                stack.world.a_merchant_changes_its_account(merchant);
            }
            Event::MerchantIsSwitched {
                merchant,
                on,
                fee_rate,
            } => stack.switches(merchant, on, Some(fee_rate)).await,
            Event::StaffRefund {
                payment,
                amount,
                copies,
                dies_at,
            } => self.staff_refund(payment, amount, copies, dies_at).await?,
            Event::LedgerRefunds(refunding) => {
                stack.world.with(|books| books.refunding = refunding);
            }
            Event::RefundsAreSwept { dies_at } => match dies_at {
                Some(at) => stack.a_refund_sweep_dies(at).await,
                None => stack.refunds_sweep().await?,
            },
        }
        Ok(())
    }

    async fn settles(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        stack.world.answers_again();
        let before = stack.before().await;
        for payment in 0..self.asked.len() {
            self.pays(payment, 1, None).await;
        }
        for _ in 0..TEST_SWEEP.attempts {
            stack.sweeps(1).await?;
        }
        stack.the_database_clock_passes_the_last_refund_try().await;
        stack.refunds_sweep().await?;
        stack.the_next_payout_day_begins().await;
        for _ in 0..RUNS_TO_SETTLE {
            stack.settles(1).await?;
        }
        stack.sent_only_what_it_may(&before).await
    }

    async fn operators_act(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        if stack.stopped().await {
            let answer = stack.lifts_the_stop().await;
            holds(EVERY_PAYMENT_ENDS, answer == StatusCode::OK, || {
                format!("the lift of the payout stop in force was answered {answer}")
            })?;
        }
        for (merchant, (_, fee_rate)) in stack.merchants().await {
            stack.switches(merchant, true, Some(fee_rate)).await;
        }
        for merchant in 0..MERCHANTS {
            stack.world.a_merchant_changes_its_account(merchant);
        }
        for (payment, waiting) in stack.unpaid().await {
            if waiting["reason"] == "LEDGER_REFUSED" {
                let answer = stack.settles_again(payment).await;
                holds(EVERY_PAYMENT_ENDS, answer == StatusCode::OK, || {
                    format!(
                        "settling payment {payment} again, which the ledger refused, was answered {answer}"
                    )
                })?;
            }
        }
        stack.the_next_payout_day_begins().await;
        for _ in 0..RUNS_TO_SETTLE {
            stack.settles(1).await?;
        }
        Ok(())
    }

    async fn holds_after_every_event(&mut self) -> Result<(), Broken> {
        let stack = self.stack;
        for step in stack.takes_flow_steps() {
            let (flow_id, outcome, step) = (
                text(&step["flowId"]),
                text(&step["outcome"]),
                text(&step["step"]),
            );
            if step == "MERCHANT_PAID_OUT" && outcome == "FAILED" {
                *self.refusals.entry(flow_id.clone()).or_default() += 1;
            }
            if is_published_once(&step, &outcome) {
                *self.published.entry((flow_id, step)).or_default() += 1;
            }
        }
        let stored = stack.stored().await;
        let kept = stack.batches().await;
        let books = stack.world.with(|books| books.clone());
        for ((flow_id, step), times) in &self.published {
            let batches = flow_id
                .strip_prefix("settlement-")
                .and_then(|payment| payment.parse::<i64>().ok())
                .map_or(0, |payment| {
                    kept.iter()
                        .filter(|batch| batch.taken.contains(&payment))
                        .count()
                });
            let at_most = if step == "SETTLEMENT_STARTED" {
                batches.max(1)
            } else {
                1
            };
            holds(A_STEP_IS_PUBLISHED_ONCE, *times <= at_most, || {
                format!(
                    "the flow {flow_id} holds {step} {times} times, and {batches} batches took its payment"
                )
            })?;
        }
        holds(NO_REFUSAL_IS_PUBLISHED, self.refusals.is_empty(), || {
            format!(
                "MERCHANT_PAID_OUT FAILED was published for {:?}",
                self.refusals
            )
        })?;

        for payment in stored.values() {
            let asked = self
                .asked
                .iter()
                .find(|asked| asked.request_id == payment.request_id);
            holds(
                FEE_AND_PAYOUT_ADD_UP,
                asked.is_some_and(|asked| {
                    payment.payer == payer(asked.payer)
                        && payment.merchant == merchant(asked.merchant)
                        && payment.price == asked.price
                }) && payment.fee >= 0
                    && payment.payout >= 0
                    && payment.fee + payment.payout == payment.price,
                || format!("{payment:?}"),
            )?;
        }

        holds(
            DEBITED_AT_MOST_ONCE,
            books.wallet_complaints.is_empty(),
            || books.wallet_complaints.join("\n"),
        )?;
        for (id, debit) in &books.debits {
            let payment = payment_of_debit(id).and_then(|payment| stored.get(&payment));
            holds(
                DEBITED_AT_MOST_ONCE,
                payment.is_some_and(|payment| {
                    debit.amount == payment.price
                        && debit.fee == payment.fee
                        && debit.payer == payment.payer.to_string()
                        && debit.merchant == payment.merchant.to_string()
                }),
                || format!("money-service was asked for {id} as {debit:?}, for {payment:?}"),
            )?;
        }
        let debit_of = |payment: &Stored| {
            books
                .debits
                .get(&format!("payment-{}-decrease", payment.id))
        };
        let debited = |payment: &Stored| debit_of(payment).is_some_and(|debit| debit.applied);
        for (index, opening) in self.opening.iter().enumerate() {
            let member = payer(index);
            let holds_now = books.balances[&member.to_string()];
            let taken = opening + self.topped_up[index] - holds_now;
            let priced: i64 = stored
                .values()
                .filter(|payment| payment.payer == member && debited(payment))
                .map(|payment| payment.price)
                .sum();
            let refunded: i64 = books
                .refunds
                .values()
                .filter(|refund| refund.payer == member.to_string())
                .map(|refund| refund.amount)
                .sum();
            holds(DEBITED_AT_MOST_ONCE, taken == priced - refunded, || {
                format!(
                    "member {member} lost {taken}, the payments that debited it are priced {priced} and the ledger refunded it {refunded}"
                )
            })?;
        }

        holds(
            PAID_OUT_AT_MOST_ONCE,
            books.bank_complaints.is_empty(),
            || books.bank_complaints.join("\n"),
        )?;
        let mut landed: BTreeMap<i64, Vec<&Landing>> = BTreeMap::new();
        let mut landed_batches: BTreeSet<&str> = BTreeSet::new();
        for landing in &books.landings {
            let made = books.batches.get(&landing.id);
            let taken: Option<Vec<i64>> = made.and_then(|made| {
                made.payments
                    .iter()
                    .map(|payment| payment.parse().ok())
                    .collect()
            });
            let payouts: Option<i64> = taken.as_ref().and_then(|taken| {
                taken
                    .iter()
                    .map(|payment| stored.get(payment).map(Stored::sent))
                    .sum()
            });
            let kept_as = kept.iter().find(|batch| batch.id == landing.id);
            for payment in taken.iter().flatten() {
                landed.entry(*payment).or_default().push(landing);
            }
            holds(
                PAID_OUT_AT_MOST_ONCE,
                landed_batches.insert(&landing.id)
                    && payouts == Some(landing.amount)
                    && made.is_some_and(|made| {
                        made.amount == landing.amount
                            && made.account == landing.account
                            && kept_as.is_some_and(|kept| {
                                kept.linked
                                    && kept.amount == landing.amount
                                    && kept.merchant.to_string() == made.merchant
                                    && Some(&kept.taken) == taken.as_ref()
                            })
                    }),
                || {
                    format!(
                        "{landing:?} landed at the bank, for the batch the ledger made as {made:?} and this service keeps as {kept_as:?}, whose payments have stored payouts of {payouts:?}"
                    )
                },
            )?;
        }
        for (payment, landings) in &landed {
            holds(PAID_OUT_AT_MOST_ONCE, landings.len() <= 1, || {
                format!(
                    "payment {payment} landed at the bank {} times: {landings:?}",
                    landings.len()
                )
            })?;
        }

        let mut in_order: Vec<(&String, &Batch)> = books.batches.iter().collect();
        in_order.sort_by_key(|(_, batch)| batch.made);
        let mut taken_by: BTreeMap<&str, Vec<(&String, &Batch)>> = BTreeMap::new();
        for (id, batch) in in_order {
            for payment in &batch.payments {
                taken_by.entry(payment).or_default().push((id, batch));
            }
        }
        for (payment, batches) in &taken_by {
            for (id, batch) in &batches[..batches.len() - 1] {
                let at_the_bank = books.transfers.get(*id).map(|transfer| transfer.outcome);
                let kept_as = kept
                    .iter()
                    .find(|kept| kept.id == **id)
                    .and_then(|kept| kept.outcome.as_deref());
                holds(
                    NO_BATCH_AFTER_AN_UNANSWERED_ONE,
                    batch.told == Told::Refused
                        && at_the_bank == Some(Outcome::Refused)
                        && kept_as == Some("REFUSED"),
                    || {
                        format!(
                            "payment {payment} is in {} batches, and the batch {id} before the last one is {batch:?}, which this service keeps as {kept_as:?} while the bank holds it as {at_the_bank:?}",
                            batches.len()
                        )
                    },
                )?;
            }
        }
        for batch in &kept {
            let made = books.batches.get(&batch.id);
            let at_the_bank = books
                .transfers
                .get(&batch.id)
                .map(|transfer| transfer.outcome);
            holds(
                STATUS_AND_MONEY_AGREE,
                made.is_some_and(|made| {
                    made.merchant == batch.merchant.to_string()
                        && made.amount == batch.amount
                        && i64::try_from(made.payments.len()).ok() == Some(batch.payments)
                }) && match batch.outcome.as_deref() {
                    None => true,
                    Some("MOVED") => at_the_bank == Some(Outcome::Landed),
                    Some("REFUSED") => at_the_bank == Some(Outcome::Refused),
                    _ => false,
                },
                || {
                    format!(
                        "this service keeps {batch:?}, which the ledger made as {made:?} and the bank holds as {at_the_bank:?}"
                    )
                },
            )?;
        }

        holds(
            STATUS_AND_MONEY_AGREE,
            books.ledger_complaints.is_empty(),
            || books.ledger_complaints.join("\n"),
        )?;
        for id in books
            .recorded
            .keys()
            .chain(&books.confirmed)
            .chain(&books.refused)
        {
            holds(
                STATUS_AND_MONEY_AGREE,
                id.parse().is_ok_and(|id: i64| stored.contains_key(&id)),
                || format!("the ledger was asked for the payout of {id}, which is no payment"),
            )?;
        }
        for payment in stored.values() {
            let id = payment.id.to_string();
            let landings = landed.get(&payment.id).map_or(0, Vec::len);
            let recorded = books.recorded.get(&id);
            let confirmed = books.confirmed.contains(&id);
            let kept_as_moved = kept.iter().any(|batch| {
                batch.outcome.as_deref() == Some("MOVED") && batch.taken.contains(&payment.id)
            });
            let agrees = match payment.status.as_str() {
                "SETTLED" => {
                    debited(payment)
                        && recorded.is_some()
                        && if payment.sent() == 0 {
                            landings == 0
                        } else {
                            landings == 1 && confirmed && kept_as_moved
                        }
                }
                "PAID" => debited(payment) && landings <= 1,
                "REQUESTED" => landings == 0 && recorded.is_none(),
                "FAILED" => !debited(payment) && landings == 0 && recorded.is_none(),
                _ => false,
            };
            holds(
                STATUS_AND_MONEY_AGREE,
                agrees
                    && (landings == 0 || recorded.is_some())
                    && (!confirmed || landings == 1)
                    && recorded.is_none_or(|recorded| {
                        payment.owed == Some(recorded.amount)
                            && payment.kept == Some(recorded.offset)
                            && recorded.merchant == payment.merchant.to_string()
                            && recorded.debit == format!("payment-{id}-decrease")
                    }),
                || {
                    format!(
                        "{payment:?} has the debit {:?}, {landings} landed payouts, the ledger recorded {recorded:?} and confirmed it: {confirmed}, and a batch kept as moved holds it: {kept_as_moved}",
                        debit_of(payment)
                    )
                },
            )?;
        }

        let taken: i64 = books
            .debits
            .values()
            .filter(|debit| debit.applied)
            .map(|debit| debit.amount)
            .sum();
        let paid_out: i64 = books
            .landings
            .iter()
            .map(|landing| landing.amount)
            .sum::<i64>();
        let refunded: i64 = books.refunds.values().map(|refund| refund.amount).sum();
        let (mut fees, mut owed, mut owing) = (0, 0, 0);
        for payment in stored.values().filter(|payment| debited(payment)) {
            let (back, fee_back) = books.refunded_to(payment.id);
            fees += payment.fee - fee_back;
            if landed.contains_key(&payment.id) {
                let after: i64 = books
                    .refunds
                    .values()
                    .filter(|refund| {
                        refund.after_payout && refund.payment == payment.id.to_string()
                    })
                    .map(|refund| refund.amount - refund.fee)
                    .sum();
                owing += after - payment.kept.unwrap_or(0);
            } else {
                owed += payment.payout - (back - fee_back);
            }
        }
        holds(
            MONEY_IS_CONSERVED,
            taken - refunded == paid_out + fees + owed - owing,
            || {
                format!(
                    "the payers were debited {taken} and refunded {refunded}, {paid_out} landed at the bank, {fees} are fees, {owed} are still owed to the merchants and the merchants owe {owing}"
                )
            },
        )?;
        for merchant in 0..MERCHANTS {
            let merchant = self::merchant(merchant).to_string();
            let receivable = books.receivable_of(&merchant);
            holds(REFUNDED_WITHIN_THE_PAYMENT, receivable >= 0, || {
                format!("the ledger holds that merchant {merchant} owes {receivable}")
            })?;
        }

        holds(
            REFUNDED_WITHIN_THE_PAYMENT,
            books.refund_complaints.is_empty(),
            || books.refund_complaints.join("\n"),
        )?;
        let refunds = stack.refunds().await;
        for payment in stored.values() {
            let (amount, fee) = refunds
                .iter()
                .filter(|refund| refund.payment == payment.id && refund.status != "REFUSED")
                .fold((0, 0), |(amount, fee), refund| {
                    (amount + refund.amount, fee + refund.fee_back)
                });
            let (in_ledger, fee_in_ledger) = books.refunded_to(payment.id);
            holds(
                REFUNDED_WITHIN_THE_PAYMENT,
                payment.refunded == amount
                    && payment.refunded_fee == fee
                    && amount <= payment.price
                    && fee <= payment.fee
                    && in_ledger <= amount
                    && fee_in_ledger <= fee
                    && (amount == 0 || matches!(payment.status.as_str(), "PAID" | "SETTLED")),
                || {
                    format!(
                        "{payment:?} holds refunds of {amount} with a fee of {fee}, and the ledger refunded {in_ledger} with a fee of {fee_in_ledger}"
                    )
                },
            )?;
        }
        for refund in &refunds {
            let key = format!("refund:{}:{}", refund.payment, refund.id);
            let in_ledger = books.refunds.get(&key);
            let agrees = in_ledger.is_none_or(|recorded| {
                recorded.amount == refund.amount && recorded.fee == refund.fee_back
            }) && match refund.status.as_str() {
                "SUCCEEDED" => {
                    in_ledger.is_some() && refund.entry_key.as_deref() == Some(key.as_str())
                }
                "REQUESTED" => true,
                _ => in_ledger.is_none(),
            } && (!self.refunds_answered_succeeded.contains(&refund.id)
                || refund.status == "SUCCEEDED");
            holds(REFUNDED_WITHIN_THE_PAYMENT, agrees, || {
                format!("{refund:?} and the ledger holds {in_ledger:?}")
            })?;
        }
        for key in books.refunds.keys() {
            holds(
                REFUNDED_WITHIN_THE_PAYMENT,
                refunds
                    .iter()
                    .any(|refund| format!("refund:{}:{}", refund.payment, refund.id) == *key),
                || format!("the ledger holds the refund {key}, which is no refund"),
            )?;
        }

        for asked in &self.asked {
            let status = stored
                .values()
                .find(|payment| payment.request_id == asked.request_id)
                .map(|payment| payment.status.as_str());
            let true_now = asked.answers.iter().all(|answer| match answer {
                Answer::Paid => matches!(status, Some("PAID" | "SETTLED")),
                Answer::Failed => status == Some("FAILED"),
                Answer::NotConfirmed => status.is_some(),
                Answer::MerchantSuspended | Answer::Lost => true,
                Answer::Other(_) => false,
            });
            holds(ANSWERS_STAY_TRUE, true_now, || {
                format!(
                    "{} was answered {:?} and is {status:?}",
                    asked.request_id, asked.answers
                )
            })?;
        }
        Ok(())
    }

    async fn waits_where_a_person_finds_it(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let stored = stack.stored().await;
        let kept = stack.batches().await;
        let in_review: BTreeSet<i64> = stack.get("/payment/reviews").await["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|review| review["paymentId"].as_i64())
            .collect();
        let stop_shown = stack.get("/settlement/payout-stop").await["stopped"] == true;
        let merchants = stack.merchants().await;
        let unpaid = stack.unpaid().await;
        let negative = stack.negative_merchants().await;
        let (refused, at_the_bank) = stack.world.with(|books| {
            let at_the_bank: BTreeSet<String> = books.transfers.keys().cloned().collect();
            (books.refused.clone(), at_the_bank)
        });
        for payment in stored.values() {
            let listed = unpaid.get(&payment.id);
            let reason = listed
                .and_then(|waiting| waiting["reason"].as_str())
                .unwrap_or_default();
            let found = match payment.status.as_str() {
                "FAILED" | "SETTLED" => listed.is_none(),
                "PAID" if payment.owes_no_payout() => listed.is_none(),
                "REQUESTED" => {
                    listed.is_none()
                        && payment.sweeps >= TEST_SWEEP.attempts
                        && in_review.contains(&payment.id)
                }
                "PAID" => {
                    let switched_off = merchants
                        .iter()
                        .any(|(index, (on, _))| merchant(*index) == payment.merchant && !on);
                    let in_a_batch_that_counts = kept
                        .iter()
                        .any(|batch| batch.counts() && batch.taken.contains(&payment.id));
                    if reason == "MERCHANT_BALANCE_NEGATIVE" {
                        negative.contains(&payment.merchant)
                    } else if switched_off && !in_a_batch_that_counts {
                        reason == "MERCHANT_SWITCHED_OFF"
                    } else if stop_shown {
                        !reason.is_empty() && reason != "MERCHANT_SWITCHED_OFF"
                    } else if switched_off {
                        reason == "PAYOUT_UNCONFIRMED"
                            && kept.iter().any(|batch| {
                                batch.outcome.is_none()
                                    && batch.taken.contains(&payment.id)
                                    && !at_the_bank.contains(&batch.id)
                            })
                    } else {
                        reason == "LEDGER_REFUSED" && refused.contains(&payment.id.to_string())
                    }
                }
                _ => false,
            };
            holds(EVERY_PAYMENT_ENDS, found, || {
                format!(
                    "{payment:?} neither ended nor waits in the review list or in the list of unpaid payments with the reason it waits for, a switched-off merchant, a batch of it that the bank holds no transfer of, the payout stop that is shown or a payout the ledger refused, once every call answers again, every request was repeated and the sweep and the settlement of the next payout day ran. The list says {listed:?}"
                )
            })?;
        }
        Ok(())
    }

    async fn holds_once_everything_ended(&self) -> Result<(), Broken> {
        let stack = self.stack;
        let stored = stack.stored().await;
        let negative = stack.negative_merchants().await;
        for payment in stored.values() {
            holds(
                EVERY_PAYMENT_ENDS,
                matches!(payment.status.as_str(), "FAILED" | "SETTLED")
                    || payment.status == "PAID"
                        && (payment.owes_no_payout() || negative.contains(&payment.merchant)),
                || {
                    format!(
                        "{payment:?} did not end after an admin lifted the payout stop, every merchant was switched on and registered another account and the settlement ran"
                    )
                },
            )?;
        }
        for refund in stack.refunds().await {
            holds(
                EVERY_PAYMENT_ENDS,
                matches!(refund.status.as_str(), "SUCCEEDED" | "REFUSED"),
                || format!("{refund:?} did not end once the ledger answered and the sweep ran"),
            )?;
        }
        let settled: i64 = stored
            .values()
            .filter(|payment| payment.status == "SETTLED")
            .map(Stored::sent)
            .sum();
        let (paid_out, confirmed) = stack.world.with(|books| {
            (
                books
                    .landings
                    .iter()
                    .map(|landing| landing.amount)
                    .sum::<i64>(),
                books.confirmed.len(),
            )
        });
        let settled_by_a_batch = stored
            .values()
            .filter(|payment| payment.status == "SETTLED" && payment.sent() > 0)
            .count();
        holds(
            MONEY_IS_CONSERVED,
            settled == paid_out && confirmed == settled_by_a_batch,
            || {
                format!(
                    "the settled payments have payouts of {settled} and {paid_out} landed at the bank, and the ledger confirmed {confirmed} payouts of {settled_by_a_batch} payments a batch settled"
                )
            },
        )?;
        let reconciled = stack.settlement.reconcile_merchants().await;
        holds(
            EVERY_MERCHANT_RECONCILES,
            matches!(&reconciled, Ok(Some(reconciliation)) if reconciliation.mismatches.is_empty()),
            || format!("the reconciliation of each merchant answered {reconciled:?}"),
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
fn any_order_of_payments_repeats_crashes_sweeps_settlement_runs_and_lost_answers_debits_and_pays_out_at_most_once()
 {
    let config = config();
    let again = format!(
        "PROPTEST_RNG_SEED={} PROPTEST_CASES={} cargo test -p payment-service --test orders_of_events",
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

fn runs_in_order(events: &[Event]) -> (Vec<String>, usize, usize) {
    let runtime = Runtime::new().unwrap();
    let stack = runtime.block_on(Stack::start());
    let drawn = Drawn {
        opening: vec![1000; PAYERS],
        payments: 1,
    };
    let outcome = runtime.block_on(stack.runs(&drawn, events, None));
    let seen = runtime.block_on(async {
        let batches: Vec<String> = stack
            .batches()
            .await
            .into_iter()
            .map(|batch| batch.outcome.unwrap_or_else(|| "OPEN".to_owned()))
            .collect();
        let (landings, recorded) = stack
            .world
            .with(|books| (books.landings.len(), books.recorded.len()));
        (batches, landings, recorded)
    });
    runtime.block_on(async move { drop(stack) });
    if let Err(failure) = outcome {
        panic!("{failure}");
    }
    seen
}

fn pays_once() -> Event {
    Event::Pay {
        payer: 0,
        merchant: 0,
        price: 500,
        copies: 1,
        dies_at: None,
    }
}

#[test]
fn a_batch_whose_answer_from_the_bank_was_lost_is_asked_again_by_the_next_run_and_lands_once() {
    let (batches, landings, _) = runs_in_order(&[
        pays_once(),
        Event::BankTransfers(Transferring::LosesTheAnswer),
        Event::Settles {
            runs: 1,
            on_the_next_payout_day: true,
        },
        Event::BankTransfers(Transferring::Confirms),
        Event::Settles {
            runs: 1,
            on_the_next_payout_day: false,
        },
    ]);

    assert_eq!(batches, ["MOVED"]);
    assert_eq!(landings, 1);
}

#[test]
fn the_payments_of_a_batch_the_bank_refused_are_paid_once_by_the_batch_of_the_next_payout_day() {
    let (batches, landings, _) = runs_in_order(&[
        pays_once(),
        Event::BankTransfers(Transferring::Refuses),
        Event::Settles {
            runs: 1,
            on_the_next_payout_day: true,
        },
        Event::Settles {
            runs: 1,
            on_the_next_payout_day: false,
        },
    ]);

    assert_eq!(batches, ["REFUSED", "MOVED"]);
    assert_eq!(landings, 1);
}

#[test]
fn a_lost_refund_answer_cannot_leave_the_old_payout_quote_recorded() {
    let (batches, landings, recorded) = runs_in_order(&[
        Event::Pay {
            payer: 0,
            merchant: 0,
            price: 1,
            copies: 1,
            dies_at: None,
        },
        Event::LedgerRecords(Recording::DoesNotAnswer),
        Event::Settles {
            runs: 1,
            on_the_next_payout_day: true,
        },
        Event::LedgerRefunds(Answering::LosesTheAnswer),
        Event::StaffRefund {
            payment: 0,
            amount: None,
            copies: 1,
            dies_at: None,
        },
        Event::LedgerRecords(Recording::LosesTheAnswer),
        Event::Settles {
            runs: 1,
            on_the_next_payout_day: false,
        },
    ]);
    assert!(batches.is_empty());
    assert_eq!(landings, 0);
    assert_eq!(recorded, 0);
}

#[test]
fn a_merchant_held_by_a_run_is_paid_out_when_no_other_merchant_is_due() {
    let runtime = Runtime::new().unwrap();
    let stack = runtime.block_on(Stack::start());
    let drawn = Drawn {
        opening: vec![3, 0],
        payments: 4,
    };
    let pays = || Event::Pay {
        payer: 0,
        merchant: 0,
        price: 1,
        copies: 1,
        dies_at: None,
    };
    let events = [
        pays(),
        Event::MoneyDebits(Answering::DoesNotAnswer),
        Event::PayTwiceAtOnce {
            payer: 0,
            merchants: [0, 0],
            prices: [1, 1],
        },
        Event::Sweeps { at_once: 1 },
        Event::MoneyDebits(Answering::LosesTheAnswer),
        Event::Sweeps { at_once: 2 },
        pays(),
        Event::Settles {
            runs: 1,
            on_the_next_payout_day: true,
        },
    ];
    let outcome = runtime.block_on(stack.runs(&drawn, &events, None));
    runtime.block_on(async move { drop(stack) });
    outcome.unwrap();
}
