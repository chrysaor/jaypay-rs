mod support;

use banking_service::failpoints::{
    OF_A_TRANSFER, TRANSFER_AFTER_BANK, TRANSFER_AFTER_SETTLE, TRANSFER_BEFORE_BANK,
};
use reqwest::StatusCode;
use serde_json::json;
use support::{Banking, new_request_id, transfer_body};

const TRANSFER: &str = "/banking/firmbanking/request";
const CHARGE: &str = "/banking/firmbanking/recharge";
const ROLL_BACK: &str = "/banking/firmbanking/recharge/rollback";

struct Point {
    name: &'static str,
    left: &'static str,
    asks: usize,
    takes: i32,
}

fn points() -> [Point; 3] {
    let points = [
        Point {
            name: TRANSFER_BEFORE_BANK,
            left: "PENDING",
            asks: 1,
            takes: 2,
        },
        Point {
            name: TRANSFER_AFTER_BANK,
            left: "PENDING",
            asks: 2,
            takes: 2,
        },
        Point {
            name: TRANSFER_AFTER_SETTLE,
            left: "SUCCEEDED",
            asks: 1,
            takes: 1,
        },
    ];
    for point in OF_A_TRANSFER {
        assert!(points.iter().any(|named| named.name == *point), "{point}");
    }
    points
}

fn charge_body(recharge_id: &str, account: &str) -> String {
    json!({
        "rechargeRequestId": recharge_id,
        "fromBankName": "Woori bank",
        "fromBankAccountNumber": account,
        "moneyAmount": 3000,
    })
    .to_string()
}

fn rollback_body(recharge_id: &str) -> String {
    json!({ "rechargeRequestId": recharge_id }).to_string()
}

fn assert_one_transfer_reached_the_bank(banking: &Banking, request_id: &str, point: &str) {
    let mut accepted: Vec<_> = banking
        .bank
        .delivered()
        .into_iter()
        .filter(|transfer| transfer.request_id == request_id)
        .collect();
    assert!(!accepted.is_empty(), "{point}");
    assert!(accepted.len() <= 2, "{point}: {accepted:?}");
    accepted.dedup();
    assert_eq!(accepted.len(), 1, "{point}: {accepted:?}");
}

async fn the_process_dies_at(banking: &Banking, point: &str, path: &str, body: &str) {
    fail_parallel::cfg(banking.failpoints.clone(), point, "panic").unwrap();
    let answer = banking
        .client()
        .post(format!("{}{path}", banking.service))
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await
        .ok()
        .map(|answer| answer.status());
    fail_parallel::remove(banking.failpoints.clone(), point);
    assert_ne!(answer, Some(StatusCode::OK), "{point}");
}

#[tokio::test]
async fn a_transfer_whose_process_dies_at_any_point_keeps_its_row_and_its_repeat_lands_it_once() {
    let banking = Banking::start().await;
    for point in points() {
        let request_id = new_request_id();
        let body = transfer_body(&request_id, "571", "3000");

        the_process_dies_at(&banking, point.name, TRANSFER, &body).await;
        let left_by_the_dead = banking.status_of(&request_id).await;
        let asks_of_the_dead = banking.asks_of(&request_id).await;
        banking.leases_end().await;
        let (status, answer) = banking.post_json(TRANSFER, &body).await;
        assert_eq!(asks_of_the_dead, Some((1, true)), "{}", point.name);
        assert_eq!(
            banking.asks_of(&request_id).await,
            Some((point.takes, true)),
            "{}",
            point.name
        );

        assert_eq!(
            left_by_the_dead.as_deref(),
            Some(point.left),
            "{}",
            point.name
        );
        assert_eq!(status, StatusCode::OK, "{}: {answer}", point.name);
        assert_eq!(answer["transferStatus"], "SUCCEEDED", "{}", point.name);
        assert_eq!(
            banking.bank.asked(&request_id),
            point.asks,
            "{}",
            point.name
        );
        assert_one_transfer_reached_the_bank(&banking, &request_id, point.name);
    }
}

