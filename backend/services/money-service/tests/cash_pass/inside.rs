use money_service::domain::Entry;

use super::{
    pairing::{Item, NOON_OF_D1, NOON_OF_D2, WHOLE, item, posting, turned, unmatched, until},
    *,
};

const SENDER: &str = "7";
const RECEIVER: &str = "8";

#[derive(Clone)]
pub(super) struct Change {
    id: String,
    member: &'static str,
    kind: &'static str,
    status: &'static str,
    amount: i64,
    refunds: Option<String>,
    asked: Option<&'static str>,
    result: &'static str,
    entries: Vec<String>,
}

impl Change {
    fn of(id: &str, member: &'static str, kind: &'static str, asked: &'static str) -> Self {
        Self {
            id: id.to_owned(),
            member,
            kind,
            status: "SUCCEEDED",
            amount: 500,
            refunds: None,
            asked: Some(asked),
            result: "SUCCEEDED",
            entries: vec![id.to_owned()],
        }
    }

    fn ended(mut self, status: &'static str) -> Self {
        self.status = status;
        self.result = status;
        self
    }

    fn naming(mut self, entries: &[&str]) -> Self {
        self.entries = entries.iter().map(|key| (*key).to_owned()).collect();
        self
    }

    pub(super) fn sql(&self) -> String {
        let refunds = self
            .refunds
            .as_ref()
            .map_or("NULL".to_owned(), |refunded| format!("'{refunded}'"));
        let change = format!(
            "INSERT INTO wallet_change (request_id, membership_id, change_type, status, amount, \
               refunded_request_id, requested_at) \
             VALUES ('{}', {}, '{}', '{}', {}, {refunds}, now())",
            self.id, self.member, self.kind, self.status, self.amount
        );
        match self.asked {
            Some(asked) => format!(
                "{change}; INSERT INTO ledger_command (scope, business_id, operation, fingerprint, \
                   fingerprint_version, result, entry_keys) \
                 VALUES ('CHANGE', '{}', '{asked}', 'print', 1, '{}', ARRAY[{}]::text[])",
                self.id,
                self.result,
                self.entries
                    .iter()
                    .map(|entry| format!("'{entry}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => change,
        }
    }
}

fn debit_of(remittance: &str) -> String {
    format!("remittance-{remittance}-decrease")
}

fn credit_of(remittance: &str) -> String {
    format!("remittance-{remittance}-increase")
}

fn debited(remittance: &str) -> Change {
    Change::of(&debit_of(remittance), SENDER, "DECREASE", "DEBIT_TO_BANK")
}

fn credited(remittance: &str) -> Change {
    Change::of(&credit_of(remittance), RECEIVER, "INCREASE", "CREDIT")
}

pub(super) fn transfer(remittance: &str, amount: i64) -> [Change; 2] {
    [debited(remittance), credited(remittance)].map(|change| Change { amount, ..change })
}

fn refunded(remittance: &str) -> Change {
    Change {
        refunds: Some(debit_of(remittance)),
        ..Change::of(
            &format!("refund-{remittance}"),
            SENDER,
            "INCREASE",
            "REFUND",
        )
    }
}

fn top_up(id: &str, amount: i64) -> Change {
    Change {
        amount,
        ..Change::of(id, RECEIVER, "INCREASE", "TOP_UP")
    }
}

pub(super) fn given_up(id: &str, amount: i64) -> Change {
    top_up(id, amount).ended("FAILED").naming(&[])
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Pair {
    kind: String,
    business: String,
    first: String,
    second: String,
    amount: i64,
}

fn pair(kind: &str, business: &str, first: &str, second: &str, amount: i64) -> Pair {
    Pair {
        kind: kind.to_owned(),
        business: business.to_owned(),
        first: first.to_owned(),
        second: second.to_owned(),
        amount,
    }
}

impl Books {
    async fn remitted(&self, remittance: &str, debit: &Change, credit: &Change, currency: &str) {
        self.remitted_at(remittance, debit, credit, currency, NOON_OF_D1)
            .await;
    }

    pub(super) async fn remitted_at(
        &self,
        remittance: &str,
        debit: &Change,
        credit: &Change,
        currency: &str,
        at: &str,
    ) {
        let debit_entry = Entry::wallet_to_bank(&debit.id, SENDER, debit.amount);
        let credit_entry = if credit.refunds.is_some() {
            Entry::wallet_to_bank(&debit_of(remittance), SENDER, credit.amount)
                .reversed_as(&credit.id)
        } else {
            Entry::bank_to_wallet(&credit.id, RECEIVER, credit.amount)
        };
        self.sql(&format!(
            "{}; {}",
            posting(&debit_entry, at, "KRW"),
            debit.sql()
        ))
        .await;
        self.sql(&format!(
            "{}; {}",
            posting(&credit_entry, at, currency),
            credit.sql()
        ))
        .await;
    }

    async fn pairs(&self) -> Vec<Pair> {
        sqlx::query_as(
            "SELECT kind, business_id AS business, \
               coalesce(first_entry_key, first_transaction_number::text) AS first, \
               coalesce(second_entry_key, second_transaction_number::text) AS second, \
               first_amount AS amount \
             FROM cash_internal_pair ORDER BY pair_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn open_named(&self) -> Vec<String> {
        self.open_items()
            .await
            .into_iter()
            .map(|item| item.named)
            .collect()
    }

    async fn credited_after_a_hold(&self, id: &str, amount: i64) {
        self.sql(&format!(
            "{}; {}",
            posting(&Entry::recharge_released(id, amount), NOON_OF_D2, "KRW"),
            posting(
                &Entry::bank_to_wallet(id, RECEIVER, amount),
                NOON_OF_D2,
                "KRW"
            )
        ))
        .await;
    }
}

fn held(id: &str) -> String {
    format!("held:{id}")
}

fn released(id: &str) -> String {
    format!("released:{id}")
}

fn names(named: &[String]) -> Vec<&str> {
    named.iter().map(String::as_str).collect()
}

#[tokio::test]
async fn a_transfer_between_members_leaves_nothing_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .remitted("41", &debited("41"), &credited("41"), "KRW")
        .await;

    assert_eq!(turned(&pass).await, WHOLE);

    assert!(books.open_items().await.is_empty());
    assert_eq!(
        books.pairs().await,
        [pair(
            "MEMBER_REMITTANCE_RECEIVED",
            "41",
            &debit_of("41"),
            &credit_of("41"),
            -500
        )]
    );
    let evidence: (bool, bool, String, String) = sqlx::query_as(
        "SELECT pair.first_xid = entry.posting_xid, pair.first_line_id = line.line_id, pair.side, \
           pair.first_day::text \
         FROM cash_internal_pair pair JOIN ledger_entry entry ON entry.entry_key = pair.first_entry_key \
         JOIN ledger_line line ON line.entry_key = entry.entry_key AND line.account_type = 'BANK'",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(evidence, (true, true, "LEDGER".to_owned(), D1.to_owned()));
    assert!(books.matched().await.is_empty());

    let written = books.written().await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.written().await, written);
    assert_eq!(books.pairs().await.len(), 1);
}

#[tokio::test]
async fn a_transfer_between_members_that_was_refunded_leaves_nothing_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .remitted("41", &debited("41"), &refunded("41"), "KRW")
        .await;

    assert_eq!(turned(&pass).await, WHOLE);

    assert!(books.open_items().await.is_empty());
    assert_eq!(
        books.pairs().await,
        [pair(
            "MEMBER_REMITTANCE_REFUNDED",
            "41",
            &debit_of("41"),
            "refund-41",
            -500
        )]
    );
}

#[tokio::test]
async fn a_transfer_with_one_thing_not_as_recorded_stays_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .remitted("ok", &debited("ok"), &credited("ok"), "KRW")
        .await;
    let other_amount = Change {
        amount: 400,
        ..credited("amount")
    };
    books
        .remitted("amount", &debited("amount"), &other_amount, "KRW")
        .await;
    books
        .remitted(
            "currency",
            &debited("currency"),
            &credited("currency"),
            "USD",
        )
        .await;
    let other_kind = Change {
        kind: "DECREASE",
        ..credited("kind")
    };
    books
        .remitted("kind", &debited("kind"), &other_kind, "KRW")
        .await;
    let other_command = Change {
        asked: Some("TOP_UP"),
        ..credited("command")
    };
    books
        .remitted("command", &debited("command"), &other_command, "KRW")
        .await;
    let other_member = Change {
        member: "9",
        ..refunded("member")
    };
    books
        .remitted("member", &debited("member"), &other_member, "KRW")
        .await;
    books
        .remitted(
            "pending",
            &debited("pending"),
            &credited("pending").ended("PENDING"),
            "KRW",
        )
        .await;
    books
        .remitted(
            "debit-pending",
            &debited("debit-pending").ended("PENDING"),
            &credited("debit-pending"),
            "KRW",
        )
        .await;
    let not_commanded = Change {
        asked: None,
        ..credited("no-command")
    };
    books
        .remitted("no-command", &debited("no-command"), &not_commanded, "KRW")
        .await;
    books
        .remitted(
            "unnamed",
            &debited("unnamed"),
            &credited("unnamed").naming(&[]),
            "KRW",
        )
        .await;
    let of_another = Change {
        refunds: Some(debit_of("elsewhere")),
        ..refunded("other")
    };
    books
        .remitted("other", &debited("other"), &of_another, "KRW")
        .await;
    books
        .remitted("third", &debited("third"), &credited("third"), "KRW")
        .await;
    books
        .sql(&format!(
            "{}; {}",
            posting(
                &Entry::wallet_to_bank(&debit_of("third"), SENDER, 500).reversed_as("refund-third"),
                NOON_OF_D1,
                "KRW"
            ),
            refunded("third").sql()
        ))
        .await;

    assert_eq!(turned(&pass).await, WHOLE);

    assert_eq!(
        books.pairs().await,
        [pair(
            "MEMBER_REMITTANCE_RECEIVED",
            "ok",
            &debit_of("ok"),
            &credit_of("ok"),
            -500
        )]
    );
    let mut expected: Vec<String> = [
        "amount",
        "currency",
        "kind",
        "command",
        "pending",
        "debit-pending",
        "no-command",
        "unnamed",
        "third",
    ]
    .iter()
    .flat_map(|remittance| [debit_of(remittance), credit_of(remittance)])
    .chain([
        debit_of("member"),
        "refund-member".to_owned(),
        debit_of("other"),
        "refund-other".to_owned(),
        "refund-third".to_owned(),
    ])
    .collect();
    expected.sort();
    assert_eq!(books.open_named().await, names(&expected));

    books
        .sql(&format!(
            "UPDATE wallet_change SET status = 'SUCCEEDED' WHERE request_id = '{0}'; \
             UPDATE ledger_command SET result = 'SUCCEEDED' WHERE business_id = '{0}'",
            credit_of("pending")
        ))
        .await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 2);
    expected.retain(|named| *named != debit_of("pending") && *named != credit_of("pending"));
    assert_eq!(books.open_named().await, names(&expected));
}

#[tokio::test]
async fn a_withdrawal_that_was_refunded_is_not_closed_as_a_transfer() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let withdrawn = Change::of("withdrawal-1", SENDER, "DECREASE", "DEBIT_TO_BANK");
    let given_back = Change {
        refunds: Some("withdrawal-1".to_owned()),
        ..Change::of("refund-w1", SENDER, "INCREASE", "REFUND")
    };
    books
        .sql(&format!(
            "{}; {}; {}; {}",
            posting(
                &Entry::wallet_to_bank("withdrawal-1", SENDER, 500),
                NOON_OF_D1,
                "KRW"
            ),
            withdrawn.sql(),
            posting(
                &Entry::wallet_to_bank("withdrawal-1", SENDER, 500).reversed_as("refund-w1"),
                NOON_OF_D1,
                "KRW"
            ),
            given_back.sql()
        ))
        .await;

