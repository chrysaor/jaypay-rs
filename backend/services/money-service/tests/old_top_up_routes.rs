mod support;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{
    Money, change_body, new_request_id,
    old_top_ups::{Left, left},
};
use uuid::Uuid;

const STAFF: &str = "operator-kim";
const WRITTEN_BY_AN_OLD_TOP_UP: [&str; 14] = [
    "wallet",
    "wallet_change",
    "ledger_entry",
    "ledger_line",
    "ledger_command",
    "ledger_top_up_opened",
    "outlast_saga",
    "outlast_outbox",
    "outlast_deadline",
    "review_action",
    "approval_request",
    "top_up_admission",
    "top_up_retirement",
    "wallet_recharged_set_aside",
];

async fn kept(money: &Money) -> Vec<(String, i64, String)> {
    let mut kept = Vec::new();
    for table in WRITTEN_BY_AN_OLD_TOP_UP {
        let (rows, digest): (i64, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT count(*), coalesce(md5(string_agg(kept::text, ',' ORDER BY kept::text)), '') \
             FROM {table} kept"
        )))
        .fetch_one(money.owner.pool())
        .await
        .unwrap();
        kept.push((table.to_owned(), rows, digest));
    }
    kept
}

async fn asked(money: &Money, method: Method, path: &str, body: &Value) -> StatusCode {
    let mut request = money
        .client()
        .request(method.clone(), format!("{}{path}", money.service))
        .header("x-jaypay-staff", STAFF)
        .header("x-jaypay-service", "wallet-service");
    if method == Method::POST {
        request = request.json(body);
    }
    request.send().await.unwrap().status()
}

#[tokio::test]
async fn the_routes_of_the_old_top_ups_are_gone_and_a_request_to_one_writes_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(1000).await;
    let in_review = left(&money, &member, 700, Left::RefundUnconfirmed).await;
    let credited = left(&money, &member, 300, Left::Credited).await;
    let acting = json!({
        "reason": "The bank confirmed the refund",
        "reasonCode": "SYSTEM_FAULT",
        "reference": "CASE-1",
        "outcome": "REFUNDED",
    });
    let retiring = json!({
        "reason": "Every old top-up ended",
        "reasonCode": "SYSTEM_FAULT",
        "reference": "CASE-1",
        "drainVersion": 1,
        "noticesSentAgain": [],
    });
    let top_up: Value =
        serde_json::from_str(&change_body(&new_request_id(), &member, "500")).unwrap();
    let work = Uuid::now_v7();
    let before = kept(&money).await;

    let gone = [
        (Method::POST, "/money/increase-eda".to_owned(), &top_up),
        (Method::GET, format!("/money/top-ups/{member}"), &top_up),
        (
            Method::GET,
            "/money/top-up-retirement".to_owned(),
            &retiring,
        ),
        (
            Method::POST,
            "/money/top-up-retirement".to_owned(),
            &retiring,
        ),
        (
            Method::GET,
            "/money/top-up-retirement/notices".to_owned(),
            &retiring,
        ),
        (Method::GET, "/money/reviews".to_owned(), &acting),
        (Method::GET, format!("/money/reviews/{in_review}"), &acting),
        (
            Method::POST,
            format!("/money/reviews/{in_review}/ask-again"),
            &acting,
        ),
        (
            Method::POST,
            format!("/money/reviews/{in_review}/resolve"),
            &acting,
        ),
        (Method::GET, "/ledger/legacy-top-ups".to_owned(), &acting),
        (Method::GET, "/money/late-work".to_owned(), &acting),
        (
            Method::GET,
            "/money/late-work/deadlines".to_owned(),
            &acting,
        ),
        (Method::GET, "/money/late-work/messages".to_owned(), &acting),
        (
            Method::GET,
            "/money/late-work/set-aside".to_owned(),
            &acting,
        ),
        (
            Method::POST,
            format!("/money/late-work/deadlines/{work}/run-again"),
            &acting,
        ),
        (
            Method::POST,
            format!("/money/late-work/messages/{work}/cancel"),
            &acting,
        ),
        (
            Method::POST,
            format!("/money/late-work/messages/{work}/set-aside"),
            &acting,
        ),
        (
            Method::POST,
            format!("/money/late-work/set-aside/{work}/send-again"),
            &acting,
        ),
    ];
    for (method, path, body) in gone {
        let status = asked(&money, method.clone(), &path, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }

    assert_eq!(kept(&money).await, before);
    assert_eq!(money.balance_of(&member).await, 1300, "{credited}");
}

#[tokio::test]
async fn the_reads_that_wallet_service_of_the_release_before_calls_still_answer() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let credited = left(&money, &member, 300, Left::Credited).await;

    for path in [
        format!("/money/old-top-ups?membershipId={member}"),
        format!("/ledger/request-ids/{credited}"),
    ] {
        let status = asked(&money, Method::GET, &path, &Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{path}");
    }
}
