mod support;
use event_flow_service::application::FlowUseCases;
use jaypay_common::{consumer::Refused, instant::parse};
use reqwest::StatusCode;
use support::{EventFlow, flow_id, in_order, step, steps};
use time::Duration;
use time::OffsetDateTime;

fn start() -> OffsetDateTime {
    parse("2026-11-26T01:00:00Z").unwrap()
}

fn at(millis: i64) -> OffsetDateTime {
    start() + Duration::milliseconds(millis)
}

fn recharge(
    flow_id: &str,
    name: &str,
    service: &str,
    outcome: &str,
    reason: Option<&str>,
    millis: i64,
) -> String {
    step(
        "RECHARGE",
        flow_id,
        name,
        service,
        outcome,
        reason,
        at(millis),
    )
}

#[tokio::test]
async fn collects_the_steps_of_a_recharge_into_one_timeline_in_the_order_they_happened() {
    let flows = EventFlow::start().await;
    let id = flow_id();

    for record in [
        recharge(
            &id,
            "BANK_CHARGED",
            "banking-service",
            "SUCCEEDED",
            None,
            30,
        ),
        recharge(
            &id,
            "RECHARGE_REQUESTED",
            "money-service",
            "SUCCEEDED",
            None,
            0,
        ),
        recharge(
            &id,
            "MEMBERSHIP_CHECKED",
            "membership-service",
            "SUCCEEDED",
            None,
            10,
        ),
        recharge(
            &id,
            "BANK_ACCOUNT_CHECKED",
            "banking-service",
            "SUCCEEDED",
            None,
            20,
        ),
        recharge(
            &id,
            "WALLET_INCREASED",
            "money-service",
            "SUCCEEDED",
            None,
            40,
        ),
    ] {
        flows.send(&record).await;
    }

    let flow = flows.flow("RECHARGE", &id).await;
    assert_eq!(flow["status"], "SUCCEEDED");
    assert_eq!(flow["membershipId"], "12");
    assert_eq!(flow["amount"], 3000);
    assert_eq!(flow["lastStep"], "WALLET_INCREASED");
    assert!(flow["failedStep"].is_null());
    assert_eq!(flow["stepCount"], 5);
    assert_eq!(flow["startedAt"], "2026-11-26T01:00:00Z");
    assert_eq!(
        steps(&flow),
        [
            "RECHARGE_REQUESTED",
            "MEMBERSHIP_CHECKED",
            "BANK_ACCOUNT_CHECKED",
            "BANK_CHARGED",
            "WALLET_INCREASED"
        ]
    );
    assert_eq!(flow["steps"][1]["service"], "membership-service");
}