    assert_eq!(turned(&pass).await, WHOLE);

    assert!(books.pairs().await.is_empty());
    assert_eq!(books.open_named().await, ["refund-w1", "withdrawal-1"]);
    assert_eq!(
        books
            .counted(
                "SELECT count(*) FROM cash_item WHERE pair_key IS NULL AND entry_key = 'refund-w1'"
            )
            .await,
        1
    );
}

#[tokio::test]
async fn a_held_top_up_that_was_credited_leaves_nothing_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books
        .posted(&Entry::recharge_held("a", 300), NOON_OF_D1)
        .await;
    books.credited_after_a_hold("a", 300).await;
    books
        .sql(
            &top_up("a", 300)
                .naming(&["held:a", "released:a", "a"])
                .sql(),
        )
        .await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.open_items().await.is_empty());
    assert_eq!(
        books.pairs().await,
        [pair("HELD_TOP_UP_CREDITED", "a", "released:a", "a", -300)]
    );
    assert_eq!(
        books.matched().await,
        [("recharge-a".to_owned(), 1, "held:a".to_owned())]
    );
}

#[tokio::test]
async fn a_hold_judged_ambiguous_is_paired_after_its_pair_closes() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books
        .posted(&Entry::recharge_held("a", 300), NOON_OF_D1)
        .await;
    books.credited_after_a_hold("a", 300).await;
    books
        .sql(
            &top_up("a", 300)
                .ended("PENDING")
                .naming(&["held:a", "released:a", "a"])
                .sql(),
        )
        .await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let several = |named: &str, request: &str, amount| {
        item(
            named,
            Some(request),
            amount,
            "AMBIGUOUS",
            Some("SEVERAL_CANDIDATES"),
        )
    };
    assert_eq!(
        books.open_items().await,
        [
            several("1", "recharge-a", 300),
            several("a", "recharge-a", 300),
            several("held:a", "recharge-a", 300),
            unmatched("released:a", "recharge-a-refund", -300),
        ]
    );
    assert!(books.pairs().await.is_empty());

    books
        .sql(
            "UPDATE wallet_change SET status = 'SUCCEEDED' WHERE request_id = 'a'; \
             UPDATE ledger_command SET result = 'SUCCEEDED' WHERE business_id = 'a'",
        )
        .await;
    assert_eq!(turned(&pass).await, WHOLE);

    assert!(books.open_items().await.is_empty());
    assert_eq!(books.pairs().await.len(), 1);
    assert_eq!(
        books.matched().await,
        [("recharge-a".to_owned(), 1, "held:a".to_owned())]
    );
}

