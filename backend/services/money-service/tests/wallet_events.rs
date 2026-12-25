mod support;

use money_service::adapter::persistence::wallet_event;
use money_service::domain::{WalletEvent, balance_of};
use outlast::events::{Recorded, Stream, read_stream};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

async fn recorded(money: &Money, member: &str) -> Vec<Recorded> {
    read_stream(
        money.database.pool(),
        &Stream::new("wallet", member),
        0,
        1000,
    )
    .await
    .unwrap()
}

async fn events(money: &Money, member: &str) -> Vec<WalletEvent> {
    recorded(money, member)
        .await
        .iter()
        .map(|event| wallet_event(&event.event_type, &event.payload).unwrap())
        .collect()
}

async fn names(money: &Money, member: &str) -> Vec<String> {
    recorded(money, member)
        .await
        .into_iter()
        .map(|event| event.event_type)
        .collect()
}

async fn mismatched_wallets(money: &Money) -> i64 {
    let (status, body) = money.get("/ledger/wallet-events/mismatches").await;
    assert!(status.is_success(), "{body}");
    body["mismatchedWalletCount"].as_i64().unwrap()
}

#[tokio::test]
async fn every_change_of_a_wallet_is_recorded_as_the_event_of_its_reason() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let top_up = new_request_id();
    let remittance = new_request_id();
    let withdrawal = new_request_id();
    let transfer = new_request_id();
    let payment = new_request_id();
    let refund = new_request_id();
    let merchant = new_member();

    money
        .applied("/money/increase", &top_up, &member, 10000)
        .await;
    money
        .applied(
            "/money/decrease",
            &format!("remittance-{remittance}-decrease"),
            &money.member_with_balance(700).await,
            700,
        )
        .await;
    money
        .applied(
            "/money/increase",
            &format!("remittance-{remittance}-increase"),
            &member,
            700,
        )
        .await;
    money
        .applied("/money/decrease", &withdrawal, &member, 100)
        .await;
    let (_, transferred) = money
        .post_json(
            "/money/decrease",
            &json!({"requestId": transfer, "targetMembershipId": member, "amount": 200, "bankTransfer": true})
                .to_string(),
        )
        .await;
    money.pay(&payment, &member, &merchant, 3000, "90").await;
    money.refund(&refund, &payment).await;

    assert_eq!(transferred["moneyChangingResultStatus"], 1, "{transferred}");
    assert_eq!(
        events(&money, &member).await,
        [
            WalletEvent::Opened,
            WalletEvent::ToppedUp {
                request_id: top_up,
                amount: 10000
            },
            WalletEvent::RemittanceReceived {
                request_id: format!("remittance-{remittance}-increase"),
                amount: 700
            },
            WalletEvent::Withdrawn {
                request_id: withdrawal,
                amount: 100
            },
            WalletEvent::TransferredToBank {
                request_id: transfer,
                amount: 200
            },
            WalletEvent::Paid {
                request_id: payment.clone(),
                merchant_id: merchant,
                amount: 3000
            },
            WalletEvent::Refunded {
                request_id: refund,
                refunded_request_id: payment,
                amount: 3000
            },
        ]
    );
    assert_eq!(balance_of(&events(&money, &member).await), 10400);
    assert_eq!(money.balance_of(&member).await, 10400);
}

#[tokio::test]
async fn an_event_holds_the_fields_of_its_reason_and_nothing_else() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let top_up = new_request_id();
    let payment = new_request_id();
    let refund = new_request_id();
    money
        .applied("/money/increase", &top_up, &member, 5000)
        .await;
    money.pay(&payment, &member, "77", 3000, "90").await;
    money.refund(&refund, &payment).await;

    let stored: Vec<(String, Value)> = recorded(&money, &member)
        .await
        .into_iter()
        .map(|event| (event.event_type, event.payload))
        .collect();

    assert_eq!(
        stored,
        [
            ("wallet-opened".to_owned(), json!({})),
            (
                "wallet-topped-up".to_owned(),
                json!({"requestId": top_up, "amount": 5000})
            ),
            (
                "wallet-paid".to_owned(),
                json!({"requestId": payment, "merchantId": "77", "amount": 3000})
            ),
            (
                "wallet-refunded".to_owned(),
                json!({"requestId": refund, "refundedRequestId": payment, "amount": 3000})
            ),
        ]
    );
}

#[tokio::test]
async fn a_change_that_is_refused_or_repeated_records_no_event() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let withdrawal = new_request_id();
    money
        .applied("/money/decrease", &withdrawal, &member, 400)
        .await;
    let before = names(&money, &member).await;

    let refused = money
        .change("/money/decrease", &new_request_id(), &member, 5000)
        .await;
    money
        .applied("/money/decrease", &withdrawal, &member, 400)
        .await;

    assert_ne!(refused["moneyChangingResultStatus"], 1, "{refused}");
    assert_eq!(names(&money, &member).await, before);
    assert_eq!(
        before,
        ["wallet-opened", "wallet-topped-up", "wallet-withdrawn"]
    );
    assert_eq!(money.balance_of(&member).await, 600);
}