#[tokio::test]
async fn a_charge_whose_process_dies_at_any_point_keeps_its_row_and_its_repeat_lands_it_once() {
    let banking = Banking::start().await;
    for point in points() {
        let recharge_id = new_request_id();
        let charge_id = format!("recharge-{recharge_id}");
        let body = charge_body(&recharge_id, "572");

        the_process_dies_at(&banking, point.name, CHARGE, &body).await;
        let left_by_the_dead = banking.status_of(&charge_id).await;
        let asks_of_the_dead = banking.asks_of(&charge_id).await;
        banking.leases_end().await;
        let (status, answer) = banking.post_json(CHARGE, &body).await;
        assert_eq!(asks_of_the_dead, Some((1, true)), "{}", point.name);
        assert_eq!(
            banking.asks_of(&charge_id).await,
            Some((point.takes, true)),
            "{}",
            point.name
        );

        assert_eq!(
            left_by_the_dead.as_deref(),
            Some(point.left),
            "{}",
            point.name
        );
        assert_eq!(status, StatusCode::OK, "{}: {answer}", point.name);
        assert_eq!(answer["status"], 0, "{}", point.name);
        assert_eq!(banking.bank.asked(&charge_id), point.asks, "{}", point.name);
        assert_one_transfer_reached_the_bank(&banking, &charge_id, point.name);
    }
}

#[tokio::test]
async fn a_rollback_whose_process_dies_at_any_point_of_the_refund_keeps_the_refund_row_and_refunds_once()
 {
    let banking = Banking::start().await;
    for point in points() {
        let recharge_id = new_request_id();
        let charge_id = format!("recharge-{recharge_id}");
        let refund_id = format!("{charge_id}-refund");
        let body = rollback_body(&recharge_id);
        assert_eq!(
            banking.charge(&recharge_id, "573", 3000).await.1["status"],
            0
        );

        the_process_dies_at(&banking, point.name, ROLL_BACK, &body).await;
        let left_by_the_dead = banking.status_of(&refund_id).await;
        let asks_of_the_dead = banking.asks_of(&refund_id).await;
        banking.leases_end().await;
        let (status, answer) = banking.post_json(ROLL_BACK, &body).await;
        assert_eq!(asks_of_the_dead, Some((1, true)), "{}", point.name);
        assert_eq!(
            banking.asks_of(&refund_id).await,
            Some((point.takes, true)),
            "{}",
            point.name
        );

        assert_eq!(
            left_by_the_dead.as_deref(),
            Some(point.left),
            "{}",
            point.name
        );
        assert_eq!(status, StatusCode::OK, "{}: {answer}", point.name);
        assert_eq!(answer["outcome"], "FINISHED", "{}", point.name);
        assert_eq!(banking.bank.asked(&refund_id), point.asks, "{}", point.name);
        assert_one_transfer_reached_the_bank(&banking, &refund_id, point.name);
        assert_one_transfer_reached_the_bank(&banking, &charge_id, point.name);
    }
}

#[tokio::test]
async fn a_rollback_whose_process_dies_while_it_settles_an_unconfirmed_charge_refunds_what_landed_once()
 {
    let banking = Banking::start().await;
    for (account, point) in ["574-1", "574-2", "574-3"].into_iter().zip(points()) {
        let recharge_id = new_request_id();
        let charge_id = format!("recharge-{recharge_id}");
        let refund_id = format!("{charge_id}-refund");
        let body = rollback_body(&recharge_id);
        banking.bank.silence(account);
        assert_eq!(
            banking.charge(&recharge_id, account, 3000).await.1["status"],
            2
        );
        banking.bank.reset();

        the_process_dies_at(&banking, point.name, ROLL_BACK, &body).await;
        let charge_left_by_the_dead = banking.status_of(&charge_id).await;
        let refund_left_by_the_dead = banking.status_of(&refund_id).await;
        let asks_of_the_dead = banking.asks_of(&charge_id).await;
        banking.leases_end().await;
        let (status, answer) = banking.post_json(ROLL_BACK, &body).await;
        assert_eq!(asks_of_the_dead, Some((2, true)), "{}", point.name);
        assert_eq!(
            banking.asks_of(&charge_id).await,
            Some((1 + point.takes, true)),
            "{}",
            point.name
        );
        assert_eq!(
            banking.asks_of(&refund_id).await,
            Some((1, true)),
            "{}",
            point.name
        );

        assert_eq!(
            charge_left_by_the_dead.as_deref(),
            Some(point.left),
            "{}",
            point.name
        );
        assert_eq!(refund_left_by_the_dead, None, "{}", point.name);
        assert_eq!(status, StatusCode::OK, "{}: {answer}", point.name);
        assert_eq!(answer["outcome"], "FINISHED", "{}", point.name);
        assert_eq!(
            banking.bank.asked(&charge_id),
            1 + point.asks,
            "{}",
            point.name
        );
        assert_one_transfer_reached_the_bank(&banking, &charge_id, point.name);
        assert_one_transfer_reached_the_bank(&banking, &refund_id, point.name);
    }
}
