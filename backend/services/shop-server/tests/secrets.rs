mod support;

use std::process::Command;

use reqwest::StatusCode;
use serde_json::json;
use support::{JayPay, Shop, closed_address, credential, logged, order_id};

fn start(configure: impl FnOnce(&mut Command)) -> (bool, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_shop-server"));
    command
        .env_clear()
        .env("JAYPAY_API_URL", "http://127.0.0.1:9")
        .env("JAYPAY_SITE_URL", "https://jaypay.example")
        .env("SHOP_URL", "https://shop.example")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:9")
        .env("SERVICE_IDENTITY", "declared");
    configure(&mut command);
    let output = command.output().unwrap();
    (
        output.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    )
}

#[test]
fn does_not_start_with_a_key_that_cannot_be_sent() {
    for value in [" ", "two words"] {
        let (started, output) = start(|command| {
            command.env("JAYPAY_API_KEY", value);
        });

        assert!(!started, "{value:?} {output}");
        assert!(
            output.contains("JAYPAY_API_KEY holds a character"),
            "{output}"
        );
    }
}

#[tokio::test]
async fn without_a_key_the_shop_runs_and_asks_jaypay_for_nothing() {
    let jaypay = JayPay::taking(&credential());
    let api = jaypay.start().await;
    let shop = Shop::without_a_key(api, jaypay).await;
    let items = json!([{"productId": "house-blend", "quantity": 1}]);

    let ((status, body), output) = logged(shop.post("/api/orders", json!({"items": items}))).await;

    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"], "CHECKOUT_NOT_OPENED");
    assert!(shop.jaypay.authorizations().is_empty());
    assert!(
        output.text().contains("the shop holds no API key"),
        "{}",
        output.text()
    );
    assert_eq!(shop.get("/api/products").await.0, StatusCode::OK);
    assert_eq!(shop.management("/health/ready").await.0, StatusCode::OK);
}

#[test]
fn does_not_start_without_an_address_and_does_not_print_the_key() {
    let value = credential();
    for missing in ["JAYPAY_API_URL", "JAYPAY_SITE_URL", "SHOP_URL"] {
        let (started, output) = start(|command| {
            command.env("JAYPAY_API_KEY", &value).env_remove(missing);
        });

        assert!(!started, "{missing} {output}");
        assert!(
            output.contains(&format!("{missing} is not set")),
            "{output}"
        );
        assert!(!output.contains(&value), "{output}");
    }
}

#[tokio::test]
async fn the_key_is_in_no_log_line_and_in_no_answer() {
    let shop = Shop::start().await;
    let items = json!([{"productId": "house-blend", "quantity": 1}]);

    let (answers, output) = logged(async {
        let mut answers = Vec::new();
        let placed = shop.place(items.clone()).await;
        let id = order_id(&placed).to_owned();
        let session_id = shop.jaypay.session_of(&id);
        answers.push(placed.to_string());
        answers.push(shop.confirm(&id, &session_id).await.1.to_string());
        answers.push(shop.get("/api/orders").await.1.to_string());
        for (status, body) in [
            (
                StatusCode::UNAUTHORIZED,
                json!({"error": "INVALID_API_KEY", "message": format!("Bearer {}", shop.credential)}),
            ),
            (
                StatusCode::BAD_REQUEST,
                json!({"error": format!("Bearer {}", shop.credential), "message": "no"}),
            ),
            (StatusCode::OK, json!({"echo": shop.credential})),
        ] {
            shop.jaypay.answers(status, &body.to_string());
            answers.push(
                shop.post("/api/orders", json!({"items": items}))
                    .await
                    .1
                    .to_string(),
            );
            answers.push(shop.confirm(&id, &session_id).await.1.to_string());
        }
        let away = Shop::calling(
            closed_address(),
            JayPay::taking(&shop.credential),
            shop.credential.clone(),
        )
        .await;
        answers.push(
            away.post("/api/orders", json!({"items": items}))
                .await
                .1
                .to_string(),
        );
        answers
    })
    .await;

    let logs = output.text();
    assert!(logs.contains("JayPay refused the request"), "{logs}");
    assert!(logs.contains("INVALID_API_KEY"), "{logs}");
    assert!(logs.contains("JayPay did not answer"), "{logs}");
    assert!(
        logs.contains("JayPay answered something that is not a checkout session"),
        "{logs}"
    );
    assert!(!logs.contains(&shop.credential), "{logs}");
    assert!(!logs.contains("Bearer"), "{logs}");
    for answer in answers {
        assert!(!answer.contains(&shop.credential), "{answer}");
    }
}
