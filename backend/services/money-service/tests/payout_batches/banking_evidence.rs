use std::sync::{Arc, Mutex, atomic::AtomicUsize};

use banking_service::{
    adapter::{bank::PretendBank, payout_delivery::Delivery},
    application::Bank,
    domain::BankLookup,
};
use jaypay_common::metrics::Metrics;
use money_service::{adapter::cash_pass::bank_movements, domain::Entry};
use time::{Date, Time};

use super::{
    Batches, PRICE, StatusCode, Value,
    banking_sends::{Instance, Joined, Reply, amount, booking},
    json, new_member,
};
use crate::support::business_zone;

const ROOM: i64 = 1_000 * PRICE;

struct Sent {
    joined: Joined,
    banking: Instance,
    batch: Value,
    told: Delivery,
    reply: Arc<Mutex<Reply>>,
}

pub(super) async fn delivery(joined: &Joined) -> (Delivery, Arc<Mutex<Reply>>) {
    let reply = Arc::new(Mutex::new(Reply::Delivered));
    let ledger = joined
        .ledger(Arc::new(AtomicUsize::new(0)), reply.clone())
        .await;
    let database = joined.batches.money.postgres.banking_database().await;
    let told = Delivery::new(database, Metrics::default(), ledger, business_zone()).unwrap();
    (told, reply)
}

impl Sent {
    async fn to(number: &str) -> Self {
        let joined = Joined::start().await;
        joined.batches.limits(2 * PRICE, ROOM, 2 * PRICE).await;
        let batch = joined.made(number, &[PRICE, PRICE]).await;
        let banking = joined.instance().await;
        let body = joined.asked_now(&batch).await;
        assert_eq!(banking.prepare(&body).await, StatusCode::ACCEPTED);
        assert_eq!(joined.charged().await, (2 * PRICE, 2 * PRICE));
        let (told, reply) = delivery(&joined).await;
        Self {
            joined,
            banking,
            batch,
            told,
            reply,
        }
    }

    fn batches(&self) -> &Batches {
        &self.joined.batches
    }

    fn merchant(&self) -> &str {
        self.batch["merchantId"].as_str().unwrap()
    }

    fn key(&self) -> String {
        booking(&self.batch, "").0
    }

    fn bank(&self) -> PretendBank {
        PretendBank::new(self.joined.bank.clone(), business_zone())
    }

    async fn in_bank(&self, statement: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
            .execute(self.joined.bank.pool())
            .await
            .unwrap();
    }

    async fn deliver_all(&self) {
        self.in_bank("UPDATE payout_batch_delivery SET due_at = statement_timestamp()")
            .await;
        for _ in 0..10 {
            if !self.told.deliver_once().await.unwrap() {
                self.batches().post_the_payments().await;
                return;
            }
        }
        panic!("the evidence was still due after ten deliveries");
    }

    async fn told_to_the_ledger(&self) -> Vec<(String, bool)> {
        sqlx::query_as(
            "SELECT kind, acknowledged_at IS NOT NULL FROM payout_batch_delivery ORDER BY queued_at, kind",
        )
        .fetch_all(self.joined.bank.pool())
        .await
        .unwrap()
    }

    async fn read(&self) -> Value {
        self.batches().read(&self.batch).await
    }

    async fn ends(&self, state: &str) {
        self.deliver_all().await;
        let read = self.read().await;
        assert_eq!(read["state"], state, "{read}");
        assert_eq!(read["held"], json!(null), "{read}");
        let number: i64 = sqlx::query_scalar(
            "SELECT transaction_number FROM pretend_bank_received_transfer WHERE request_id = $1",
        )
        .bind(self.key())
        .fetch_one(self.joined.bank.pool())
        .await
        .unwrap();
        assert_eq!(read["transactionNumber"], number.to_string());
        assert_eq!(self.joined.charged().await, (2 * PRICE, 0));
    }

    async fn is_held(&self, reason: &str) {
        let read = self.read().await;
        assert_eq!(read["held"]["reason"], reason, "{read}");
        assert_eq!(self.joined.charged().await, (2 * PRICE, 2 * PRICE));
        assert!(
            self.told_to_the_ledger()
                .await
                .contains(&("HOLD".to_owned(), true))
        );
    }

    async fn asked_again(&self) {
        let booked = self.joined.booked().await;
        let body = self.joined.asked_now(&self.batch).await;
        for _ in 0..2 {
            assert_eq!(self.banking.prepare(&body).await, StatusCode::ACCEPTED);
        }
        assert_eq!(self.joined.booked().await, booked);
    }