#[tokio::test]
async fn a_held_top_up_with_one_thing_not_as_recorded_stays_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let all = |id: &str| [held(id), released(id), id.to_owned()];
    for id in ["amount", "kind", "pending", "unnamed", "apart", "nobody"] {
        books
            .posted(&Entry::recharge_held(id, 300), NOON_OF_D1)
            .await;
    }
    books
        .sql(&format!(
            "{}; {}",
            posting(&Entry::recharge_released("amount", 300), NOON_OF_D2, "KRW"),
            posting(
                &Entry::bank_to_wallet("amount", RECEIVER, 299),
                NOON_OF_D2,
                "KRW"
            )
        ))
        .await;
    for id in ["kind", "pending", "unnamed", "nobody"] {
        books.credited_after_a_hold(id, 300).await;
    }
    books
        .posted(&Entry::recharge_released("apart", 300), NOON_OF_D2)
        .await;
    books
        .posted(&Entry::bank_to_wallet("apart", RECEIVER, 300), NOON_OF_D2)
        .await;
    let records = [
        Change {
            amount: 299,
            ..top_up("amount", 300).naming(&names(&all("amount")))
        },
        Change {
            asked: Some("CREDIT"),
            ..top_up("kind", 300).naming(&names(&all("kind")))
        },
        top_up("pending", 300)
            .ended("PENDING")
            .naming(&names(&all("pending"))),
        top_up("unnamed", 300).naming(&["held:unnamed", "released:unnamed"]),
        top_up("apart", 300).naming(&names(&all("apart"))),
    ];
    for record in records {
        books.sql(&record.sql()).await;
    }

    assert_eq!(turned(&pass).await, WHOLE);

    assert!(books.pairs().await.is_empty());
    assert_eq!(books.open_items().await.len(), 18);
}

#[tokio::test]
async fn a_top_up_refunded_before_any_entry_leaves_nothing_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-x", 300)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-x-refund", -300)]);
    books.sql(&given_up("x", 300).sql()).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));

    assert!(books.open_items().await.is_empty());
    assert_eq!(
        books.pairs().await,
        [pair("TOP_UP_REFUNDED_BEFORE_ANY_ENTRY", "x", "1", "2", 300)]
    );
    let evidence: (String, String, i32, i32, String, String, String) = sqlx::query_as(
        "SELECT side, first_day::text, first_revision, second_revision, second_day::text, \
           first_request_id, second_request_id FROM cash_internal_pair",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        evidence,
        (
            "BANK".to_owned(),
            D1.to_owned(),
            1,
            1,
            D2.to_owned(),
            "recharge-x".to_owned(),
            "recharge-x-refund".to_owned()
        )
    );
    assert!(books.matched().await.is_empty());

    let written = books.written().await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.written().await, written);
}

