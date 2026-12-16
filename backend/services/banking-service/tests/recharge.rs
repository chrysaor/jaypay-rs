mod support;

use std::{sync::Arc, time::Duration};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Banking, COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, assert_default_error, assert_refused,
    company_receives, company_sends, logged, new_request_id,
};
use tokio::sync::Barrier;

const CONCURRENT_REQUESTS: usize = 16;
const SUCCEEDED: i64 = 0;
const REFUSED: i64 = 1;
const UNCONFIRMED: i64 = 2;

fn charge_id(recharge_id: &str) -> String {
    format!("recharge-{recharge_id}")
}

fn refund_id(recharge_id: &str) -> String {
    format!("recharge-{recharge_id}-refund")
}

async fn charged(banking: &Banking, recharge_id: &str, from_account: &str, amount: i64) -> Value {
    let (status, answer) = banking.charge(recharge_id, from_account, amount).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

async fn rolled_back(banking: &Banking, recharge_id: &str) -> String {
    let (status, answer) = banking.roll_back(recharge_id).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["rechargeRequestId"], recharge_id);
    answer["outcome"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_recharge_charge_moves_the_member_money_into_the_company_account_once() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();

    for _ in 0..2 {
        assert_eq!(
            charged(&banking, &recharge_id, "888", 3000).await,
            json!({
                "rechargeRequestId": recharge_id,
                "toBankName": COMPANY_BANK_NAME,
                "toBankAccountNumber": COMPANY_BANK_ACCOUNT_NUMBER,
                "moneyAmount": 3000,
                "status": SUCCEEDED,
                "bankDecision": "ACCEPTED",
                "moneyMoved": true,
                "refusalCode": null,
                "refusalMessage": null,
            })
        );
    }

    assert_eq!(
        banking.bank.delivered(),
        [company_receives(
            &charge_id(&recharge_id),
            "Woori bank",
            "888",
            3000
        )]
    );
}

#[tokio::test]
async fn a_charge_the_bank_refuses_finishes_as_refused() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    banking.bank.refuse("889");

    assert_eq!(
        charged(&banking, &recharge_id, "889", 3000).await["status"],
        REFUSED
    );
}

#[tokio::test]
async fn a_charge_the_bank_does_not_answer_finishes_as_unconfirmed_and_lands_once_when_asked_again()
{
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    banking.bank.silence("890");

    assert_eq!(
        charged(&banking, &recharge_id, "890", 3000).await["status"],
        UNCONFIRMED
    );
    banking.bank.reset();
    assert_eq!(
        charged(&banking, &recharge_id, "890", 3000).await["status"],
        SUCCEEDED
    );
    assert_eq!(
        charged(&banking, &recharge_id, "890", 3000).await["status"],
        SUCCEEDED
    );

    assert_eq!(banking.bank.asked(&charge_id(&recharge_id)), 2);
    assert_eq!(banking.bank.sent(&charge_id(&recharge_id)), 1);
}

#[tokio::test]
async fn a_recharge_id_used_for_another_charge_is_refused_and_not_sent() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    charged(&banking, &recharge_id, "891", 3000).await;

    let (status, answer) = banking.charge(&recharge_id, "891", 3001).await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_refused(
        &answer,
        "REQUEST_ID_REUSED",
        "This requestId was already used for a different transfer.",
    );
    assert_eq!(banking.bank.sent(&charge_id(&recharge_id)), 1);
}

#[tokio::test]
async fn a_rollback_returns_a_landed_charge_to_the_member_once() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    charged(&banking, &recharge_id, "901", 4000).await;

    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");
    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");

    assert_eq!(
        banking.bank.delivered(),
        [
            company_receives(&charge_id(&recharge_id), "Woori bank", "901", 4000),
            company_sends(&refund_id(&recharge_id), "Woori bank", "901", 4000),
        ]
    );
    assert_eq!(
        banking
            .transfer_row(&refund_id(&recharge_id))
            .await
            .unwrap(),
        format!("SUCCEEDED {COMPANY_BANK_NAME} {COMPANY_BANK_ACCOUNT_NUMBER} Woori bank 901 4000")
    );
}

#[tokio::test]
async fn a_rollback_whose_refund_the_bank_does_not_answer_finishes_unconfirmed_and_the_next_asks_again()
 {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    charged(&banking, &recharge_id, "908", 4000).await;
    banking.bank.silence("908");

    assert_eq!(rolled_back(&banking, &recharge_id).await, "UNCONFIRMED");
    banking.bank.reset();
    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");
    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");

    assert_eq!(banking.bank.asked(&refund_id(&recharge_id)), 2);
    assert_eq!(banking.bank.sent(&refund_id(&recharge_id)), 1);
}