    async fn the_next_batch_leaves(&self, number: &str) {
        let account = self.joined.register(self.merchant(), number).await;
        self.batches().a_day_passes().await;
        self.batches()
            .money
            .execute("UPDATE payout_usage SET round_id = round_id + 1, round_amount = 0")
            .await;
        let made = self.batches().made_to(self.merchant(), account).await;
        assert_eq!(made["amount"], self.batch["amount"]);
        let body = self.joined.asked_now(&made).await;
        assert_eq!(self.banking.prepare(&body).await, StatusCode::ACCEPTED);
        self.deliver_all().await;
        assert_eq!(self.batches().read(&made).await["state"], "MOVED");
        assert_eq!(self.batches().confirmed().await, 2);
        assert_eq!(
            self.joined.booked().await.last(),
            Some(&booking(&made, number))
        );
        assert_eq!(self.joined.charged().await, (2 * PRICE, 0));
    }

    async fn the_bank_returns(&self, amount: i64) {
        self.in_bank(&format!(
            "WITH back AS (
               INSERT INTO pretend_bank_received_transfer
                 (request_id, bank_decision, money_moved, amount, from_account, to_account)
               SELECT 'returned-' || request_id, 'ACCEPTED', true, {amount}, to_account, from_account
               FROM pretend_bank_received_transfer WHERE request_id = '{key}' RETURNING transaction_number
             ) INSERT INTO pretend_bank_return (original_number, return_number)
             SELECT o.transaction_number, back.transaction_number
             FROM pretend_bank_received_transfer o, back WHERE o.request_id = '{key}'",
            key = self.key()
        ))
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movement_whose_answer_was_lost_is_told_again_by_another_instance_and_confirmed_once() {
    let sent = Sent::to("100-1").await;
    *sent.reply.lock().unwrap() = Reply::Lost;
    assert!(sent.told.deliver_once().await.unwrap());
    assert_eq!(sent.read().await["state"], "MOVED");
    assert_eq!(
        sent.told_to_the_ledger().await,
        [("MOVEMENT".to_owned(), false)]
    );
    let (other, _) = delivery(&sent.joined).await;
    sent.in_bank("UPDATE payout_batch_delivery SET due_at = statement_timestamp()")
        .await;

    assert!(other.deliver_once().await.unwrap());

    assert_eq!(
        sent.told_to_the_ledger().await,
        [("MOVEMENT".to_owned(), true)]
    );
    sent.ends("MOVED").await;
    assert_eq!(sent.batches().confirmed().await, 2);
    sent.asked_again().await;
    assert_eq!(sent.joined.booked().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_batch_frees_its_limit_is_never_sent_again_and_the_next_one_leaves_under_it() {
    let sent = Sent::to("100-1-refused").await;
    let other = sent.joined.made("100-3", &[PRICE]).await;
    let waits = sent.joined.asked_now(&other).await;
    assert_eq!(sent.banking.prepare(&waits).await, StatusCode::CONFLICT);

    sent.ends("REFUSED").await;

    assert_eq!(sent.read().await["ofTheAccount"], false);
    assert_eq!(sent.batches().confirmed().await, 0);
    sent.asked_again().await;
    sent.the_next_batch_leaves("100-2").await;
    sent.asked_again().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_refused_for_its_account_leaves_only_to_another_one() {
    let sent = Sent::to("100-1-refused-no-such-account").await;
    sent.ends("REFUSED").await;
    assert_eq!(sent.read().await["ofTheAccount"], true);
    let refused: i64 = sqlx::query_scalar("SELECT account_id FROM payout_batch_reservation")
        .fetch_one(sent.batches().money.database.pool())
        .await
        .unwrap();
    sent.batches().a_day_passes().await;
    let waits = sent.batches().make(sent.merchant(), refused).await;
    assert_eq!(waits["reason"], "NEW_ACCOUNT_NEEDED", "{waits}");

    sent.the_next_batch_leaves("100-2").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_batch_frees_what_was_unresolved_and_the_next_one_leaves() {
    let sent = Sent::to("100-1-processing").await;
    sent.deliver_all().await;
    assert_eq!(sent.read().await["state"], "OPEN");
    assert_eq!(sent.joined.charged().await, (2 * PRICE, 2 * PRICE));
    assert_eq!(
        sent.bank().cancel(&sent.key()).await,
        Some(BankLookup::Cancelled)
    );
    let body = sent.joined.asked_now(&sent.batch).await;
    assert_eq!(sent.banking.inquire(&body).await, StatusCode::ACCEPTED);

    sent.ends("CANCELLED").await;

    sent.asked_again().await;
    sent.the_next_batch_leaves("100-2").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_the_bank_returned_in_full_is_taken_back_once_and_waits_for_its_statement() {
    let sent = Sent::to("100-1").await;
    sent.ends("MOVED").await;
    sent.the_bank_returns(amount(&sent.batch)).await;

    for _ in 0..2 {
        sent.ends("MOVED").await;
    }

    assert_eq!(sent.batches().returned().await, 2);
    assert!(sent.read().await["returnNumber"].is_string());
    sent.asked_again().await;
    sent.batches().a_day_passes().await;
    let next = sent.batches().make(sent.merchant(), 1).await;
    assert_eq!(next["decision"], "WAITS", "{next}");
    assert_eq!(next["reason"], "RETURN_NOT_ON_THE_STATEMENT", "{next}");
    assert_eq!(sent.batches().returned().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_the_bank_returned_in_part_waits_for_a_person_and_reverses_nothing() {
    let sent = Sent::to("100-1").await;
    sent.ends("MOVED").await;
    sent.the_bank_returns(amount(&sent.batch) - 1).await;

    for _ in 0..2 {
        sent.deliver_all().await;
    }

    sent.is_held("TOLD_BY_BANKING").await;
    assert_eq!(sent.read().await["state"], "MOVED");
    assert_eq!(sent.batches().returned().await, 0);
    sent.asked_again().await;
    sent.batches().recorded(sent.merchant(), PRICE).await;
    sent.batches().a_day_passes().await;
    let next = sent.batches().make(sent.merchant(), 1).await;
    assert_eq!(next["reason"], "HELD_BY_EVIDENCE", "{next}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_stays_while_the_movement_and_the_return_proven_later_are_booked() {
    let sent = Sent::to("100-1").await;
    sent.bank().correct_booking(&sent.key(), Some(4_500)).await;
    sent.deliver_all().await;
    sent.is_held("TOLD_BY_BANKING").await;
    assert_eq!(sent.read().await["state"], "OPEN");

    sent.in_bank("DELETE FROM pretend_bank_booking_correction")
        .await;
    let body = sent.joined.asked_now(&sent.batch).await;
    assert_eq!(sent.banking.inquire(&body).await, StatusCode::ACCEPTED);
    sent.deliver_all().await;

    sent.is_held("TOLD_BY_BANKING").await;
    assert_eq!(sent.read().await["state"], "MOVED");
    assert_eq!(sent.batches().confirmed().await, 2);

    sent.the_bank_returns(amount(&sent.batch)).await;
    for _ in 0..2 {
        sent.deliver_all().await;
    }

    sent.is_held("TOLD_BY_BANKING").await;
    assert_eq!(sent.batches().returned().await, 2);
    assert!(sent.read().await["returnNumber"].is_string());
    sent.asked_again().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_movement_proven_before_the_hold_is_told_beside_it() {
    let sent = Sent::to("100-1").await;
    sent.in_bank("INSERT INTO payout_batch_delivery (batch_id, kind, hold_number, held_because, held_on, sent_back) SELECT batch_id, 'HOLD', 1, 'BANK_ANSWER', '', 'NOTHING' FROM payout_batch_attempt")
        .await;

    sent.deliver_all().await;

    let read = sent.read().await;
    assert_eq!(read["state"], "MOVED", "{read}");
    assert_eq!(read["held"]["reason"], "TOLD_BY_BANKING", "{read}");
    assert_eq!(sent.batches().confirmed().await, 2);
    assert_eq!(sent.joined.charged().await, (2 * PRICE, 2 * PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_the_ledger_contradicts_holds_the_batch_on_both_sides() {
    let sent = Sent::to("100-1").await;
    assert_eq!(
        sent.batches().tell(&sent.batch, "REFUSAL", 9_999).await,
        StatusCode::OK
    );
    assert_eq!(sent.joined.charged().await, (2 * PRICE, 0));

    sent.deliver_all().await;

    sent.is_held("ANOTHER_OUTCOME").await;
    let read = sent.read().await;
    assert_eq!(read["state"], "REFUSED");
    assert_eq!(read["held"]["toldKind"], "MOVEMENT");
    assert_eq!(sent.batches().confirmed().await, 0);
    sent.asked_again().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_of_one_merchant_leaves_another_merchant_paid_under_a_stop() {
    let sent = Sent::to("100-1").await;
    sent.batches().limits(ROOM, ROOM, ROOM).await;
    let merchant = new_member();
    let account = sent.joined.register(&merchant, "100-2").await;
    sent.batches().recorded(&merchant, PRICE).await;
    let made = sent.batches().made_to(&merchant, account).await;
    let body = sent.joined.asked_now(&made).await;
    assert_eq!(sent.banking.prepare(&body).await, StatusCode::ACCEPTED);
    sent.bank().correct_booking(&sent.key(), Some(4_500)).await;
    sent.batches().stop().await;

    sent.deliver_all().await;

    assert_eq!(sent.read().await["held"]["reason"], "TOLD_BY_BANKING");
    let paid = sent.batches().read(&made).await;
    assert_eq!(paid["state"], "MOVED", "{paid}");
    assert_eq!(sent.batches().confirmed().await, 1);
    assert_eq!(sent.joined.charged().await.1, 2 * PRICE);
}

type Named = (String, i64);

impl Sent {
    async fn booked_yesterday(&self) -> Date {
        self.in_bank("UPDATE pretend_bank_received_transfer SET received_at = received_at - interval '1 day'")
            .await;
        sqlx::query_scalar(
            "SELECT (received_at AT TIME ZONE $1)::date FROM pretend_bank_received_transfer LIMIT 1",
        )
        .bind(business_zone().name())
        .fetch_one(self.joined.bank.pool())
        .await
        .unwrap()
    }

    async fn differences_with_the_statement_of(&self, day: Date) -> i32 {
        banking_service::reconciliation(
            self.joined.bank.clone(),
            self.bank(),
            business_zone(),
            Time::MIDNIGHT,
            banking_service::STATEMENT_RECHECK_DAYS_UNSET,
            &Metrics::default(),
        )
        .reconcile(day)
        .await
        .unwrap()
        .unwrap()
        .differences
    }

    async fn listed_by_the_bank(&self) -> Vec<Named> {
        sqlx::query_as(
            "SELECT request_id, amount FROM bank_statement_line_in_force ORDER BY amount",
        )
        .fetch_all(self.joined.bank.pool())
        .await
        .unwrap()
    }

    async fn named_by_the_ledger(&self) -> Vec<Named> {
        let id = self.batch["batchId"].as_str().unwrap();
        let entries = [Entry::batch_moved(id, 1), Entry::batch_returned(id, 1)];
        let keys = entries.map(|entry| entry.key().to_owned());
        let mut ledger = self
            .batches()
            .money
            .database
            .pool()
            .acquire()
            .await
            .unwrap();
        let mut named: Vec<Named> = bank_movements(&mut ledger, &keys)
            .await
            .unwrap()
            .into_iter()
            .map(|movement| (movement.request.unwrap(), movement.amount))
            .collect();
        named.sort_by_key(|(_, amount)| *amount);
        named
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_statement_of_the_bank_and_both_services_name_a_batch_and_its_return_alike() {
    let sent = Sent::to("100-1").await;
    sent.ends("MOVED").await;
    sent.the_bank_returns(amount(&sent.batch)).await;
    sent.ends("MOVED").await;

    let day = sent.booked_yesterday().await;

    assert_eq!(sent.differences_with_the_statement_of(day).await, 0);
    let whole = amount(&sent.batch);
    let expected = [
        (sent.key(), -whole),
        (format!("returned-{}", sent.key()), whole),
    ];
    assert_eq!(sent.listed_by_the_bank().await, expected);
    assert_eq!(sent.named_by_the_ledger().await, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_return_in_part_stays_a_difference_beside_the_proven_movement_of_its_held_batch() {
    let sent = Sent::to("100-1").await;
    sent.ends("MOVED").await;
    let whole = amount(&sent.batch);
    sent.the_bank_returns(whole - 1).await;
    for _ in 0..2 {
        sent.deliver_all().await;
    }
    sent.is_held("TOLD_BY_BANKING").await;

    let day = sent.booked_yesterday().await;

    assert_eq!(sent.differences_with_the_statement_of(day).await, 1);
    assert_eq!(sent.listed_by_the_bank().await.len(), 2);
    assert_eq!(sent.named_by_the_ledger().await, [(sent.key(), -whole)]);
}