#[tokio::test]
async fn a_top_up_still_pending_keeps_both_lines_of_the_bank_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (1, "recharge-pending", 300),
            (2, "recharge-pending-refund", -300),
            (3, "recharge-amount", 300),
            (4, "recharge-amount-refund", -299),
            (5, "recharge-record", 300),
            (6, "recharge-record-refund", -300),
            (7, "recharge-kind", 300),
            (8, "recharge-kind-refund", -300),
            (9, "recharge-named", 300),
            (10, "recharge-named-refund", -300),
            (11, "recharge-nobody", 300),
            (12, "recharge-nobody-refund", -300),
            (13, "recharge-twice", 300),
            (14, "recharge-twice-refund", -300),
            (15, "recharge-twice-refund", -300),
            (16, "recharge-unasked", 300),
            (17, "recharge-unasked-refund", -300),
        ],
    );
    let records = [
        given_up("pending", 300).ended("PENDING"),
        given_up("amount", 300),
        given_up("record", 301),
        Change {
            kind: "DECREASE",
            ..given_up("kind", 300)
        },
        given_up("named", 300).naming(&["held:named"]),
        given_up("twice", 300),
        Change {
            asked: None,
            ..given_up("unasked", 300)
        },
    ];
    for record in records {
        books.sql(&record.sql()).await;
    }

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.pairs().await.is_empty());
    assert_eq!(books.open_items().await.len(), 17);

    books
        .sql(
            "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'pending'; \
             UPDATE ledger_command SET result = 'FAILED' WHERE business_id = 'pending'",
        )
        .await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 1);
    assert_eq!(books.open_items().await.len(), 15);
}

#[tokio::test]
async fn a_top_up_with_an_entry_is_not_closed_by_its_two_lines() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
    );
    books
        .posted(&Entry::recharge_held("x", 300), NOON_OF_D1)
        .await;
    books.sql(&given_up("x", 300).sql()).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.pairs().await.is_empty());
    assert_eq!(
        books.matched().await,
        [("recharge-x".to_owned(), 1, "held:x".to_owned())]
    );
    assert_eq!(
        books.open_items().await,
        [unmatched("2", "recharge-x-refund", -300)]
    );
}

async fn refunded_before_any_entry(id: &str) -> (Books, CashPass) {
    let (books, pass) = Books::pinned_on(&[]).await;
    let charge = format!("recharge-{id}");
    let refund = format!("recharge-{id}-refund");
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, charge.as_str(), 300), (2, refund.as_str(), -300)],
    );
    books.sql(&given_up(id, 300).sql()).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.pairs().await.len(), 1);
    (books, pass)
}

#[tokio::test]
async fn a_hold_that_comes_after_the_refund_was_paired_stays_open_until_it_is_released() {
    let (books, pass) = refunded_before_any_entry("x").await;
    books
        .sql(&format!(
            "{}; UPDATE ledger_command SET entry_keys = ARRAY['held:x'] WHERE business_id = 'x'",
            posting(&Entry::recharge_held("x", 300), NOON_OF_D2, "KRW")
        ))
        .await;

    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(
        books.open_items().await,
        [unmatched("held:x", "recharge-x", 300)]
    );

    books
        .sql(&format!(
            "{}; UPDATE ledger_command SET entry_keys = ARRAY['held:x', 'released:x'] \
             WHERE business_id = 'x'",
            posting(&Entry::recharge_released("x", 300), NOON_OF_D2, "KRW")
        ))
        .await;
    assert_eq!(turned(&pass).await, WHOLE);

    assert!(books.open_items().await.is_empty());
    assert_eq!(
        books.pairs().await[1],
        pair(
            "HOLD_RELEASED_AFTER_ITS_REFUND",
            "x",
            "held:x",
            "released:x",
            300
        )
    );
    assert_eq!(
        books
            .counted(
                "SELECT count(*) FROM cash_internal_pair late JOIN cash_internal_pair refund \
                   ON refund.pair_id = late.proven_by_pair \
                 WHERE refund.kind = 'TOP_UP_REFUNDED_BEFORE_ANY_ENTRY'"
            )
            .await,
        1
    );
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn a_hold_released_without_a_paired_refund_is_left_to_the_lines_of_the_bank() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .sql(&format!(
            "{}; {}; {}",
            posting(&Entry::recharge_held("x", 300), NOON_OF_D1, "KRW"),
            posting(&Entry::recharge_released("x", 300), NOON_OF_D1, "KRW"),
            top_up("x", 300)
                .ended("FAILED")
                .naming(&["held:x", "released:x"])
                .sql()
        ))
        .await;

    assert_eq!(turned(&pass).await, WHOLE);

    assert!(books.pairs().await.is_empty());
    assert_eq!(books.open_named().await, ["held:x", "released:x"]);
}

#[tokio::test]
async fn a_credit_after_the_refund_was_paired_leaves_the_hold_open() {
    let (books, pass) = refunded_before_any_entry("x").await;
    books
        .posted(&Entry::recharge_held("x", 300), NOON_OF_D2)
        .await;
    books.credited_after_a_hold("x", 300).await;
    books
        .sql(
            "UPDATE wallet_change SET status = 'SUCCEEDED' WHERE request_id = 'x'; \
             UPDATE ledger_command SET result = 'SUCCEEDED', \
               entry_keys = ARRAY['held:x', 'released:x', 'x'] WHERE business_id = 'x'",
        )
        .await;

    assert_eq!(turned(&pass).await, WHOLE);

    assert_eq!(
        books.open_items().await,
        [unmatched("held:x", "recharge-x", 300)]
    );
    assert_eq!(books.pairs().await[1].kind, "HELD_TOP_UP_CREDITED");
}