#[tokio::test]
async fn keeps_the_steps_of_a_remittance_in_the_order_of_its_flow_when_the_clock_steps_back_between_them()
 {
    let flows = EventFlow::start().await;
    let id = flow_id();

    flows
        .send(&step(
            "REMITTANCE",
            &id,
            "REMITTANCE_REQUESTED",
            "remittance-service",
            "SUCCEEDED",
            None,
            at(80),
        ))
        .await;
    flows
        .send(&step(
            "REMITTANCE",
            &id,
            "SENDER_DEBITED",
            "remittance-service",
            "SUCCEEDED",
            None,
            at(0),
        ))
        .await;
    flows
        .send(&step(
            "REMITTANCE",
            &id,
            "RECEIVER_CREDITED",
            "remittance-service",
            "SUCCEEDED",
            None,
            at(40),
        ))
        .await;

    let flow = flows.flow("REMITTANCE", &id).await;
    assert_eq!(
        steps(&flow),
        [
            "REMITTANCE_REQUESTED",
            "SENDER_DEBITED",
            "RECEIVER_CREDITED"
        ]
    );
    assert_eq!(flow["lastStep"], "RECEIVER_CREDITED");
    let (_, listed) = flows.get("/flows?flowType=REMITTANCE").await;
    let listed = listed["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|summary| summary["flowId"] == id.as_str())
        .unwrap()
        .clone();
    assert_eq!(listed["status"], "SUCCEEDED");
    assert_eq!(listed["lastStep"], "RECEIVER_CREDITED");
    assert_eq!(listed["startedAt"], "2026-11-26T01:00:00Z");
    assert_eq!(listed["updatedAt"], "2026-11-26T01:00:00.080Z");
}

#[tokio::test]
async fn keeps_the_first_copy_of_a_step_that_kafka_delivers_twice() {
    let flows = EventFlow::start().await;
    let id = flow_id();

    flows
        .send(&recharge(
            &id,
            "RECHARGE_REQUESTED",
            "money-service",
            "SUCCEEDED",
            None,
            0,
        ))
        .await;
    flows
        .send(&recharge(
            &id,
            "MEMBERSHIP_CHECKED",
            "membership-service",
            "FAILED",
            Some("The member does not exist or is not valid"),
            10,
        ))
        .await;
    flows
        .send(&recharge(
            &id,
            "MEMBERSHIP_CHECKED",
            "membership-service",
            "SUCCEEDED",
            None,
            15,
        ))
        .await;
    flows
        .send(&recharge(
            &id,
            "RECHARGE_FAILED",
            "money-service",
            "FAILED",
            Some("membership-service did not confirm the member"),
            20,
        ))
        .await;

    let flow = flows.flow("RECHARGE", &id).await;
    assert_eq!(flow["status"], "FAILED");
    assert_eq!(flow["failedStep"], "MEMBERSHIP_CHECKED");
    assert_eq!(flow["stepCount"], 3);
    assert_eq!(
        flow["steps"][1]["reason"],
        "The member does not exist or is not valid"
    );
}

#[tokio::test]
async fn refuses_for_good_records_that_are_not_flow_steps_and_takes_the_next() {
    let flows = EventFlow::start().await;
    let id = flow_id();

    for skipped in [
        "not json".to_owned(),
        String::new(),
        "null".to_owned(),
        "[]".to_owned(),
        format!(r#"{{"flowType":"RECHARGE","flowId":"{id}","step":"NO_SUCH_STEP"}}"#),
        format!(r#"{{"flowType":"RECHARGE","flowId":"{id}","step":"BANK_CHARGED"}}"#),
    ] {
        assert!(flows.refuses_for_good(&skipped).await, "{skipped}");
    }
    flows
        .send(&recharge(
            &id,
            "RECHARGE_REQUESTED",
            "money-service",
            "SUCCEEDED",
            None,
            0,
        ))
        .await;

    let flow = flows.flow("RECHARGE", &id).await;
    assert_eq!(flow["status"], "IN_PROGRESS");
    assert_eq!(steps(&flow), ["RECHARGE_REQUESTED"]);
}

#[tokio::test]
async fn lists_the_newest_flows_first_and_filters_them_by_status() {
    let flows = EventFlow::start().await;
    let older = flow_id();
    let newer = flow_id();

    flows
        .send(&recharge(
            &older,
            "RECHARGE_REQUESTED",
            "money-service",
            "SUCCEEDED",
            None,
            100_000,
        ))
        .await;
    flows
        .send(&recharge(
            &newer,
            "RECHARGE_REQUESTED",
            "money-service",
            "FAILED",
            Some("The member has no registered bank account"),
            200_000,
        ))
        .await;

    assert!(in_order(&flows.flow_ids("/flows").await, &newer, &older));
    let failed = flows.flow_ids("/flows?status=FAILED").await;
    assert!(failed.contains(&newer));
    assert!(!failed.contains(&older));
    let (_, all) = flows.get("/flows").await;
    assert!(all["flows"][0].get("steps").is_none());
    assert!(all["flows"][0]["stepCount"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn pages_the_flows_a_search_finds_newest_first_before_a_mark_that_tells_flows_of_the_same_start()
 {
    let flows = EventFlow::start().await;
    let search = flow_id();
    let ids = ["a", "b", "c"].map(|suffix| format!("{search}-{suffix}"));
    for (id, millis) in [(&ids[0], 300_000), (&ids[1], 300_000), (&ids[2], 100_000)] {
        flows
            .send(&recharge(
                id,
                "RECHARGE_REQUESTED",
                "money-service",
                "SUCCEEDED",
                None,
                millis,
            ))
            .await;
    }
    let mut member = serde_json::from_str::<serde_json::Value>(&recharge(
        &flow_id(),
        "RECHARGE_REQUESTED",
        "money-service",
        "SUCCEEDED",
        None,
        200_000,
    ))
    .unwrap();
    let member_id = format!("{}", 900_000_000 + (rand_suffix(&search) % 99_999_999));
    member["membershipId"] = serde_json::Value::String(member_id.clone());
    flows.send(&member.to_string()).await;

    let (code, first) = flows.get(&format!("/flows?size=2&q={search}")).await;
    assert_eq!(code, StatusCode::OK, "{first}");
    let page_ids = |body: &serde_json::Value| {
        body["flows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|flow| flow["flowId"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        page_ids(&first),
        [ids[0].clone(), ids[1].clone()],
        "{first}"
    );
    let mark = first["nextBefore"].as_str().unwrap().to_owned();
    let (_, second) = flows
        .get(&format!("/flows?size=2&q={search}&before={mark}"))
        .await;
    assert_eq!(page_ids(&second), [ids[2].clone()], "{second}");
    assert_eq!(second["nextBefore"], serde_json::Value::Null, "{second}");
    let upper = search.to_uppercase();
    let (_, shouted) = flows.get(&format!("/flows?size=50&q={upper}")).await;
    assert_eq!(page_ids(&shouted), ids, "{shouted}");
    let (_, by_member) = flows.get(&format!("/flows?size=50&q={member_id}")).await;
    assert_eq!(page_ids(&by_member).len(), 1, "{by_member}");
    let (_, searched) = flows.get(&format!("/flows?q={search}")).await;
    assert_eq!(page_ids(&searched), ids, "{searched}");
    assert_eq!(
        searched["nextBefore"],
        serde_json::Value::Null,
        "{searched}"
    );
    for refused in ["?size=0", "?before=x", "?size=2&size=3", "?after=1"] {
        let (code, body) = flows.get(&format!("/flows{refused}")).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{refused} {body}");
        assert_eq!(body["error"], "INVALID_PAGE", "{refused} {body}");
    }
}

fn rand_suffix(text: &str) -> u64 {
    text.bytes().fold(0_u64, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(u64::from(byte))
    })
}

#[tokio::test]
async fn answers_not_found_for_a_flow_it_never_saw() {
    let flows = EventFlow::start().await;

    let (status, body) = flows.text(&format!("/flows/RECHARGE/{}", flow_id())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        r#"{"error":"FLOW_NOT_FOUND","message":"No flow has this type and id."}"#
    );
    assert_eq!(flows.text("/flows/NO_SUCH_TYPE/x").await, (status, body));
}

#[tokio::test]
async fn refuses_a_status_it_does_not_know() {
    let flows = EventFlow::start().await;

    for path in [
        "/flows?status=LOST",
        "/flows?status=",
        "/flows?status=failed",
        "/flows?flowType=PAYMENT&status=LOST",
    ] {
        assert_eq!(
            flows.text(path).await,
            (
                StatusCode::BAD_REQUEST,
                r#"{"error":"INVALID_STATUS","message":"Ask for the status IN_PROGRESS, SUCCEEDED or FAILED, or for none."}"#.to_owned()
            ),
            "{path}"
        );
    }
}

#[tokio::test]
async fn collects_the_steps_of_a_remittance_a_payment_and_a_settlement_under_their_own_type() {
    let flows = EventFlow::start().await;
    let remittance = flow_id();
    let payment = flow_id();
    let settlement = format!("settlement-{}", flow_id());

    for record in [
        step(
            "REMITTANCE",
            &remittance,
            "REMITTANCE_REQUESTED",
            "remittance-service",
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "REMITTANCE",
            &remittance,
            "SENDER_DEBITED",
            "remittance-service",
            "SUCCEEDED",
            None,
            at(10),
        ),
        step(
            "REMITTANCE",
            &remittance,
            "BANK_TRANSFERRED",
            "remittance-service",
            "FAILED",
            Some("The bank refused the transfer"),
            at(20),
        ),
        step(
            "REMITTANCE",
            &remittance,
            "SENDER_REFUNDED",
            "remittance-service",
            "SUCCEEDED",
            None,
            at(30),
        ),
        step(
            "PAYMENT",
            &payment,
            "PAYMENT_REQUESTED",
            "payment-service",
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "PAYMENT",
            &payment,
            "PAYER_DEBITED",
            "payment-service",
            "SUCCEEDED",
            None,
            at(10),
        ),
        step(
            "SETTLEMENT",
            &settlement,
            "SETTLEMENT_STARTED",
            "settlement-service",
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "SETTLEMENT",
            &settlement,
            "MERCHANT_PAID_OUT",
            "settlement-service",
            "SUCCEEDED",
            None,
            at(10),
        ),
    ] {
        flows.send(&record).await;
    }

    let refunded = flows.flow("REMITTANCE", &remittance).await;
    assert_eq!(refunded["status"], "FAILED");
    assert_eq!(refunded["failedStep"], "BANK_TRANSFERRED");
    assert_eq!(refunded["lastStep"], "SENDER_REFUNDED");
    assert_eq!(flows.flow("PAYMENT", &payment).await["status"], "SUCCEEDED");
    assert_eq!(
        flows.flow("SETTLEMENT", &settlement).await["status"],
        "IN_PROGRESS"
    );
    assert_eq!(
        flows.get(&format!("/flows/RECHARGE/{payment}")).await.0,
        StatusCode::NOT_FOUND
    );

    flows
        .send(&step(
            "SETTLEMENT",
            &settlement,
            "PAYMENT_SETTLED",
            "settlement-service",
            "SUCCEEDED",
            None,
            at(20),
        ))
        .await;
    let settled = flows.flow("SETTLEMENT", &settlement).await;
    assert_eq!(settled["status"], "SUCCEEDED");
    assert_eq!(settled["stepCount"], 3);
}

#[tokio::test]
async fn collects_the_steps_of_a_refund_under_its_own_type_and_ends_it_once_the_payer_is_refunded()
{
    let flows = EventFlow::start().await;
    let (refunded, refused) = (flow_id(), flow_id());

    for record in [
        step(
            "REFUND",
            &refunded,
            "REFUND_REQUESTED",
            "payment-service",
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "REFUND",
            &refused,
            "REFUND_REQUESTED",
            "payment-service",
            "SUCCEEDED",
            None,
            at(0),
        ),
    ] {
        flows.send(&record).await;
    }
    assert_eq!(
        flows.flow("REFUND", &refunded).await["status"],
        "IN_PROGRESS"
    );

    for record in [
        step(
            "REFUND",
            &refunded,
            "PAYER_REFUNDED",
            "payment-service",
            "SUCCEEDED",
            None,
            at(10),
        ),
        step(
            "REFUND",
            &refused,
            "PAYER_REFUNDED",
            "payment-service",
            "FAILED",
            Some("REFUND_OVER_THE_PAYMENT"),
            at(10),
        ),
    ] {
        flows.send(&record).await;
    }

    let done = flows.flow("REFUND", &refunded).await;
    assert_eq!(done["status"], "SUCCEEDED");
    assert_eq!(steps(&done), ["REFUND_REQUESTED", "PAYER_REFUNDED"]);
    let failed = flows.flow("REFUND", &refused).await;
    assert_eq!(failed["status"], "FAILED");
    assert_eq!(failed["failedStep"], "PAYER_REFUNDED");
    assert_eq!(flows.get("/flows?flowType=REFUND").await.0, StatusCode::OK);
}

#[tokio::test]
async fn refuses_for_good_a_step_that_belongs_to_another_type_of_flow() {
    let flows = EventFlow::start().await;
    let id = flow_id();

    assert!(
        flows
            .refuses_for_good(&step(
                "PAYMENT",
                &id,
                "SENDER_DEBITED",
                "payment-service",
                "SUCCEEDED",
                None,
                at(0),
            ))
            .await
    );
    flows
        .send(&step(
            "PAYMENT",
            &id,
            "PAYMENT_REQUESTED",
            "payment-service",
            "SUCCEEDED",
            None,
            at(10),
        ))
        .await;

    assert_eq!(
        steps(&flows.flow("PAYMENT", &id).await),
        ["PAYMENT_REQUESTED"]
    );
}

#[tokio::test]
async fn filters_the_list_by_type_and_by_type_and_status_together() {
    let flows = EventFlow::start().await;
    let recharge_id = flow_id();
    let paid = flow_id();
    let refused = flow_id();

    flows
        .send(&step(
            "RECHARGE",
            &recharge_id,
            "RECHARGE_REQUESTED",
            "money-service",
            "SUCCEEDED",
            None,
            at(300_000),
        ))
        .await;
    flows
        .send(&step(
            "PAYMENT",
            &paid,
            "PAYER_DEBITED",
            "payment-service",
            "SUCCEEDED",
            None,
            at(301_000),
        ))
        .await;
    flows
        .send(&step(
            "PAYMENT",
            &refused,
            "PAYMENT_REQUESTED",
            "payment-service",
            "FAILED",
            Some("The payer does not exist or is not valid"),
            at(302_000),
        ))
        .await;

    let (_, payments) = flows.get("/flows?flowType=PAYMENT").await;
    let payment_ids = support::flow_ids(&payments);
    assert!(in_order(&payment_ids, &refused, &paid));
    assert!(!payment_ids.contains(&recharge_id));
    assert!(
        payments["flows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|flow| flow["flowType"] == "PAYMENT")
    );
    let failed_payments = flows
        .flow_ids("/flows?flowType=PAYMENT&status=FAILED")
        .await;
    assert!(failed_payments.contains(&refused));
    assert!(!failed_payments.contains(&paid) && !failed_payments.contains(&recharge_id));
    let all = flows.flow_ids("/flows").await;
    assert!(
        [&recharge_id, &paid, &refused]
            .iter()
            .all(|id| all.contains(id))
    );
}

#[tokio::test]
async fn refuses_a_flow_type_it_does_not_know_before_it_looks_at_the_status() {
    let flows = EventFlow::start().await;

    for path in [
        "/flows?flowType=TRANSFER",
        "/flows?flowType=payment",
        "/flows?flowType=",
        "/flows?flowType=TRANSFER&status=LOST",
    ] {
        assert_eq!(
            flows.text(path).await,
            (
                StatusCode::BAD_REQUEST,
                r#"{"error":"INVALID_FLOW_TYPE","message":"Ask for one of the flow types [RECHARGE, REMITTANCE, PAYMENT, SETTLEMENT], or for none."}"#.to_owned()
            ),
            "{path}"
        );
    }
}

#[tokio::test]
async fn forgets_the_flows_whose_last_step_is_older_than_the_retention_period_with_all_their_steps()
{
    let flows = EventFlow::start().await;
    let now = OffsetDateTime::now_utc();
    let forgotten = flow_id();
    let kept = flow_id();
    let still_moving = flow_id();

    for record in [
        step(
            "REMITTANCE",
            &forgotten,
            "REMITTANCE_REQUESTED",
            "remittance-service",
            "SUCCEEDED",
            None,
            now - Duration::days(1002),
        ),
        step(
            "REMITTANCE",
            &forgotten,
            "SENDER_DEBITED",
            "remittance-service",
            "SUCCEEDED",
            None,
            now - Duration::days(1001),
        ),
        step(
            "REMITTANCE",
            &kept,
            "REMITTANCE_REQUESTED",
            "remittance-service",
            "SUCCEEDED",
            None,
            now - Duration::days(29),
        ),
        step(
            "SETTLEMENT",
            &still_moving,
            "SETTLEMENT_STARTED",
            "settlement-service",
            "IN_PROGRESS",
            Some("waits"),
            now - Duration::days(1001),
        ),
        step(
            "SETTLEMENT",
            &still_moving,
            "MERCHANT_PAID_OUT",
            "settlement-service",
            "SUCCEEDED",
            None,
            now - Duration::days(1),
        ),
    ] {
        flows.send(&record).await;
    }

    assert!(flows.flows.forget_old_flows().await.unwrap() > 0);

    assert_eq!(
        flows.get(&format!("/flows/REMITTANCE/{forgotten}")).await.0,
        StatusCode::NOT_FOUND
    );
    let remittances = flows.flow_ids("/flows?flowType=REMITTANCE").await;
    assert!(remittances.contains(&kept) && !remittances.contains(&forgotten));
    assert_eq!(
        flows.flow("REMITTANCE", &kept).await["status"],
        "IN_PROGRESS"
    );
    assert_eq!(
        steps(&flows.flow("SETTLEMENT", &still_moving).await),
        ["SETTLEMENT_STARTED", "MERCHANT_PAID_OUT"]
    );
    assert_eq!(flows.rows("SELECT count(*) FROM flow_step").await, 3);
    assert_eq!(flows.flows.forget_old_flows().await.unwrap(), 0);
}

#[tokio::test]
async fn answers_every_field_in_one_order_and_its_instants_to_the_microsecond() {
    let flows = EventFlow::start().await;
    let id = flow_id();
    let base = start();

    flows.send(&format!(
        r#"{{"flowType":"PAYMENT","flowId":"{id}","step":"PAYMENT_REQUESTED","service":"payment-service","outcome":"FAILED","reason":"no","occurredAt":"2026-11-26T10:00:00.1234565+09:00","extra":1}}"#
    )).await;
    flows.send(&format!(
        r#"{{"flowType":"PAYMENT","flowId":"{id}","step":"PAYER_DEBITED","service":"payment-service","outcome":"SUCCEEDED","occurredAt":"{}","membershipId":"7","amount":-5}}"#,
        support::instant(base + Duration::nanoseconds(123_456_400))
    )).await;

    let (status, body) = flows.text(&format!("/flows/PAYMENT/{id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        format!(
            r#"{{"flowType":"PAYMENT","flowId":"{id}","status":"FAILED","membershipId":"7","amount":-5,"startedAt":"2026-11-26T01:00:00.123456Z","updatedAt":"2026-11-26T01:00:00.123457Z","lastStep":"PAYER_DEBITED","failedStep":"PAYMENT_REQUESTED","stepCount":2,"steps":[{{"step":"PAYMENT_REQUESTED","service":"payment-service","outcome":"FAILED","reason":"no","occurredAt":"2026-11-26T01:00:00.123457Z"}},{{"step":"PAYER_DEBITED","service":"payment-service","outcome":"SUCCEEDED","reason":null,"occurredAt":"2026-11-26T01:00:00.123456Z"}}]}}"#
        )
    );
    let (_, listed) = flows.text("/flows?flowType=PAYMENT").await;
    assert_eq!(
        listed,
        format!(
            r#"{{"flows":[{{"flowType":"PAYMENT","flowId":"{id}","status":"FAILED","membershipId":"7","amount":-5,"startedAt":"2026-11-26T01:00:00.123456Z","updatedAt":"2026-11-26T01:00:00.123457Z","lastStep":"PAYER_DEBITED","failedStep":"PAYMENT_REQUESTED","stepCount":2}}],"nextBefore":null}}"#
        )
    );
}

#[tokio::test]
async fn refuses_for_good_a_step_whose_values_do_not_fit_their_columns_and_keeps_the_longest_that_do()
 {
    let flows = EventFlow::start().await;
    let longest_id = "f".repeat(255 - "SETTLEMENT/".len());
    let too_long_id = format!("{longest_id}f");
    let longest_reason = "r".repeat(500);

    for skipped in [
        step(
            "SETTLEMENT",
            &too_long_id,
            "SETTLEMENT_STARTED",
            "settlement-service",
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "SETTLEMENT",
            &longest_id,
            "SETTLEMENT_STARTED",
            &"s".repeat(256),
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "SETTLEMENT",
            &longest_id,
            "SETTLEMENT_STARTED",
            "settlement-service",
            "FAILED",
            Some(&"r".repeat(501)),
            at(0),
        ),
        step(
            "SETTLEMENT",
            &longest_id,
            "SETTLEMENT_STARTED",
            " ",
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "SETTLEMENT",
            " ",
            "SETTLEMENT_STARTED",
            "settlement-service",
            "SUCCEEDED",
            None,
            at(0),
        ),
        step(
            "SETTLEMENT",
            &longest_id,
            "SETTLEMENT_STARTED",
            "settlement-service",
            "LOST",
            None,
            at(0),
        ),
        format!(
            r#"{{"flowType":"SETTLEMENT","flowId":"{longest_id}","step":"SETTLEMENT_STARTED","service":"s","outcome":"SUCCEEDED","occurredAt":"yesterday"}}"#
        ),
        format!(
            r#"{{"flowType":"SETTLEMENT","flowId":"{longest_id}","step":"SETTLEMENT_STARTED","service":"s","outcome":"SUCCEEDED","occurredAt":"2026-11-26T01:00:00Z","membershipId":"{}"}}"#,
            "7".repeat(256)
        ),
    ] {
        assert!(flows.refuses_for_good(&skipped).await, "{skipped}");
    }
    assert_eq!(flows.rows("SELECT count(*) FROM flow_step").await, 0);

    flows
        .send(&step(
            "SETTLEMENT",
            &longest_id,
            "SETTLEMENT_STARTED",
            &"s".repeat(255),
            "FAILED",
            Some(&longest_reason),
            at(0),
        ))
        .await;
    let flow = flows.flow("SETTLEMENT", &longest_id).await;
    assert_eq!(flow["steps"][0]["reason"], longest_reason.as_str());
    assert_eq!(flows.rows("SELECT count(*) FROM flow").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn records_each_step_once_and_sums_up_every_step_when_copies_and_steps_of_one_flow_arrive_together()
 {
    let flows = std::sync::Arc::new(EventFlow::start().await);
    let ids: Vec<String> = (0..30).map(|_| flow_id()).collect();
    let names = [
        "RECHARGE_REQUESTED",
        "MEMBERSHIP_CHECKED",
        "BANK_ACCOUNT_CHECKED",
        "BANK_CHARGED",
        "WALLET_INCREASED",
    ];

    let mut deliveries = tokio::task::JoinSet::new();
    for (minute, id) in (0..).zip(&ids) {
        for copy in 0..2 {
            for (index, name) in (0..).zip(names) {
                let flows = flows.clone();
                let record = recharge(
                    id,
                    name,
                    "money-service",
                    "SUCCEEDED",
                    None,
                    minute * 60_000 + index * 10 + copy,
                );
                deliveries.spawn(async move {
                    loop {
                        match flows.deliver(&record).await {
                            Err(Refused::Later) => {}
                            answered => return answered,
                        }
                    }
                });
            }
        }
    }
    let delivered = tokio::time::timeout(std::time::Duration::from_secs(60), deliveries.join_all())
        .await
        .expect("every record is taken within a minute");

    assert!(delivered.iter().all(Result::is_ok));
    assert_eq!(flows.rows("SELECT count(*) FROM flow_step").await, 150);
    let (_, listed) = flows.get("/flows").await;
    let listed = listed["flows"].as_array().unwrap();
    assert_eq!(listed.len(), 30);
    for flow in listed {
        assert_eq!(flow["stepCount"], 5, "{flow}");
        assert_eq!(flow["lastStep"], "WALLET_INCREASED", "{flow}");
        assert_eq!(flow["status"], "SUCCEEDED", "{flow}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn records_a_step_only_after_the_step_of_the_same_flow_that_is_being_recorded() {
    let flows = std::sync::Arc::new(EventFlow::start().await);
    let id = flow_id();
    let mut other = flows.database.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("RECHARGE/{id}"))
        .execute(&mut *other)
        .await
        .unwrap();

    let waiting = {
        let flows = flows.clone();
        let record = recharge(
            &id,
            "RECHARGE_REQUESTED",
            "money-service",
            "SUCCEEDED",
            None,
            0,
        );
        tokio::spawn(async move { flows.deliver(&record).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let finished_while_locked = waiting.is_finished();
    other.commit().await.unwrap();
    let delivered = waiting.await.unwrap();

    assert!(!finished_while_locked);
    assert_eq!(delivered, Ok(()));
    assert_eq!(flows.flow("RECHARGE", &id).await["stepCount"], 1);
}

#[tokio::test]
async fn asks_for_the_record_again_while_the_database_is_down_and_tells_a_reader_to_come_again() {
    let flows = EventFlow::start().await;
    let id = flow_id();
    flows.postgres.container.stop().await.unwrap();

    assert!(
        flows
            .deliver(&recharge(
                &id,
                "RECHARGE_REQUESTED",
                "money-service",
                "SUCCEEDED",
                None,
                0
            ))
            .await
            .is_err()
    );
    for path in ["/flows".to_owned(), format!("/flows/RECHARGE/{id}")] {
        let (status, body) = flows.get(&path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(body["error"], "DATABASE_UNAVAILABLE");
    }
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_newest_fifty_flows_and_the_mark_of_the_next_page() {
    let flows = EventFlow::start().await;
    for minute in 0..51 {
        flows
            .send(&recharge(
                &flow_id(),
                "RECHARGE_REQUESTED",
                "money-service",
                "SUCCEEDED",
                None,
                minute * 60_000,
            ))
            .await;
    }

    let (_, first) = flows.get("/flows").await;
    let mark = first["nextBefore"].as_str().unwrap();
    let (_, second) = flows.get(&format!("/flows?before={mark}")).await;
    let listed = first["flows"].as_array().unwrap();
    assert_eq!(listed.len(), 50);
    assert_eq!(listed[0]["startedAt"], "2026-11-26T01:50:00Z");
    assert_eq!(listed[49]["startedAt"], "2026-11-26T01:01:00Z");
    assert_eq!(second["flows"].as_array().unwrap().len(), 1, "{second}");
    assert_eq!(second["flows"][0]["startedAt"], "2026-11-26T01:00:00Z");
    assert_eq!(second["nextBefore"], serde_json::Value::Null, "{second}");
}
