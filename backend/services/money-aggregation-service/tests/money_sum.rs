mod support;

use std::collections::HashSet;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Aggregation, SUM, Services, assert_default_error};

const NOT_CONFIRMED: &str = r#"{"error":"MONEY_SUM_NOT_CONFIRMED","message":"A service the sum is read from did not answer. Send the same request again."}"#;

async fn seocho() -> (Services, Aggregation) {
    let services = Services::default();
    services
        .member("Seocho", "7", 3000)
        .member("Seocho", "8", 1500)
        .member("Gangnam", "9", 9999);
    let url = services.start().await;
    let aggregation = Aggregation::start(url.clone(), url).await;
    (services, aggregation)
}

#[tokio::test]
async fn sums_the_balances_of_the_members_at_an_address() {
    let (_, aggregation) = seocho().await;

    let (status, body) = aggregation.sum(json!({"address": "Seocho"})).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "4500");
}

#[tokio::test]
async fn a_sum_while_membership_service_fails_with_5xx_answers_503_and_the_sum_after_the_outage_is_whole()
 {
    let (services, aggregation) = seocho().await;
    services.membership_answers(StatusCode::SERVICE_UNAVAILABLE, "");

    assert_eq!(
        aggregation.sum(json!({"address": "Seocho"})).await,
        (StatusCode::SERVICE_UNAVAILABLE, NOT_CONFIRMED.to_owned())
    );

    services.recover();
    assert_eq!(
        aggregation.sum(json!({"address": "Seocho"})).await,
        (StatusCode::OK, "4500".to_owned())
    );
}

#[tokio::test]
async fn a_sum_while_money_service_fails_with_5xx_answers_503_and_the_sum_after_the_outage_is_whole()
 {
    let (services, aggregation) = seocho().await;
    services.money_answers(StatusCode::INTERNAL_SERVER_ERROR, r#"{"error":"boom"}"#);

    assert_eq!(
        aggregation.sum(json!({"address": "Seocho"})).await,
        (StatusCode::SERVICE_UNAVAILABLE, NOT_CONFIRMED.to_owned())
    );

    services.recover();
    assert_eq!(
        aggregation.sum(json!({"address": "Seocho"})).await,
        (StatusCode::OK, "4500".to_owned())
    );
}

#[tokio::test]
async fn an_answer_that_is_empty_or_not_the_expected_json_answers_503() {
    let (services, aggregation) = seocho().await;

    for body in ["", "null", "{\"membershipId\":\"7\"}", "not json"] {
        services.membership_answers(StatusCode::OK, body);
        assert_eq!(
            aggregation.sum(json!({"address": "Seocho"})).await,
            (StatusCode::SERVICE_UNAVAILABLE, NOT_CONFIRMED.to_owned()),
            "membership-service answered {body:?}"
        );
    }
    services.recover();
    services.money_answers(StatusCode::OK, "");
    assert_eq!(
        aggregation.sum(json!({"address": "Seocho"})).await,
        (StatusCode::SERVICE_UNAVAILABLE, NOT_CONFIRMED.to_owned())
    );
}

#[tokio::test]
async fn a_service_that_does_not_answer_at_all_answers_503() {
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let url = reqwest::Url::parse(&format!("http://{closed}")).unwrap();
    let aggregation = Aggregation::start(url.clone(), url).await;

    assert_eq!(
        aggregation.sum(json!({"address": "Seocho"})).await,
        (StatusCode::SERVICE_UNAVAILABLE, NOT_CONFIRMED.to_owned())
    );
}

#[tokio::test]
async fn adds_up_the_balances_of_many_members_asking_for_at_most_a_hundred_at_a_time() {
    let services = Services::default();
    for id in 1..=250 {
        services.member("Seocho", &id.to_string(), 3_000_000_000);
    }
    let url = services.start().await;
    let aggregation = Aggregation::start(url.clone(), url).await;

    let (status, body) = aggregation.sum(json!({"address": "Seocho"})).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "750000000000");
    let requests = services.money_requests();
    assert!(
        requests
            .iter()
            .all(|request| request["targetMembershipIds"].as_array().unwrap().len() <= 100)
    );
    let asked: Vec<String> = requests
        .iter()
        .flat_map(|request| request["targetMembershipIds"].as_array().unwrap().clone())
        .map(|id| id.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(asked.len(), 250);
    assert_eq!(asked.iter().collect::<HashSet<_>>().len(), 250);
}

#[tokio::test]
async fn an_address_without_members_sums_to_zero_without_asking_for_balances() {
    let (services, aggregation) = seocho().await;

    assert_eq!(
        aggregation.sum(json!({"address": "Busan"})).await,
        (StatusCode::OK, "0".to_owned())
    );
    assert!(services.money_requests().is_empty());
}

#[tokio::test]
async fn sends_the_address_as_one_path_segment() {
    let (services, aggregation) = seocho().await;

    aggregation.sum(json!({"address": "Seo/cho 1"})).await;

    assert_eq!(
        services.membership_paths(),
        ["/memberships/address/Seo%2Fcho%201"]
    );
}

#[tokio::test]
async fn a_request_without_an_address_answers_500_like_spring() {
    let (services, aggregation) = seocho().await;

    for body in [json!({}), json!({"address": null})] {
        let (status, body) = aggregation
            .send(
                aggregation
                    .client()
                    .post(format!("{}{SUM}", aggregation.service))
                    .json(&body),
            )
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_default_error(&body, 500, "Internal Server Error", SUM);
    }
    assert!(services.membership_paths().is_empty());
}

#[tokio::test]
async fn ignores_the_fields_it_does_not_know() {
    let (_, aggregation) = seocho().await;

    assert_eq!(
        aggregation
            .sum(json!({"address": "Seocho", "currency": "KRW"}))
            .await,
        (StatusCode::OK, "4500".to_owned())
    );
}

#[tokio::test]
async fn a_body_that_is_not_json_answers_400_and_a_body_without_its_type_answers_415() {
    let (_, aggregation) = seocho().await;
    let url = format!("{}{SUM}", aggregation.service);

    let (status, body) = aggregation
        .send(
            aggregation
                .client()
                .post(&url)
                .header("content-type", "application/json")
                .body("{"),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_default_error(&body, 400, "Bad Request", SUM);

    let (status, body) = aggregation
        .send(
            aggregation
                .client()
                .post(&url)
                .header("content-type", "application/json")
                .body("null"),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_default_error(&body, 400, "Bad Request", SUM);

    let (status, body) = aggregation
        .send(
            aggregation
                .client()
                .post(&url)
                .body(r#"{"address":"Seocho"}"#),
        )
        .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_default_error(&body, 415, "Unsupported Media Type", SUM);
}

#[tokio::test]
async fn another_method_answers_405_and_another_path_answers_404() {
    let (_, aggregation) = seocho().await;

    let (status, body) = aggregation
        .send(
            aggregation
                .client()
                .get(format!("{}{SUM}", aggregation.service)),
        )
        .await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_default_error(&body, 405, "Method Not Allowed", SUM);

    let (status, body) = aggregation
        .send(
            aggregation
                .client()
                .get(format!("{}/money/aggregation", aggregation.service)),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_default_error(&body, 404, "Not Found", "/money/aggregation");
    assert_ne!(body, Value::Null);
}