#[tokio::test]
async fn a_hold_cannot_be_posted_between_the_check_and_the_pair() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
    );
    books.sql(&given_up("x", 300).sql()).await;
    let mut posting_the_hold = books.postgres.owner().await.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM wallet_change WHERE request_id = 'x' FOR UPDATE")
        .execute(&mut *posting_the_hold)
        .await
        .unwrap();

    let looking = tokio::spawn(async move { turned(&pass).await });
    until("the pass waits for the top-up", async || {
        books
            .counted(
                "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
                 AND query LIKE '%FROM wallet_change WHERE request_id = $1 FOR UPDATE%'",
            )
            .await
            == 1
    })
    .await;
    assert!(books.pairs().await.is_empty());
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "{}; UPDATE ledger_command SET entry_keys = ARRAY['held:x'] WHERE business_id = 'x'",
        posting(&Entry::recharge_held("x", 300), NOON_OF_D2, "KRW")
    )))
    .execute(&mut *posting_the_hold)
    .await
    .unwrap();
    posting_the_hold.commit().await.unwrap();

    assert_eq!(looking.await.unwrap(), Some(Looked::Whole { pinned: 1 }));
    assert!(books.pairs().await.is_empty());
    assert_eq!(books.open_items().await.len(), 2);
}

#[tokio::test]
async fn an_item_is_closed_by_an_allocation_or_by_a_pair_and_never_both() {
    let books = Books::started_on(&[]).await;
    let mut lines: Vec<(i64, String, i64)> = Vec::new();
    for n in 1..=12_i64 {
        let id = format!("h{n}");
        lines.push((n, format!("recharge-{id}"), 100 + n));
        books
            .posted(&Entry::recharge_held(&id, 100 + n), NOON_OF_D1)
            .await;
        books.credited_after_a_hold(&id, 100 + n).await;
        let all = [held(&id), released(&id), id.clone()];
        books
            .sql(&top_up(&id, 100 + n).naming(&names(&all)).sql())
            .await;
        books
            .remitted(&id, &debited(&id), &credited(&id), "KRW")
            .await;
        let gone = format!("g{n}");
        lines.push((100 + n, format!("recharge-{gone}"), 50));
        lines.push((200 + n, format!("recharge-{gone}-refund"), -50));
        books.sql(&given_up(&gone, 50).sql()).await;
    }
    let listed: Vec<(i64, &str, i64)> = lines
        .iter()
        .map(|(number, request, amount)| (*number, request.as_str(), *amount))
        .collect();
    books.bank.issue_lines(D1, 1, OPENING, &listed);
    let passes = [books.pass(QUICK), books.pass(QUICK), books.pass(QUICK)];

    let looked = tokio::join!(turned(&passes[0]), turned(&passes[1]), turned(&passes[2]));

    assert!([looked.0, looked.1, looked.2].contains(&Some(Looked::Whole { pinned: 1 })));
    assert_eq!(turned(&passes[0]).await, WHOLE);
    assert!(books.open_items().await.is_empty());
    assert_eq!(books.pairs().await.len(), 36);
    assert_eq!(books.matched().await.len(), 12);
    let closed_by: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT (SELECT count(*) FROM cash_internal_pair pair \
             WHERE item.item_id IN (pair.first_item, pair.second_item)), \
           (SELECT count(*) FROM expected_cash_movement expected WHERE expected.line_id = item.line_id) \
           + (SELECT count(*) FROM cash_allocation_bank bank \
             WHERE bank.transaction_number = item.transaction_number) \
         FROM cash_item item",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(closed_by.len(), 96);
    assert!(
        closed_by
            .iter()
            .all(|closed| matches!(closed, (1, 0) | (0, 1))),
        "{closed_by:?}"
    );
}

#[tokio::test]
async fn a_corrected_line_of_a_pair_is_reviewed_and_the_pair_stays() {
    let (books, pass) = refunded_before_any_entry("x").await;
    let pairs = books.pairs().await;

    books.bank.issue_lines(
        D1,
        2,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
    );
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert!(books.open_items().await.is_empty());

    books.bank.issue_lines(
        D1,
        3,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -250)],
    );
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(
        books.open_items().await,
        [item(
            "2",
            Some("recharge-x-refund"),
            -250,
            "AMBIGUOUS",
            Some("ALLOCATED_LINE_CHANGED")
        )]
    );
    assert_eq!(books.pairs().await, pairs);

    books
        .bank
        .issue_lines(D1, 4, OPENING, &[(2, "recharge-x-refund", -250)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let open: Vec<Item> = books.open_items().await;
    assert_eq!(
        open.iter()
            .map(|item| (item.named.as_str(), item.detail.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("1", Some("ALLOCATED_LINE_WITHDRAWN")),
            ("2", Some("ALLOCATED_LINE_CHANGED"))
        ]
    );
    assert_eq!(books.pairs().await, pairs);
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await, pairs);
}

#[tokio::test]
async fn lines_that_are_not_the_pinned_ones_when_they_are_read_again_are_not_paired() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
    );
    books.sql(&given_up("x", 300).ended("PENDING").sql()).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books
        .sql(
            "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'x'; \
             UPDATE ledger_command SET result = 'FAILED' WHERE business_id = 'x'",
        )
        .await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-y-refund", -300)],
    );

    turned(&pass).await;

    assert!(books.pairs().await.is_empty());
    assert_eq!(books.open_items().await.len(), 2);
}