#[tokio::test]
async fn a_wallet_that_was_changed_without_an_event_imports_its_balance_before_the_next_one() {
    let money = Money::start().await;
    let member = new_member();
    money
        .execute(&format!(
            "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES ({member}, 500, '')"
        ))
        .await;
    let top_up = new_request_id();
    let withdrawal = new_request_id();

    money
        .applied("/money/increase", &top_up, &member, 100)
        .await;
    money
        .execute(&format!(
            "UPDATE wallet SET balance = balance + 50 WHERE membership_id = {member}"
        ))
        .await;
    money
        .applied("/money/decrease", &withdrawal, &member, 20)
        .await;

    assert_eq!(
        events(&money, &member).await,
        [
            WalletEvent::BalanceImported { balance: 500 },
            WalletEvent::ToppedUp {
                request_id: top_up,
                amount: 100
            },
            WalletEvent::BalanceImported { balance: 650 },
            WalletEvent::Withdrawn {
                request_id: withdrawal,
                amount: 20
            },
        ]
    );
    assert_eq!(balance_of(&events(&money, &member).await), 630);
    assert_eq!(money.balance_of(&member).await, 630);
}

#[tokio::test]
async fn a_wallet_whose_first_change_creates_it_is_opened_by_that_change() {
    let money = Money::start().await;
    let member = new_member();

    money
        .applied("/money/increase", &new_request_id(), &member, 300)
        .await;
    let (status, _) = money
        .post_json(
            "/money/create-member-money",
            &json!({ "membershipId": member }).to_string(),
        )
        .await;

    assert!(status.is_success());
    assert_eq!(
        names(&money, &member).await,
        ["wallet-opened", "wallet-topped-up"]
    );
}

#[tokio::test]
async fn a_wallet_whose_events_do_not_add_up_to_its_balance_is_counted_as_mismatched() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    money.member_with_balance(2000).await;
    let before = mismatched_wallets(&money).await;

    money
        .execute(&format!(
            "UPDATE outlast_event SET payload = jsonb_set(payload, '{{amount}}', '999') \
             WHERE stream_kind = 'wallet' AND stream_id = '{member}' AND event_type = 'wallet-topped-up'"
        ))
        .await;
    let after = mismatched_wallets(&money).await;

    assert_eq!((before, after), (0, 1));
}

#[tokio::test]
async fn the_mismatch_check_adds_the_events_up_as_the_service_does() {
    let money = Money::start().await;
    let member = new_member();
    money
        .execute(&format!(
            "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES ({member}, 500, '')"
        ))
        .await;
    let payment = new_request_id();
    money
        .applied("/money/increase", &new_request_id(), &member, 4000)
        .await;
    money
        .execute(&format!(
            "UPDATE wallet SET balance = balance + 50 WHERE membership_id = {member}"
        ))
        .await;
    money.pay(&payment, &member, "77", 3000, "90").await;
    money.refund(&new_request_id(), &payment).await;
    money
        .applied("/money/decrease", &new_request_id(), &member, 20)
        .await;
    let remittance = new_request_id();
    money
        .applied(
            "/money/decrease",
            &format!("remittance-{remittance}-decrease"),
            &member,
            30,
        )
        .await;
    money
        .applied(
            "/money/increase",
            &format!("remittance-{remittance}-increase"),
            &member,
            30,
        )
        .await;
    let (_, transferred) = money
        .post_json(
            "/money/decrease",
            &json!({"requestId": new_request_id(), "targetMembershipId": member, "amount": 200, "bankTransfer": true})
                .to_string(),
        )
        .await;
    assert_eq!(transferred["moneyChangingResultStatus"], 1, "{transferred}");

    let mismatched = mismatched_wallets(&money).await;

    assert_eq!(balance_of(&events(&money, &member).await), 4330);
    assert_eq!(money.balance_of(&member).await, 4330);
    assert_eq!(mismatched, 0);
}