#[tokio::test]
async fn a_rollback_whose_refund_the_bank_refuses_finishes_refused_and_tells_the_operator() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    charged(&banking, &recharge_id, "909-909-909009", 4000).await;
    banking.bank.refuse("909-909-909009");

    let (outcome, log) = logged(rolled_back(&banking, &recharge_id)).await;
    assert_eq!(outcome, "REFUSED");
    banking.bank.reset();
    assert_eq!(rolled_back(&banking, &recharge_id).await, "REFUSED");

    assert_eq!(banking.bank.asked(&refund_id(&recharge_id)), 1);
    assert_eq!(banking.bank.sent(&refund_id(&recharge_id)), 0);
    let log = log.text();
    assert!(
        log.lines().any(|line| line.contains("ERROR")
            && line.contains(
                "The bank refused the refund of a recharge, so the charge is not returned"
            )
            && line.contains(&recharge_id)),
        "{log}"
    );
    assert!(!log.contains("909-909-909009"), "{log}");
}

#[tokio::test]
async fn a_rollback_while_the_bank_still_does_not_answer_the_charge_finishes_unconfirmed() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    banking.bank.silence("910");
    assert_eq!(
        charged(&banking, &recharge_id, "910", 4000).await["status"],
        UNCONFIRMED
    );

    assert_eq!(rolled_back(&banking, &recharge_id).await, "UNCONFIRMED");
    banking.bank.reset();
    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");

    assert_eq!(banking.bank.sent(&charge_id(&recharge_id)), 1);
    assert_eq!(banking.bank.sent(&refund_id(&recharge_id)), 1);
}

#[tokio::test]
async fn a_rollback_of_a_charge_the_bank_refused_finishes_without_a_refund() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    banking.bank.refuse("911");
    charged(&banking, &recharge_id, "911", 4000).await;
    banking.bank.reset();

    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");

    assert_eq!(banking.bank.asked(&refund_id(&recharge_id)), 0);
    assert_eq!(banking.transfer_row(&refund_id(&recharge_id)).await, None);
}

#[tokio::test]
async fn a_rollback_settles_an_unconfirmed_charge_before_it_refunds() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    banking.bank.silence("902");
    charged(&banking, &recharge_id, "902", 4000).await;
    banking.bank.reset();

    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");

    assert_eq!(
        banking
            .bank
            .delivered()
            .into_iter()
            .map(|transfer| transfer.request_id)
            .collect::<Vec<_>>(),
        [charge_id(&recharge_id), refund_id(&recharge_id)]
    );
}

#[tokio::test]
async fn a_rollback_before_the_charge_stops_the_charge_from_being_sent() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();

    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");
    assert_eq!(
        charged(&banking, &recharge_id, "903", 4000).await["status"],
        REFUSED
    );

    assert!(banking.bank.delivered().is_empty());
    assert_eq!(
        banking
            .transfer_row(&charge_id(&recharge_id))
            .await
            .unwrap(),
        "CANCELLED - - - - 0"
    );
    assert_eq!(
        banking.asks_of(&charge_id(&recharge_id)).await,
        Some((0, false))
    );
}