#[tokio::test]
async fn a_line_kept_otherwise_than_its_verified_statement_says_is_not_paired() {
    for kept_otherwise in [
        "occurred_at = occurred_at + interval '1 second'",
        "statement_revision = statement_revision + 1",
    ] {
        let (books, pass) = Books::pinned_on(&[]).await;
        books.bank.issue_lines(
            D1,
            1,
            OPENING,
            &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
        );
        books.sql(&given_up("x", 300).ended("PENDING").sql()).await;
        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
        books
            .sql(&format!(
                "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'x'; \
                 UPDATE ledger_command SET result = 'FAILED' WHERE business_id = 'x'; \
                 UPDATE cash_item SET {kept_otherwise} WHERE transaction_number = 2"
            ))
            .await;

        assert_eq!(turned(&pass).await, WHOLE, "{kept_otherwise}");

        assert!(books.pairs().await.is_empty(), "{kept_otherwise}");
        assert_eq!(books.open_items().await.len(), 2, "{kept_otherwise}");
    }
}

#[tokio::test]
async fn a_line_of_a_pair_corrected_or_withdrawn_long_after_its_day_is_reviewed_and_the_pair_stays()
{
    let (books, pass) = refunded_before_any_entry("x").await;
    let pairs = books.pairs().await;
    for day in [D2, D3, D4, D5] {
        books.bank.issue_lines(day, 1, OPENING, &[]);
    }
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 4 }));
    books.counts_every_line_of_the_bank_once().await;

    books.bank.issue_lines(
        D1,
        2,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -250)],
    );
    let named_from_d2 = Some(incomplete(1, Incomplete::ChainNotVerified, Some(D2)));
    assert_eq!(turned(&pass).await, named_from_d2);
    assert_eq!(
        books.open_items().await,
        [item(
            "2",
            Some("recharge-x-refund"),
            -250,
            "AMBIGUOUS",
            Some("ALLOCATED_LINE_CHANGED")
        )]
    );
    assert_eq!(books.pairs().await, pairs);
    books.counts_every_line_of_the_bank_once().await;

    books
        .bank
        .issue_lines(D1, 3, OPENING, &[(2, "recharge-x-refund", -250)]);
    assert_eq!(turned(&pass).await, named_from_d2);
    let open = books.open_items().await;
    assert_eq!(
        open.iter()
            .map(|item| (item.named.as_str(), item.detail.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("1", Some("ALLOCATED_LINE_WITHDRAWN")),
            ("2", Some("ALLOCATED_LINE_CHANGED"))
        ]
    );
    assert_eq!(books.pairs().await, pairs);
    books.counts_every_line_of_the_bank_once().await;

    let written = books.written().await;
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(books.pairs().await, pairs);
    assert_eq!(books.written().await, written);
}

#[tokio::test]
async fn a_charge_and_a_refund_the_bank_lists_again_stay_open_and_the_look_goes_on() {
    let (books, pass) = refunded_before_any_entry("x").await;
    books.bank.issue_lines(
        D2,
        1,
        OPENING,
        &[
            (3, "recharge-x", 300),
            (4, "recharge-x-refund", -300),
            (5, "recharge-b", 20),
        ],
    );
    books
        .posted(&Entry::bank_to_wallet("b", RECEIVER, 20), NOON_OF_D2)
        .await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(books.pairs().await.len(), 1);
    assert_eq!(books.open_named().await, ["3", "4"]);
    assert_eq!(
        books.matched().await,
        [("recharge-b".to_owned(), 5, "b".to_owned())]
    );
    let asked = books.bank.state().asked.len();
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 1);
    assert_eq!(books.bank.state().asked[asked..], ["issues".to_owned()]);
}

#[tokio::test]
async fn a_second_pair_of_one_business_stays_open_and_the_look_goes_on() {
    let (books, pass) = refunded_before_any_entry("x").await;
    books
        .sql(&format!(
            "{}; {}; UPDATE ledger_command SET entry_keys = ARRAY['held:x', 'released:x'] \
             WHERE business_id = 'x'",
            posting(&Entry::recharge_held("x", 300), NOON_OF_D1, "KRW"),
            posting(&Entry::recharge_released("x", 300), NOON_OF_D1, "KRW")
        ))
        .await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 2);
    let (held_before, released_before) = (
        Entry::recharge_held_by_the_release_before("x", 300),
        Entry::recharge_released_by_the_release_before("x", 300),
    );
    books
        .sql(&format!(
            "{}; {}; UPDATE ledger_command SET entry_keys = entry_keys || ARRAY['{}', '{}'] \
             WHERE business_id = 'x'",
            posting(&held_before, NOON_OF_D1, "KRW"),
            posting(&released_before, NOON_OF_D1, "KRW"),
            held_before.key(),
            released_before.key()
        ))
        .await;
    books
        .posted(
            &Entry::wallet_to_bank(&debit_of("r"), SENDER, 500),
            NOON_OF_D1,
        )
        .await;
    books.sql(&debited("r").sql()).await;
    books
        .posted(
            &Entry::bank_to_wallet(&credit_of("r"), RECEIVER, 500),
            NOON_OF_D1,
        )
        .await;
    books.sql(&credited("r").sql()).await;

    assert_eq!(turned(&pass).await, WHOLE);

    let pairs = books.pairs().await;
    assert_eq!(pairs.len(), 3);
    assert_eq!(pairs[2].kind, "MEMBER_REMITTANCE_RECEIVED");
    let mut open = books.open_named().await;
    open.sort();
    let mut left = [
        held_before.key().to_owned(),
        released_before.key().to_owned(),
    ];
    left.sort();
    assert_eq!(open, left);
}