#[tokio::test]
async fn the_event_table_is_the_one_the_outlast_crate_creates() {
    assert_eq!(outlast::events::MIGRATIONS.len(), 1);
    assert!(
        include_str!("../migrations/0005_wallet_events.sql").starts_with(
            &outlast::events::MIGRATIONS[0]
                .sql
                .replace("outlast", "durably")
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changes_of_one_wallet_at_the_same_time_leave_events_that_give_its_balance() {
    let money = std::sync::Arc::new(Money::start().await);
    let member = money.member_with_balance(10000).await;

    let changes: Vec<_> = (0..24)
        .map(|turn| {
            let money = money.clone();
            let member = member.clone();
            tokio::spawn(async move {
                let path = if turn % 2 == 0 {
                    "/money/increase"
                } else {
                    "/money/decrease"
                };
                money
                    .applied(path, &new_request_id(), &member, 100 + turn)
                    .await;
            })
        })
        .collect();
    for change in changes {
        change.await.unwrap();
    }

    let events = events(&money, &member).await;
    let positions: Vec<_> = outlast::events::read_all(
        money.database.pool(),
        outlast::events::Position::START,
        1000,
    )
    .await
    .unwrap()
    .into_iter()
    .filter(|event| event.stream.id == member)
    .map(|event| event.version)
    .collect();
    assert_eq!(events.len(), 26);
    assert_eq!(balance_of(&events), money.balance_of(&member).await);
    assert_eq!(positions, (1..=26).collect::<Vec<u64>>());
    assert_eq!(mismatched_wallets(&money).await, 0);
}

#[tokio::test]
async fn a_request_whose_event_is_in_the_stream_does_not_change_the_wallet_again() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let top_up = new_request_id();
    money
        .applied("/money/increase", &top_up, &member, 100)
        .await;
    money
        .execute(&format!(
            "DELETE FROM wallet_change WHERE request_id = '{top_up}'"
        ))
        .await;
    let before = names(&money, &member).await;

    let (status, _) = money
        .post_json(
            "/money/increase",
            &support::change_body(&top_up, &member, "100"),
        )
        .await;

    assert!(status.is_server_error(), "{status}");
    assert_eq!(names(&money, &member).await, before);
    assert_eq!(money.balance_of(&member).await, 1100);
    assert_eq!(mismatched_wallets(&money).await, 0);
}

#[tokio::test]
async fn a_wallet_whose_events_and_journal_lines_differ_is_named_with_both_balances() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let other = money.member_with_balance(0).await;
    money
        .applied("/money/increase", &new_request_id(), &member, 1000)
        .await;
    money
        .applied("/money/increase", &new_request_id(), &other, 400)
        .await;
    let (_, agreeing) = money.get("/ledger/wallet-events/mismatches").await;
    let mut transaction = money.database.pool().begin().await.unwrap();
    outlast::events::append(
        &mut transaction,
        &outlast::events::Stream::new("wallet", member.clone()),
        outlast::events::Expected::Any,
        &[outlast::events::NewEvent::new(
            "wallet-topped-up",
            &json!({"requestId": new_request_id(), "amount": 50}),
        )
        .unwrap()],
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();

    let (status, differing) = money.get("/ledger/wallet-events/mismatches").await;

    assert_eq!(
        agreeing["walletsNotMatchingTheJournalCount"], 0,
        "{agreeing}"
    );
    assert_eq!(agreeing["walletsNotMatchingTheJournal"], json!([]));
    assert!(status.is_success(), "{differing}");
    assert_eq!(differing["walletsNotMatchingTheJournalCount"], 1);
    assert_eq!(
        differing["walletsNotMatchingTheJournal"],
        json!([{"membershipId": member, "eventBalance": 1050, "journalBalance": 1000}])
    );
}

#[tokio::test]
async fn the_wallets_whose_events_and_journal_lines_differ_page_by_member_after_the_last_member() {
    let money = Money::start().await;
    let mut members = Vec::new();
    for _ in 0..3 {
        let member = money.member_with_balance(0).await;
        let mut transaction = money.database.pool().begin().await.unwrap();
        outlast::events::append(
            &mut transaction,
            &outlast::events::Stream::new("wallet", member.clone()),
            outlast::events::Expected::Any,
            &[outlast::events::NewEvent::new(
                "wallet-topped-up",
                &json!({"requestId": new_request_id(), "amount": 50}),
            )
            .unwrap()],
        )
        .await
        .unwrap();
        transaction.commit().await.unwrap();
        members.push(member);
    }
    members.sort_by_key(|member| member.parse::<i64>().unwrap());
    let listed = |page: &Value| -> Vec<String> {
        page["walletsNotMatchingTheJournal"]
            .as_array()
            .unwrap()
            .iter()
            .map(|wallet| wallet["membershipId"].as_str().unwrap().to_owned())
            .collect()
    };
    let path = "/ledger/wallet-events/mismatches";

    let (status, first) = money.get(&format!("{path}?size=2")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(listed(&first), members[..2]);
    assert_eq!(first["walletsNotMatchingTheJournalCount"], 3);
    let next = first["nextAfter"].as_str().unwrap().to_owned();
    assert_eq!(next, members[1]);
    let (_, second) = money.get(&format!("{path}?size=2&after={next}")).await;
    assert_eq!(listed(&second), members[2..]);
    assert_eq!(second["nextAfter"], Value::Null);
    assert_eq!(second["walletsNotMatchingTheJournalCount"], 3);

    for refused in ["size=0", "after=x", "size=1&size=2", "before=1"] {
        let (status, answer) = money.get(&format!("{path}?{refused}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(answer["error"], "INVALID_QUEUE_PAGE", "{refused}");
    }
    let (_, whole) = money.get(path).await;
    assert_eq!(listed(&whole), members);
    assert_eq!(whole.get("nextAfter"), Some(&Value::Null), "{whole}");
}