#[tokio::test]
async fn a_rollback_of_a_charge_stored_and_never_sent_cancels_it_and_sends_nothing_to_the_bank() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, from_bank_name, from_bank_account_number, to_bank_name, \
         to_bank_account_number, amount, status, requested_at) \
         VALUES ($1, 'Woori bank', '904', $2, $3, 4000, 'PENDING', now())",
    )
    .bind(charge_id(&recharge_id))
    .bind(COMPANY_BANK_NAME)
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();

    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");
    assert_eq!(
        charged(&banking, &recharge_id, "904", 4000).await["status"],
        REFUSED
    );

    assert!(
        banking.bank.delivered().is_empty(),
        "{:?}",
        banking.bank.delivered()
    );
    assert_eq!(
        banking.status_of(&charge_id(&recharge_id)).await.as_deref(),
        Some("CANCELLED")
    );
    assert_eq!(banking.status_of(&refund_id(&recharge_id)).await, None);
    assert_eq!(
        banking.asks_of(&charge_id(&recharge_id)).await,
        Some((0, false))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_services_that_charge_one_recharge_at_once_move_the_money_once_and_another_amount_moves_none()
 {
    let banking = Arc::new(Banking::start().await);
    banking.bank.slow_down(Duration::from_millis(20));
    let recharge_id = Arc::new(new_request_id());
    let start = Arc::new(Barrier::new(CONCURRENT_REQUESTS));

    let copies: Vec<_> = (0..CONCURRENT_REQUESTS)
        .map(|copy| {
            let (banking, recharge_id, start) =
                (banking.clone(), recharge_id.clone(), start.clone());
            tokio::spawn(async move {
                start.wait().await;
                let amount = if copy % 4 == 3 { 4100 } else { 4000 };
                (amount, banking.charge(&recharge_id, "912", amount).await)
            })
        })
        .collect();
    let mut answers = Vec::new();
    for copy in copies {
        answers.push(copy.await.unwrap());
    }

    let delivered = banking.bank.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(banking.bank.sent(&charge_id(&recharge_id)), 1);
    assert_eq!(banking.bank.sent(&refund_id(&recharge_id)), 0);
    let moved = delivered[0].amount;
    for (amount, (status, answer)) in answers {
        if amount == moved {
            assert_eq!(status, StatusCode::OK, "{answer}");
            assert_eq!(answer["moneyAmount"], moved, "{answer}");
        } else {
            assert_eq!(status, StatusCode::CONFLICT, "{answer}");
            assert_eq!(answer["error"], "REQUEST_ID_REUSED", "{answer}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_charges_and_rollbacks_of_one_recharge_move_the_money_at_most_once_each_way() {
    let banking = Arc::new(Banking::start().await);
    banking.bank.slow_down(Duration::from_millis(20));
    let recharge_id = Arc::new(new_request_id());
    let start = Arc::new(Barrier::new(CONCURRENT_REQUESTS));

    let copies: Vec<_> = (0..CONCURRENT_REQUESTS)
        .map(|copy| {
            let (banking, recharge_id, start) =
                (banking.clone(), recharge_id.clone(), start.clone());
            tokio::spawn(async move {
                start.wait().await;
                if copy % 2 == 0 {
                    banking.charge(&recharge_id, "912", 4000).await.0
                } else {
                    banking.roll_back(&recharge_id).await.0
                }
            })
        })
        .collect();
    let mut statuses = Vec::new();
    for copy in copies {
        statuses.push(copy.await.unwrap());
    }

    assert!(
        statuses.iter().all(|status| *status == StatusCode::OK),
        "{statuses:?}"
    );
    let charges = banking.bank.sent(&charge_id(&recharge_id));
    let refunds = banking.bank.sent(&refund_id(&recharge_id));
    assert!(
        charges <= 1 && refunds == charges,
        "charges {charges}, refunds {refunds}"
    );
    assert_eq!(rolled_back(&banking, &recharge_id).await, "FINISHED");
}

#[tokio::test]
async fn refuses_a_recharge_it_cannot_send_to_the_bank() {
    let banking = Banking::start().await;
    let path = "/banking/firmbanking/recharge";
    let too_long = "x".repeat(49);

    for (body, error, message) in [
        (
            json!({ "rechargeRequestId": too_long, "fromBankName": "KB", "fromBankAccountNumber": "1", "moneyAmount": 1 }),
            "INVALID_REQUEST_ID",
            "Send a rechargeRequestId of 1 to 48 letters, digits, '-' or '_'.",
        ),
        (
            json!({ "rechargeRequestId": "a b", "fromBankName": "KB", "fromBankAccountNumber": "1", "moneyAmount": 1 }),
            "INVALID_REQUEST_ID",
            "Send a rechargeRequestId of 1 to 48 letters, digits, '-' or '_'.",
        ),
        (
            json!({ "rechargeRequestId": "a1", "fromBankName": " ", "fromBankAccountNumber": "1", "moneyAmount": 1 }),
            "INVALID_BANK_ACCOUNT",
            "Send the bank name and account number of the sending account.",
        ),
        (
            json!({ "rechargeRequestId": "a1", "fromBankName": "KB", "fromBankAccountNumber": "1", "moneyAmount": 0 }),
            "INVALID_AMOUNT",
            "Send a moneyAmount that is a whole number from 1 to 10000000.",
        ),
        (
            json!({ "rechargeRequestId": "a1", "fromBankName": "KB", "fromBankAccountNumber": "1", "moneyAmount": 10_000_001 }),
            "INVALID_AMOUNT",
            "Send a moneyAmount that is a whole number from 1 to 10000000.",
        ),
    ] {
        let (status, answer) = banking.post_json(path, &body.to_string()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_refused(&answer, error, message);
    }
    for body in [
        "{}",
        "null",
        r#"{"rechargeRequestId":"a1","fromBankName":"KB","fromBankAccountNumber":"1","moneyAmount":"1"}"#,
    ] {
        let (status, answer) = banking.post_json(path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_default_error(&answer, 400, "Bad Request", path);
    }
    let (status, answer) = banking
        .post_json(
            "/banking/firmbanking/recharge/rollback",
            &json!({ "rechargeRequestId": "x".repeat(49) }).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"], "INVALID_REQUEST_ID");
    assert!(banking.bank.delivered().is_empty());
}

#[tokio::test]
async fn an_inquiry_about_a_charge_says_the_amount_that_the_charge_was_recorded_with() {
    let banking = Banking::start().await;
    let recharge_id = new_request_id();
    charged(&banking, &recharge_id, "888", 3000).await;

    let (status, inquired) = banking.inquire(&charge_id(&recharge_id)).await;
    let (_, unknown) = banking.inquire(&charge_id(&new_request_id())).await;

    assert_eq!(status, StatusCode::OK, "{inquired}");
    assert_eq!(inquired["outcome"], "APPLIED");
    assert_eq!(inquired["moneyAmount"], 3000);
    assert_eq!(unknown["outcome"], "NO_TRANSFER");
    assert_eq!(unknown.get("moneyAmount"), None);
}