#[tokio::test]
async fn the_statements_are_read_again_only_for_a_top_up_whose_records_say_it_ended() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
    );
    books.sql(&given_up("x", 300).ended("PENDING").sql()).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let read_again = |books: &Books| books.bank.asked(&format!("lines {D1}"));
    let read = read_again(&books);

    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(read_again(&books), read);

    books
        .sql(
            "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'x'; \
             UPDATE ledger_command SET result = 'FAILED' WHERE business_id = 'x'",
        )
        .await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(read_again(&books), read + 1);
    assert_eq!(books.pairs().await.len(), 1);
}

#[tokio::test]
async fn a_day_that_cannot_be_read_again_for_a_pair_is_named_and_the_requests_are_matched() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
    );
    books
        .bank
        .issue_lines(D2, 1, closing, &[(3, "recharge-b", 20)]);
    books.sql(&given_up("x", 300).ended("PENDING").sql()).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    books
        .sql(
            "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'x'; \
             UPDATE ledger_command SET result = 'FAILED' WHERE business_id = 'x'",
        )
        .await;
    books
        .posted(&Entry::bank_to_wallet("b", RECEIVER, 20), NOON_OF_D2)
        .await;
    books.bank.state().not_kept.insert(D1.into());

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::StatementNotKept, Some(D1)))
    );
    assert!(books.pairs().await.is_empty());
    assert_eq!(
        books.matched().await,
        [("recharge-b".to_owned(), 3, "b".to_owned())]
    );

    books.bank.state().not_kept.clear();
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 1);
}

#[tokio::test]
async fn more_businesses_than_a_look_reads_keep_the_older_ones_waiting_behind_the_newer() {
    let books = Books::started_on(&[]).await;
    let pass = books.pass(CashTiming {
        most_pairs_of_a_look: 1,
        ..QUICK
    });
    assert_eq!(turned(&pass).await, WHOLE);
    books
        .remitted("older", &debited("older"), &credited("older"), "KRW")
        .await;
    books
        .remitted(
            "newer",
            &debited("newer"),
            &credited("newer").ended("PENDING"),
            "KRW",
        )
        .await;

    for _ in 0..2 {
        assert_eq!(turned(&pass).await, WHOLE);
        assert!(books.pairs().await.is_empty());
    }

    books
        .sql(&format!(
            "UPDATE wallet_change SET status = 'SUCCEEDED' WHERE request_id = '{0}'; \
             UPDATE ledger_command SET result = 'SUCCEEDED' WHERE business_id = '{0}'",
            credit_of("newer")
        ))
        .await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 1);
    assert_eq!(books.pairs().await[0].business, "newer");
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 2);
    assert!(books.open_items().await.is_empty());
}

#[tokio::test]
async fn a_top_up_whose_id_ends_like_a_refund_is_paired_by_its_own_two_lines() {
    for (ended, paired, open) in [
        (
            ["FAILED", "FAILED"],
            vec![("x", "1", "2"), ("x-refund", "3", "4")],
            vec![],
        ),
        (
            ["PENDING", "FAILED"],
            vec![("x-refund", "3", "4")],
            vec!["1", "2"],
        ),
        (["FAILED", "PENDING"], vec![("x", "1", "2")], vec!["3", "4"]),
    ] {
        let (books, pass) = Books::pinned_on(&[]).await;
        books.bank.issue_lines(
            D1,
            1,
            OPENING,
            &[
                (1, "recharge-x", 300),
                (2, "recharge-x-refund", -300),
                (3, "recharge-x-refund", 300),
                (4, "recharge-x-refund-refund", -300),
            ],
        );
        books
            .sql(&format!(
                "{}; {}",
                given_up("x", 300).ended(ended[0]).sql(),
                given_up("x-refund", 300).ended(ended[1]).sql()
            ))
            .await;

        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

        let pairs: Vec<(String, String, String)> = books
            .pairs()
            .await
            .into_iter()
            .map(|pair| (pair.business, pair.first, pair.second))
            .collect();
        let mut pairs: Vec<(&str, &str, &str)> = pairs
            .iter()
            .map(|(business, first, second)| (business.as_str(), first.as_str(), second.as_str()))
            .collect();
        pairs.sort_unstable();
        assert_eq!(pairs, paired, "{ended:?}");
        assert_eq!(books.open_named().await, open, "{ended:?}");
    }
}

#[tokio::test]
async fn a_charge_of_one_top_up_and_the_refund_of_another_are_not_paired() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (1, "recharge-x", 300),
            (3, "recharge-x-refund", 300),
            (4, "recharge-x-refund-refund", -300),
        ],
    );
    books.sql(&given_up("x", 300).sql()).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.pairs().await.is_empty());
    assert_eq!(books.open_named().await, ["1", "3", "4"]);
}

#[tokio::test]
async fn a_charge_and_its_refund_of_a_day_the_bank_disagrees_about_are_not_paired_until_it_is_settled()
 {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-x", 300), (2, "recharge-x-refund", -300)],
    );
    books.sql(&given_up("x", 300).ended("PENDING").sql()).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books
        .sql(
            "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'x'; \
             UPDATE ledger_command SET result = 'FAILED' WHERE business_id = 'x'",
        )
        .await;
    books
        .bank
        .state()
        .disagrees_about
        .insert(D1.into(), "LIST_IS_OLDER");

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::BankDisagrees, Some(D1)))
    );
    assert!(books.pairs().await.is_empty());

    books.bank.state().disagrees_about.clear();
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.pairs().await.len(), 1);
}

const TOP_UPS_NAMED_LIKE_OTHER_KEYS: [&str; 7] = [
    "x",
    "remittance-a-increase",
    "remittance-c-decrease",
    "x-held",
    "x-released",
    "x-refund",
    "recharge-x",
];

