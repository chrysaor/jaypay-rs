use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    ACCOUNT, ANOTHER_ACCOUNT, Batches, PRICE, StatusCode, evidence::Granted, names, new_member,
    sent,
};

const THIRD_ACCOUNT: i64 = 43;
const MOVEMENT: i64 = 71;
const RETURN_REQUEST: &str = "return-71";
const RETURN_NUMBER: i64 = 1071;
const ALL: i64 = 6 * PRICE;

impl Batches {
    async fn registered(&self, after: Duration) -> String {
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(self.money.database.pool())
            .await
            .unwrap();
        (now + after).format(&Rfc3339).unwrap()
    }

    async fn later(&self) -> Option<String> {
        Some(self.registered(Duration::minutes(1)).await)
    }

    async fn make_from(&self, merchant: &str, account: i64, since: Option<String>) -> Value {
        let mut body = self.make_body(merchant, account).await;
        if let Some(since) = since {
            body["accountCurrentSince"] = json!(since);
        }
        let (status, answer) = self.asked("/ledger/payout-batches", &body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn made_from(&self, merchant: &str, account: i64) -> Value {
        let since = self.later().await;
        let answer = self.make_from(merchant, account, since.clone()).await;
        assert_eq!(answer["decision"], "MAKING", "{answer}");
        self.post_the_payments().await;
        let sealed = self.make_from(merchant, account, since).await;
        assert_eq!(sealed["decision"], "BATCH_OF_THE_DAY", "{sealed}");
        sealed["batch"].clone()
    }

    async fn granted_to(&self, batch: &Value, account: i64) -> (StatusCode, Value) {
        let mut body = self.dispatch_body(batch).await;
        body["accountId"] = json!(account.to_string());
        self.dispatched(&body).await
    }

    async fn is_told(&self, batch: &Value, kind: &str, number: i64) {
        assert_eq!(self.tell(batch, kind, number).await, StatusCode::OK);
        self.post_the_payments().await;
    }

    async fn sent_again(&self, batch: &Value) -> Vec<bool> {
        sqlx::query_scalar(
            "SELECT sent_again FROM payout_batch_item WHERE batch_id::text = $1 ORDER BY payment_id",
        )
        .bind(batch["batchId"].as_str().unwrap())
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn keys_like(&self, pattern: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT entry_key FROM ledger_entry WHERE entry_key LIKE $1 ORDER BY 1")
            .bind(pattern)
            .fetch_all(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn left_the_bank(&self) -> i64 {
        -self
            .total(
                "SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line \
                 WHERE account_type = 'BANK' AND entry_key LIKE '%:payout-batch:%'",
            )
            .await
    }

    async fn unreleased_twice(&self) -> i64 {
        self.total(
            "SELECT count(*) FROM (SELECT payment_id FROM payout_batch_item WHERE released_at IS NULL \
             GROUP BY payment_id HAVING count(*) > 1) twice",
        )
        .await
    }
}

struct Returned {
    granted: Granted,
}

impl Returned {
    async fn not_yet_on_a_statement() -> Self {
        let granted = Granted::start().await;
        let batches = &granted.batches;
        batches.is_told(&granted.batch, "MOVEMENT", MOVEMENT).await;
        batches.is_told(&granted.batch, "RETURN", MOVEMENT).await;
        assert_eq!(batches.confirmed().await, 3);
        assert_eq!(batches.returned().await, 3);
        batches.a_day_passes().await;
        Self { granted }
    }

    async fn start() -> Self {
        let returned = Self::not_yet_on_a_statement().await;
        returned
            .batches()
            .matches_a_line(RETURN_REQUEST, RETURN_NUMBER)
            .await;
        returned
    }

    fn batches(&self) -> &Batches {
        &self.granted.batches
    }

    fn merchant(&self) -> &str {
        &self.granted.merchant
    }

    async fn waits(&self, account: i64, since: Option<String>) -> Value {
        let answer = self
            .batches()
            .make_from(self.merchant(), account, since)
            .await;
        assert_eq!(answer["decision"], "WAITS", "{answer}");
        answer["reason"].clone()
    }

    async fn leaves_again(&self, account: i64, movement: i64) -> Value {
        let batches = self.batches();
        let batch = batches.made_from(self.merchant(), account).await;
        let (status, answer) = batches.granted_to(&batch, account).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["decision"], "GRANTED_NOW", "{answer}");
        batches.is_told(&batch, "MOVEMENT", movement).await;
        batch
    }

    fn again(&self, step: &str, batch: &Value) -> Vec<String> {
        let batch_id = batch["batchId"].as_str().unwrap();
        let mut keys: Vec<_> = self
            .granted
            .in_order()
            .iter()
            .map(|id| format!("{step}:payout:{id}:batch:{batch_id}"))
            .collect();
        keys.sort();
        keys
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn returned_money_joins_the_next_batch_when_its_three_conditions_hold_and_not_before() {
    let returned = Returned::not_yet_on_a_statement().await;
    let batches = returned.batches();

    assert_eq!(
        returned
            .waits(ANOTHER_ACCOUNT, returned.batches().later().await)
            .await,
        "RETURN_NOT_ON_THE_STATEMENT"
    );
    batches.matches_a_line(RETURN_REQUEST, RETURN_NUMBER).await;
    for (account, since) in [
        (ACCOUNT, returned.batches().later().await),
        (ACCOUNT, None),
        (ANOTHER_ACCOUNT, None),
        (
            ANOTHER_ACCOUNT,
            Some(returned.batches().registered(Duration::days(-1)).await),
        ),
    ] {
        assert_eq!(
            returned.waits(account, since.clone()).await,
            "NEW_ACCOUNT_NEEDED",
            "{account} {since:?}"
        );
    }
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_draft")
            .await,
        1
    );

    let again = returned.leaves_again(ANOTHER_ACCOUNT, 81).await;

    assert_eq!(again["amount"], ALL);
    assert_eq!(
        names(batches.items(&again).await),
        returned.granted.in_order()
    );
    assert_eq!(batches.sent_again(&again).await, [true; 3]);
    assert_eq!(
        batches.keys_like("confirmed:payout:%:batch:%").await,
        returned.again("confirmed", &again)
    );
    assert_eq!(batches.confirmed().await, 6);
    assert_eq!(batches.returned().await, 3);
    assert_eq!(batches.left_the_bank().await, ALL);
    assert_eq!(batches.unresolved().await, 0);
    returned.granted.balances().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn returned_money_waits_while_its_return_is_not_posted_or_its_batch_is_held() {
    let returned = Returned {
        granted: Granted::start().await,
    };
    let batches = returned.batches();
    batches
        .is_told(&returned.granted.batch, "MOVEMENT", MOVEMENT)
        .await;
    returned.granted.told("RETURN", MOVEMENT).await;
    batches.matches_a_line(RETURN_REQUEST, RETURN_NUMBER).await;
    batches.a_day_passes().await;

    assert_eq!(
        returned
            .waits(ANOTHER_ACCOUNT, returned.batches().later().await)
            .await,
        "LAST_BATCH_UNFINISHED"
    );
    batches.post_the_payments().await;
    assert_eq!(
        batches.tell(&returned.granted.batch, "HOLD", 1).await,
        StatusCode::OK
    );
    assert_eq!(
        returned
            .waits(ANOTHER_ACCOUNT, returned.batches().later().await)
            .await,
        "HELD_BY_EVIDENCE"
    );
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_draft")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_is_in_one_batch_at_a_time_though_two_instances_ask_at_once() {
    let returned = Returned::start().await;
    let batches = returned.batches();
    let since = returned.batches().later().await;
    let body = {
        let mut body = batches
            .make_body(returned.merchant(), ANOTHER_ACCOUNT)
            .await;
        body["accountCurrentSince"] = json!(since);
        body
    };

    let asked: Vec<_> = (0..4)
        .map(|_| sent(batches.post(&batches.payment, "/ledger/payout-batches", &body)))
        .collect();
    let mut answers = Vec::new();
    for answer in asked {
        answers.push(answer.await.unwrap());
    }

    let drafts: std::collections::BTreeSet<_> = answers
        .iter()
        .filter(|(status, _)| *status == StatusCode::OK)
        .map(|(_, answer)| answer["draft"]["batchId"].to_string())
        .collect();
    assert_eq!(drafts.len(), 1, "{answers:?}");
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_draft")
            .await,
        2
    );
    assert_eq!(batches.unreleased_twice().await, 0);
    let third = batches
        .make_from(
            returned.merchant(),
            THIRD_ACCOUNT,
            returned.batches().later().await,
        )
        .await;
    assert_eq!(
        json!([third["draft"]["batchId"].to_string()]),
        json!(drafts),
        "{third}"
    );
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_draft")
            .await,
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn money_that_comes_back_a_second_time_is_taken_back_and_leaves_a_third_time() {
    let returned = Returned::start().await;
    let batches = returned.batches();
    let second = returned.leaves_again(ANOTHER_ACCOUNT, 81).await;

    batches.is_told(&second, "RETURN", 81).await;

    assert_eq!(
        batches.keys_like("returned:payout:%:batch:%").await,
        returned.again("returned", &second)
    );
    assert_eq!(batches.returned().await, 6);
    assert_eq!(batches.left_the_bank().await, 0);
    returned.granted.balances().await;
    batches.a_day_passes().await;
    assert_eq!(
        returned
            .waits(THIRD_ACCOUNT, returned.batches().later().await)
            .await,
        "RETURN_NOT_ON_THE_STATEMENT"
    );
    batches.matches_a_line("return-81", 1081).await;
    assert_eq!(
        returned
            .waits(ANOTHER_ACCOUNT, returned.batches().later().await)
            .await,
        "NEW_ACCOUNT_NEEDED"
    );

    let third = returned.leaves_again(THIRD_ACCOUNT, 91).await;

    assert_eq!(batches.sent_again(&third).await, [true; 3]);
    let mut confirmed = returned.again("confirmed", &second);
    confirmed.extend(returned.again("confirmed", &third));
    confirmed.sort();
    assert_eq!(
        batches.keys_like("confirmed:payout:%:batch:%").await,
        confirmed
    );
    assert_eq!(batches.confirmed().await, 9);
    assert_eq!(batches.returned().await, 6);
    assert_eq!(batches.left_the_bank().await, ALL);
    returned.granted.balances().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_the_bank_changes_after_the_match_stops_the_money_at_every_step_before_it_leaves() {
    let returned = Returned::start().await;
    let batches = returned.batches();
    let since = returned.batches().later().await;
    let draft = batches
        .make_from(returned.merchant(), ANOTHER_ACCOUNT, since.clone())
        .await;
    assert_eq!(draft["decision"], "MAKING", "{draft}");
    batches
        .the_bank_changes_the_line(RETURN_NUMBER, RETURN_REQUEST, "ALLOCATED_LINE_CHANGED")
        .await;

    batches.post_the_payments().await;

    let dropped = batches
        .make_from(returned.merchant(), ANOTHER_ACCOUNT, since)
        .await;
    assert_eq!(dropped["decision"], "WAITS", "{dropped}");
    assert_eq!(dropped["reason"], "RETURN_NOT_ON_THE_STATEMENT");
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_item WHERE released_at IS NULL")
            .await,
        0
    );
    assert_eq!(batches.total("SELECT count(*) FROM payout_batch").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_made_batch_gets_no_grant_when_the_line_changed_or_the_account_is_the_returned_one() {
    let returned = Returned::start().await;
    let batches = returned.batches();
    let made = batches
        .made_from(returned.merchant(), ANOTHER_ACCOUNT)
        .await;

    let (status, answer) = batches.granted_to(&made, ACCOUNT).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    batches
        .the_bank_changes_the_line(RETURN_NUMBER, RETURN_REQUEST, "ALLOCATED_LINE_CHANGED")
        .await;
    let (status, answer) = batches.granted_to(&made, ANOTHER_ACCOUNT).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(batches.unresolved().await, 0);
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_reservation")
            .await,
        1
    );
    assert_eq!(batches.confirmed().await, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_asked_again_after_the_line_of_the_return_changed_only_lets_the_bank_be_asked() {
    for detail in ["ALLOCATED_LINE_CHANGED", "ALLOCATED_LINE_WITHDRAWN"] {
        let returned = Returned::start().await;
        let batches = returned.batches();
        let made = batches
            .made_from(returned.merchant(), ANOTHER_ACCOUNT)
            .await;
        let (status, first) = batches.granted_to(&made, ANOTHER_ACCOUNT).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["decision"], "GRANTED_NOW", "{first}");
        let (_, again) = batches.granted_to(&made, ANOTHER_ACCOUNT).await;
        assert_eq!(again["decision"], "GRANTED_NOW", "{again}");
        let unresolved = batches.unresolved().await;

        batches
            .the_bank_changes_the_line(RETURN_NUMBER, RETURN_REQUEST, detail)
            .await;
        let (status, answer) = batches.granted_to(&made, ANOTHER_ACCOUNT).await;

        assert_eq!(status, StatusCode::OK, "{detail} {answer}");
        assert_eq!(answer["decision"], "INQUIRE_ONLY", "{detail} {answer}");
        assert_eq!(batches.unresolved().await, unresolved, "{detail}");
        assert_eq!(
            batches
                .total("SELECT count(*) FROM payout_batch_reservation")
                .await,
            2,
            "{detail}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_told_again_after_the_money_left_again_books_nothing_twice() {
    let returned = Returned::start().await;
    let batches = returned.batches();
    let second = returned.leaves_again(ANOTHER_ACCOUNT, 81).await;
    let entries = batches.total("SELECT count(*) FROM ledger_entry").await;
    let commands = batches.total("SELECT count(*) FROM ledger_command").await;

    for _ in 0..2 {
        batches
            .is_told(&returned.granted.batch, "MOVEMENT", MOVEMENT)
            .await;
        batches
            .is_told(&returned.granted.batch, "RETURN", MOVEMENT)
            .await;
        batches.is_told(&second, "MOVEMENT", 81).await;
    }

    assert_eq!(
        batches.total("SELECT count(*) FROM ledger_entry").await,
        entries
    );
    assert_eq!(
        batches.total("SELECT count(*) FROM ledger_command").await,
        commands
    );
    assert_eq!(batches.confirmed().await, 6);
    assert_eq!(batches.returned().await, 3);
    assert_eq!(batches.left_the_bank().await, ALL);
    assert_eq!(batches.unreleased_twice().await, 0);
    assert_eq!(batches.read(&second).await["held"], json!(null));
    assert_eq!(
        batches.read(&returned.granted.batch).await["held"],
        json!(null)
    );
    returned.granted.balances().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn returned_money_and_the_payouts_of_a_cancelled_batch_leave_together_each_under_its_own_key()
{
    let returned = Returned::start().await;
    let batches = returned.batches();
    let fresh = batches.recorded(returned.merchant(), PRICE).await;
    let cancelled = batches
        .made_from(returned.merchant(), ANOTHER_ACCOUNT)
        .await;
    assert_eq!(cancelled["amount"], ALL + PRICE);
    let (status, answer) = batches.granted_to(&cancelled, ANOTHER_ACCOUNT).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    batches.is_told(&cancelled, "CANCELLATION", 82).await;
    assert_eq!(batches.confirmed().await, 3);
    batches.a_day_passes().await;

    let together = returned.leaves_again(ANOTHER_ACCOUNT, 83).await;

    assert_eq!(together["amount"], ALL + PRICE);
    assert_eq!(
        batches.keys_like("confirmed:payout:%:batch:%").await,
        returned.again("confirmed", &together)
    );
    assert_eq!(
        batches
            .keys_like(&format!("confirmed:payout:{}%", fresh.payment_id))
            .await,
        [format!("confirmed:payout:{}", fresh.payment_id)]
    );
    let again: i64 = batches
        .sent_again(&together)
        .await
        .into_iter()
        .map(i64::from)
        .sum();
    assert_eq!(again, 3);
    assert_eq!(batches.confirmed().await, 7);
    assert_eq!(batches.returned().await, 3);
    assert_eq!(batches.left_the_bank().await, ALL + PRICE);
    returned.granted.balances().await;
}

const PROGRESS: &str = "/ledger/payout-progress/batches";

impl Returned {
    async fn progress(&self) -> Value {
        let id = self.granted.batch["batchId"].as_str().unwrap();
        let (status, answer) = self.batches().money.get(&format!("{PROGRESS}/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        json!([
            answer["batch"]["stage"],
            answer["batch"]["stuck"],
            answer["batch"]["takenAgain"],
            answer["batch"]["merchantWaitsFor"]
        ])
    }

    async fn stuck(&self) -> Vec<Value> {
        let (status, answer) = self
            .batches()
            .money
            .get(&format!("{PROGRESS}?stuck=true"))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["batches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|batch| batch["batchId"].clone())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_returned_batch_is_stuck_and_says_what_it_waits_for_until_a_later_batch_takes_its_payments()
 {
    let returned = Returned::not_yet_on_a_statement().await;
    let batches = returned.batches();
    let first = returned.granted.batch["batchId"].clone();
    returned
        .waits(ANOTHER_ACCOUNT, returned.batches().later().await)
        .await;

    assert_eq!(
        returned.progress().await,
        json!(["RETURNED", true, false, "RETURN_NOT_ON_THE_STATEMENT"])
    );
    assert_eq!(returned.stuck().await, std::slice::from_ref(&first));
    batches.matches_a_line(RETURN_REQUEST, RETURN_NUMBER).await;
    returned.waits(ACCOUNT, None).await;
    assert_eq!(
        returned.progress().await,
        json!(["RETURNED", true, false, "NEW_ACCOUNT_NEEDED"])
    );
    let since = returned.batches().later().await;
    let draft = batches
        .make_from(returned.merchant(), ANOTHER_ACCOUNT, since.clone())
        .await;
    assert_eq!(draft["decision"], "MAKING", "{draft}");
    assert_eq!(returned.stuck().await, std::slice::from_ref(&first));

    batches.post_the_payments().await;

    assert_eq!(
        returned.progress().await,
        json!(["RETURNED", false, true, null])
    );
    assert_eq!(returned.stuck().await, Vec::<Value>::new());
    let id = first.as_str().unwrap();
    let (_, payments) = batches
        .money
        .get(&format!("{PROGRESS}/{id}/payments"))
        .await;
    let states: Vec<_> = payments["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|payment| payment["state"].clone())
        .collect();
    assert_eq!(states, ["RETURNED"; 3], "{payments}");
    let sealed = batches
        .make_from(returned.merchant(), ANOTHER_ACCOUNT, since)
        .await;
    let (status, answer) = batches.granted_to(&sealed["batch"], ANOTHER_ACCOUNT).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    batches.is_told(&sealed["batch"], "CANCELLATION", 81).await;
    assert_eq!(returned.stuck().await, [first]);
    assert_eq!(returned.progress().await[1], true);
}

impl Batches {
    async fn says_of_its_first_payment(&self, batch: &Value, sent_again: bool) {
        let changed = sqlx::query(
            "UPDATE payout_batch_item SET sent_again = $2 WHERE batch_id::text = $1 \
               AND payment_id = (SELECT min(payment_id) FROM payout_batch_item WHERE batch_id::text = $1)",
        )
        .bind(batch["batchId"].as_str().unwrap())
        .bind(sent_again)
        .execute(self.money.owner.pool())
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_whose_item_does_not_say_that_its_payment_was_sent_before_gets_no_grant() {
    let returned = Returned::start().await;
    let batches = returned.batches();
    let made = batches
        .made_from(returned.merchant(), ANOTHER_ACCOUNT)
        .await;
    batches.says_of_its_first_payment(&made, false).await;

    let (status, answer) = batches.granted_to(&made, ANOTHER_ACCOUNT).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_reservation")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_whose_item_says_of_a_first_transfer_that_it_is_sent_again_gets_no_grant() {
    let many = 1_000_000 * PRICE;
    let batches = Batches::with_limits(many, many, many).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let made = batches.made(&merchant).await;
    batches.says_of_its_first_payment(&made, true).await;

    let (status, answer) = batches.granted_to(&made, ACCOUNT).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    batches.says_of_its_first_payment(&made, false).await;
    let (status, answer) = batches.granted_to(&made, ACCOUNT).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_gets_no_grant_when_the_batch_its_payments_left_has_no_evidence_of_a_return() {
    let returned = Returned::start().await;
    let batches = returned.batches();
    let made = batches
        .made_from(returned.merchant(), ANOTHER_ACCOUNT)
        .await;
    let gone = sqlx::query("DELETE FROM payout_batch_evidence WHERE kind = 'RETURN'")
        .execute(batches.money.owner.pool())
        .await
        .unwrap();
    assert_eq!(gone.rows_affected(), 1);

    let (status, answer) = batches.granted_to(&made, ANOTHER_ACCOUNT).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_reservation")
            .await,
        1
    );
}
