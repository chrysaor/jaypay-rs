mod support;

use std::{sync::Arc, time::Duration};

use banking_service::adapter::bank::PretendBank;
use jaypay_common::{
    database::Database, flow::FlowEvents, http_client::Url, metrics::Metrics,
    service_identity::TOKEN_HEADER,
};
use money_service::{Settings, domain::cash_match::expected::Unnamed};
use remittance_service::{
    Neighbours,
    application::{RemittanceUseCases, SweepPolicy},
    domain::{BankAccount, MembershipId, NewRemittance, Receiver, RequestId, Status},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Members, Money, Postgres, TEST_TIMEOUT, change_body,
    identity::identity_for,
    new_member, new_request_id, refund_body,
    remittance::Remittance,
    request_ids::{booked_by_the_bank, named_by_the_ledger},
    serve, url,
};

const HELD: Option<&str> = Some("REFUND_UNCONFIRMED");

struct Stack {
    money: Money,
    membership: Url,
    banking: Url,
    inside: Arc<banking_service::adapter::web::Banking<PretendBank>>,
    of_banking: Database,
}

impl Stack {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let of_banking = postgres.banking_database().await;
        let members = Members::default();
        let membership = members.start().await;
        let remittance = Remittance::start().await;
        let inside = Arc::new(
            banking_service::banking(
                of_banking.clone(),
                membership.clone(),
                PretendBank::new(of_banking.clone(), crate::support::business_zone()),
                Metrics::default(),
                TEST_TIMEOUT,
                remittance.proofs.clone(),
            )
            .unwrap(),
        );
        let (verifier, proven) = identity_for("banking-service", "remittance-service").await;
        let banking = url(serve(
            remittance
                .in_front_of(
                    banking_service::adapter::web::routes(inside.clone()),
                    &of_banking,
                    verifier,
                    proven[TOKEN_HEADER].clone(),
                )
                .await,
        )
        .await);
        let settings = Settings {
            business_zone: crate::support::business_zone(),
            membership: membership.clone(),
            banking: banking.clone(),
            request_timeout: TEST_TIMEOUT,
            tiers: support::owner_tiers(),
            approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let money = Money::start_wired(postgres, members, settings).await;
        Self {
            money,
            membership,
            banking,
            inside,
            of_banking,
        }
    }

    async fn sent_as_0_22_0_did(&self, request_id: &str, account: &str, amount: i64) {
        let transfer = banking_service::company_account().send(
            request_id,
            Some("KB bank".to_owned()),
            Some(account.to_owned()),
            amount,
        );
        self.inside.transfer(&transfer).await.unwrap();
    }

    async fn asked_of_banking(&self, path: &str, body: Value) {
        let response = self
            .money
            .client()
            .post(self.banking.join(path).unwrap())
            .header("x-jaypay-service", "money-service-tests")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }

    async fn topped_up(&self, amount: &str) -> (String, String) {
        let (id, member) = (new_request_id(), self.money.member_with_balance(0).await);
        self.asked_of_banking(
            "/banking/account/register",
            json!({
                "membershipId": member,
                "bankName": "KB bank",
                "bankAccountNumber": format!("1002-{member}"),
            }),
        )
        .await;
        let amount: i64 = amount.parse().unwrap();
        self.asked_of_banking(
            "/banking/firmbanking/recharge",
            json!({
                "rechargeRequestId": id,
                "fromBankName": "KB bank",
                "fromBankAccountNumber": format!("1002-{member}"),
                "moneyAmount": amount,
            }),
        )
        .await;
        let request = self
            .money
            .client()
            .post(format!("{}/ledger/top-ups/{id}/credit", self.money.service))
            .header("x-jaypay-service", "wallet-service")
            .json(&json!({ "membershipId": member, "amount": amount }));
        let (status, answer) = self.money.send(request).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["status"], "SUCCEEDED", "{answer}");
        (id, member)
    }

    async fn told_to_money(&self, path: &str, body: &str) {
        let (status, answer) = self.money.post_json(path, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
    }

    async fn charged_and_held(&self) -> (String, String) {
        let (id, member) = (new_request_id(), new_member());
        self.asked_of_banking(
            "/banking/firmbanking/recharge",
            json!({
                "rechargeRequestId": id,
                "fromBankName": "KB bank",
                "fromBankAccountNumber": "1002-7",
                "moneyAmount": 700,
            }),
        )
        .await;
        self.carried_on_the_ledger(&id, &member, "void", None).await;
        self.carried_on_the_ledger(&id, &member, "hold", HELD).await;
        (id, member)
    }

    async fn carried_on_the_ledger(&self, id: &str, member: &str, step: &str, held: Option<&str>) {
        let mut body = json!({ "membershipId": member, "amount": 700 });
        if let Some(held) = held {
            body["held"] = json!(held);
        }
        let request = self
            .money
            .client()
            .post(format!("{}/ledger/top-ups/{id}/{step}", self.money.service))
            .header("x-jaypay-service", "wallet-service")
            .json(&body);
        let (status, answer) = self.money.send(request).await;
        assert_eq!(status, StatusCode::OK, "{step}: {answer}");
    }

    async fn remitted(&self, from: &str, receiver: Receiver, amount: i64) -> String {
        let metrics = Metrics::default();
        let (server, _) = self.money.postgres.owner_url.rsplit_once('/').unwrap();
        let database = Database::connect(&format!("{server}/remittance"), None, &metrics)
            .await
            .unwrap();
        database
            .migrate(remittance_service::adapter::persistence::migrations())
            .await
            .unwrap();
        let (flow, _steps) = FlowEvents::waiting_on(&metrics);
        let remittances = remittance_service::remittances(
            database,
            Neighbours {
                membership: self.membership.clone(),
                banking: self.banking.clone(),
                money: Url::parse(&self.money.service).unwrap(),
            },
            flow,
            metrics,
            SweepPolicy {
                retry_after: Duration::from_secs(60),
                attempts: 3,
                bank_processing_review_after: Duration::from_secs(3600),
            },
        )
        .unwrap();
        let Ok(remittance) = remittances
            .request(NewRemittance {
                request_id: RequestId::parse(&new_request_id()).unwrap(),
                from: MembershipId::parse(from).unwrap(),
                receiver,
                amount,
            })
            .await
        else {
            panic!("the remittance was refused");
        };
        assert_eq!(remittance.status, Status::Completed);
        remittance.id.to_string()
    }

    async fn named(&self) -> Vec<(String, Result<String, Unnamed>, i64)> {
        named_by_the_ledger(&self.money.database).await
    }

    async fn recorded(&self, id: &str) -> Recorded {
        let mut recorded: Recorded = sqlx::query_as(
            "SELECT change.change_type, change.status, change.amount, change.refunded_request_id, \
               command.operation, command.result, command.entry_keys \
             FROM wallet_change change JOIN ledger_command command \
               ON command.scope = 'CHANGE' AND command.business_id = change.request_id \
             WHERE change.request_id = $1",
        )
        .bind(id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap();
        recorded.6.sort();
        recorded
    }

    async fn requests_named(&self) -> Vec<(String, i64)> {
        let mut requests: Vec<_> = self
            .named()
            .await
            .into_iter()
            .filter_map(|(_, request, amount)| Some((request.ok()?, amount)))
            .collect();
        requests.sort();
        requests
    }
}

type Recorded = (
    String,
    String,
    i64,
    Option<String>,
    String,
    String,
    Vec<String>,
);

fn recorded(
    kind: &str,
    status: &str,
    amount: i64,
    asked: &str,
    mut entries: Vec<String>,
) -> Recorded {
    entries.sort();
    (
        kind.to_owned(),
        status.to_owned(),
        amount,
        None,
        asked.to_owned(),
        status.to_owned(),
        entries,
    )
}

fn requested(attempt: i32) -> String {
    payment_service::domain::PayoutAttempt {
        payment_id: 71,
        attempt,
        account: payment_service::domain::BankAccount {
            bank_name: "KB bank".into(),
            account_number: "1002-71".into(),
        },
    }
    .request_id()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_and_a_remittance_to_a_bank_name_the_requests_the_bank_booked() {
    let stack = Stack::start().await;
    let (top_up, member) = stack.topped_up("700").await;

    let remittance = stack
        .remitted(
            &member,
            Receiver::BankAccount(BankAccount {
                bank_name: "KB bank".into(),
                account_number: "1002-9999".into(),
            }),
            500,
        )
        .await;

    assert_eq!(
        stack.requests_named().await,
        booked_by_the_bank(&stack.of_banking).await
    );
    let mut expected = [
        (top_up.clone(), Ok(format!("recharge-{top_up}")), 700),
        (
            format!("confirmed:remittance-{remittance}-decrease"),
            Ok(format!("remittance-{remittance}-transfer")),
            -500,
        ),
    ];
    expected.sort_by(|one, other| one.0.cmp(&other.0));
    assert_eq!(stack.named().await, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_top_up_that_is_released_names_its_charge_and_the_refund_of_the_charge() {
    let stack = Stack::start().await;
    let (id, member) = stack.charged_and_held().await;
    stack
        .asked_of_banking(
            "/banking/firmbanking/recharge/rollback",
            json!({ "rechargeRequestId": id }),
        )
        .await;
    stack
        .carried_on_the_ledger(&id, &member, "release", HELD)
        .await;

    let (charge, refund) = (format!("recharge-{id}"), format!("recharge-{id}-refund"));
    assert_eq!(
        stack.named().await,
        [
            (format!("held:{id}"), Ok(charge.clone()), 700),
            (format!("released:{id}"), Ok(refund.clone()), -700),
        ]
    );
    assert_eq!(
        booked_by_the_bank(&stack.of_banking).await,
        [(charge, 700), (refund, -700)]
    );
    assert_eq!(
        stack.recorded(&id).await,
        recorded(
            "INCREASE",
            "FAILED",
            700,
            "TOP_UP",
            vec![format!("held:{id}"), format!("released:{id}")]
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_top_up_that_is_credited_after_all_posts_three_entries_for_one_line_of_the_bank() {
    let stack = Stack::start().await;
    let (id, member) = stack.charged_and_held().await;
    stack
        .carried_on_the_ledger(&id, &member, "credit", HELD)
        .await;

    let charge = format!("recharge-{id}");
    let mut expected = [
        (id.clone(), Ok(charge.clone()), 700),
        (format!("held:{id}"), Ok(charge.clone()), 700),
        (
            format!("released:{id}"),
            Ok(format!("recharge-{id}-refund")),
            -700,
        ),
    ];
    expected.sort_by(|one, other| one.0.cmp(&other.0));
    assert_eq!(stack.named().await, expected);
    assert_eq!(booked_by_the_bank(&stack.of_banking).await, [(charge, 700)]);
    assert_eq!(
        stack.recorded(&id).await,
        recorded(
            "INCREASE",
            "SUCCEEDED",
            700,
            "TOP_UP",
            vec![format!("held:{id}"), format!("released:{id}"), id.clone()]
        )
    );
    let posted_together: bool = sqlx::query_scalar(
        "SELECT released.posting_xid = credited.posting_xid AND held.posting_xid < released.posting_xid \
         FROM ledger_entry held, ledger_entry released, ledger_entry credited \
         WHERE held.entry_key = 'held:' || $1 AND released.entry_key = 'released:' || $1 \
           AND credited.entry_key = $1",
    )
    .bind(&id)
    .fetch_one(stack.money.database.pool())
    .await
    .unwrap();
    assert!(posted_together);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remittance_between_members_names_no_request_and_the_bank_booked_none() {
    let stack = Stack::start().await;
    let (top_up, member) = stack.topped_up("700").await;
    let receiver = stack.money.member_with_balance(0).await;

    let remittance = stack
        .remitted(
            &member,
            Receiver::Member(MembershipId::parse(&receiver).unwrap()),
            500,
        )
        .await;

    let mut named = stack.named().await;
    named.retain(|(key, ..)| *key != top_up);
    assert_eq!(
        named,
        [("decrease", -500), ("increase", 500)].map(|(end, amount)| (
            format!("remittance-{remittance}-{end}"),
            Err(Unnamed::FamilyNamesNoRequest),
            amount
        ))
    );
    assert_eq!(
        booked_by_the_bank(&stack.of_banking).await,
        [(format!("recharge-{top_up}"), 700)]
    );
    for (end, kind, asked) in [
        ("decrease", "DECREASE", "DEBIT_TO_BANK"),
        ("increase", "INCREASE", "CREDIT"),
    ] {
        let id = format!("remittance-{remittance}-{end}");
        assert_eq!(
            stack.recorded(&id).await,
            recorded(kind, "SUCCEEDED", 500, asked, vec![id.clone()])
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_names_a_request_only_when_it_was_paid_again_and_its_recovery_names_none() {
    let stack = Stack::start().await;
    let (_, payer) = stack.topped_up("50000").await;
    let merchant = new_member();
    stack
        .money
        .pay("payment-71-decrease", &payer, &merchant, 3000, "90")
        .await;
    for attempt in [1, 2] {
        stack
            .sent_as_0_22_0_did(&requested(attempt), "1002-71", 2910)
            .await;
    }
    stack
        .money
        .payout_recorded(&json!({
            "paymentId": "71",
            "debitRequestId": "payment-71-decrease",
            "merchantId": merchant,
            "amount": 2910,
        }))
        .await;
    stack.money.payout_confirmed_as_0_22_0_did("71").await;
    for (path, body) in [
        (
            "/ledger/bank-claims/paid-twice",
            json!({
                "requestId": requested(2),
                "paymentId": "71",
                "merchantId": merchant,
                "amount": 2910,
            }),
        ),
        (
            "/ledger/bank-claims/recover",
            json!({
                "requestId": requested(2),
                "staff": "kim",
                "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
                "reason": "The merchant sent the second payout back",
                "reference": "BANK-STATEMENT-1209",
            }),
        ),
    ] {
        stack.told_to_money(path, &body.to_string()).await;
    }

    let booked = booked_by_the_bank(&stack.of_banking).await;
    for attempt in [1, 2] {
        assert!(booked.contains(&(requested(attempt), -2910)), "{booked:?}");
    }
    let mut named = stack.named().await;
    named.retain(|(key, ..)| key.starts_with("confirmed:") || key.starts_with("recovered:"));
    assert_eq!(
        named,
        [
            (
                "confirmed:payout:71".to_owned(),
                Err(Unnamed::PayoutWithoutReservation),
                -2910
            ),
            (
                format!("confirmed:payout:71:again:{}", requested(2)),
                Ok(requested(2)),
                -2910
            ),
            (
                format!("recovered:{}", requested(2)),
                Err(Unnamed::FamilyNamesNoRequest),
                2910
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_of_the_debit_of_a_remittance_names_the_debit_and_reverses_its_entry() {
    let stack = Stack::start().await;
    let (_, member) = stack.topped_up("700").await;
    let remittance = new_request_id();
    let debit = format!("remittance-{remittance}-decrease");
    let refund = format!("remittance-{remittance}-refund");

    stack
        .told_to_money("/money/decrease", &change_body(&debit, &member, "500"))
        .await;
    stack
        .told_to_money("/money/refund", &refund_body(&refund, &debit))
        .await;

    assert_eq!(
        stack.recorded(&debit).await,
        recorded(
            "DECREASE",
            "SUCCEEDED",
            500,
            "DEBIT_TO_BANK",
            vec![debit.clone()]
        )
    );
    let mut refunded = recorded("INCREASE", "SUCCEEDED", 500, "REFUND", vec![refund.clone()]);
    refunded.3 = Some(debit.clone());
    assert_eq!(stack.recorded(&refund).await, refunded);
    let reversed: bool = sqlx::query_scalar(
        "SELECT count(*) = 2 AND bool_and(reversal.amount = -line.amount) \
         FROM ledger_line line JOIN ledger_line reversal \
           ON reversal.entry_key = $2 AND reversal.account_type = line.account_type \
             AND reversal.account_owner = line.account_owner \
         WHERE line.entry_key = $1",
    )
    .bind(&debit)
    .bind(&refund)
    .fetch_one(stack.money.database.pool())
    .await
    .unwrap();
    assert!(reversed);
    assert_eq!(
        booked_by_the_bank(&stack.of_banking).await.len(),
        1,
        "the bank booked the top-up only"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_given_up_before_its_money_was_held_ends_failed_and_names_no_entry() {
    let stack = Stack::start().await;
    let (id, member) = (new_request_id(), new_member());
    stack
        .asked_of_banking(
            "/banking/firmbanking/recharge",
            json!({
                "rechargeRequestId": id,
                "fromBankName": "KB bank",
                "fromBankAccountNumber": "1002-7",
                "moneyAmount": 700,
            }),
        )
        .await;
    stack
        .carried_on_the_ledger(&id, &member, "void", None)
        .await;
    stack
        .asked_of_banking(
            "/banking/firmbanking/recharge/rollback",
            json!({ "rechargeRequestId": id }),
        )
        .await;

    assert!(stack.named().await.is_empty());
    assert_eq!(
        booked_by_the_bank(&stack.of_banking).await,
        [
            (format!("recharge-{id}"), 700),
            (format!("recharge-{id}-refund"), -700)
        ]
    );
    assert_eq!(
        stack.recorded(&id).await,
        recorded("INCREASE", "FAILED", 700, "TOP_UP", Vec::new())
    );
}