impl Books {
    async fn remittances_of_the_same_names(&self) {
        let debit = Change {
            amount: 300,
            ..debited("a")
        };
        let credit = Change {
            amount: 300,
            ..credited("c")
        };
        self.sql(&format!(
            "{}; {}; {}; {}",
            posting(
                &Entry::wallet_to_bank(&debit.id, SENDER, 300),
                NOON_OF_D1,
                "KRW"
            ),
            debit.sql(),
            posting(
                &Entry::bank_to_wallet(&credit.id, RECEIVER, 300),
                NOON_OF_D1,
                "KRW"
            ),
            credit.sql()
        ))
        .await;
    }
}

#[tokio::test]
async fn the_spelling_of_an_id_decides_no_kind_of_a_pair_of_entries() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let charges: Vec<String> = TOP_UPS_NAMED_LIKE_OTHER_KEYS
        .iter()
        .map(|id| format!("recharge-{id}"))
        .collect();
    let lines: Vec<(i64, &str, i64)> = charges
        .iter()
        .zip(1..)
        .map(|(charge, number)| (number, charge.as_str(), 300))
        .collect();
    books.bank.issue_lines(D1, 1, OPENING, &lines);
    for id in TOP_UPS_NAMED_LIKE_OTHER_KEYS {
        books
            .posted(&Entry::recharge_held(id, 300), NOON_OF_D1)
            .await;
        books.credited_after_a_hold(id, 300).await;
        books
            .sql(
                &top_up(id, 300)
                    .naming(&[&held(id), &released(id), id])
                    .sql(),
            )
            .await;
    }
    books.remittances_of_the_same_names().await;
    let received = ["x-refund", "a-decrease", "recharge-x", "x-held"];
    let returned = ["y-refund", "b-increase", "recharge-y", "y-released"];
    for remittance in received {
        books
            .remitted(
                remittance,
                &debited(remittance),
                &credited(remittance),
                "KRW",
            )
            .await;
    }
    for remittance in returned {
        books
            .remitted(
                remittance,
                &debited(remittance),
                &refunded(remittance),
                "KRW",
            )
            .await;
    }

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let mut expected: Vec<Pair> = TOP_UPS_NAMED_LIKE_OTHER_KEYS
        .iter()
        .map(|id| pair("HELD_TOP_UP_CREDITED", id, &released(id), id, -300))
        .chain(received.iter().map(|remittance| {
            pair(
                "MEMBER_REMITTANCE_RECEIVED",
                remittance,
                &debit_of(remittance),
                &credit_of(remittance),
                -500,
            )
        }))
        .chain(returned.iter().map(|remittance| {
            pair(
                "MEMBER_REMITTANCE_REFUNDED",
                remittance,
                &debit_of(remittance),
                &format!("refund-{remittance}"),
                -500,
            )
        }))
        .collect();
    let by_business = |pair: &Pair| (pair.kind.clone(), pair.business.clone());
    expected.sort_by_key(by_business);
    let mut pairs = books.pairs().await;
    pairs.sort_by_key(by_business);
    assert_eq!(pairs, expected);
    assert_eq!(books.open_named().await, [debit_of("a"), credit_of("c")]);
    assert_eq!(
        books.matched().await.len(),
        TOP_UPS_NAMED_LIKE_OTHER_KEYS.len()
    );
}

#[tokio::test]
async fn the_spelling_of_an_id_decides_no_kind_of_a_refunded_top_up() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let requests: Vec<(String, String)> = TOP_UPS_NAMED_LIKE_OTHER_KEYS
        .iter()
        .map(|id| (format!("recharge-{id}"), format!("recharge-{id}-refund")))
        .collect();
    let lines: Vec<(i64, &str, i64)> = requests
        .iter()
        .zip(1..)
        .flat_map(|((charge, refund), number)| {
            [
                (number * 2 - 1, charge.as_str(), 300),
                (number * 2, refund.as_str(), -300),
            ]
        })
        .collect();
    books.bank.issue_lines(D1, 1, OPENING, &lines);
    for id in TOP_UPS_NAMED_LIKE_OTHER_KEYS {
        books.sql(&given_up(id, 300).sql()).await;
    }
    books.remittances_of_the_same_names().await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let by_business = |pair: &Pair| (pair.kind.clone(), pair.business.clone());
    let mut expected: Vec<Pair> = TOP_UPS_NAMED_LIKE_OTHER_KEYS
        .iter()
        .zip(1..)
        .map(|(id, number): (_, i64)| {
            pair(
                "TOP_UP_REFUNDED_BEFORE_ANY_ENTRY",
                id,
                &(number * 2 - 1).to_string(),
                &(number * 2).to_string(),
                300,
            )
        })
        .collect();
    expected.sort_by_key(by_business);
    let mut pairs = books.pairs().await;
    pairs.sort_by_key(by_business);
    assert_eq!(pairs, expected);

    for id in TOP_UPS_NAMED_LIKE_OTHER_KEYS {
        books
            .sql(&format!(
                "{}; {}; UPDATE ledger_command SET entry_keys = ARRAY['{}', '{}'] WHERE business_id = '{id}'",
                posting(&Entry::recharge_held(id, 300), NOON_OF_D2, "KRW"),
                posting(&Entry::recharge_released(id, 300), NOON_OF_D2, "KRW"),
                held(id),
                released(id)
            ))
            .await;
    }

    assert_eq!(turned(&pass).await, WHOLE);

    expected.extend(TOP_UPS_NAMED_LIKE_OTHER_KEYS.iter().map(|id| {
        pair(
            "HOLD_RELEASED_AFTER_ITS_REFUND",
            id,
            &held(id),
            &released(id),
            300,
        )
    }));
    expected.sort_by_key(by_business);
    let mut pairs = books.pairs().await;
    pairs.sort_by_key(by_business);
    assert_eq!(pairs, expected);
    assert_eq!(books.open_named().await, [debit_of("a"), credit_of("c")]);
}
