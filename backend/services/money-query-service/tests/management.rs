mod support;

use reqwest::StatusCode;
use serde_json::Value;
use support::{MoneyQuery, member, recharged};

async fn get(base: &str, query: &MoneyQuery, path: &str) -> (StatusCode, Value) {
    let response = query
        .client()
        .get(format!("{base}{path}"))
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_default())
}

fn assert_default_error(body: &Value, status: u16, error: &str, path: &str) {
    assert_eq!(body["status"], status, "{body}");
    assert_eq!(body["error"], error, "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_health_reports_the_database_and_liveness_and_readiness_do_not() {
    let query = MoneyQuery::start().await;

    for path in [
        "/actuator/health",
        "/actuator/health/liveness",
        "/actuator/health/readiness",
    ] {
        let (status, body) = get(&query.management, &query, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }

    query.postgres.container.stop().await.unwrap();

    let (status, body) = get(&query.management, &query, "/actuator/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "DOWN");
    for path in ["/actuator/health/liveness", "/actuator/health/readiness"] {
        let (status, body) = get(&query.management, &query, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_management_port_answers_the_pool_and_the_timings_under_the_names_the_dashboards_read()
{
    let query = MoneyQuery::start().await;
    query.send(&recharged(&member(), 700)).await;
    query.total_at("Seocho").await;
    query.answer("/nowhere").await;

    let text = query
        .client()
        .get(format!("{}/actuator/prometheus", query.management))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    for name in [
        "hikaricp_connections_active ",
        "hikaricp_connections_idle ",
        "hikaricp_connections_pending 0",
        "hikaricp_connections_max 3",
    ] {
        assert!(
            text.lines().any(|line| line.starts_with(name)),
            "{name}: {text}"
        );
    }
    assert!(text.contains(r#"http_server_requests_seconds_count{method="GET",uri="/money/query/get-money-sum-by-address/{address}",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_server_requests_seconds_count{method="GET",uri="NOT_FOUND",status="404",outcome="CLIENT_ERROR"} 1"#), "{text}");
    assert!(text.contains(r#"http_client_requests_seconds_count{method="GET",uri="/memberships/{membershipId}",status="200",outcome="SUCCESS"} 1"#), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_port_answers_no_management_endpoint_and_the_management_port_nothing_else() {
    let query = MoneyQuery::start().await;

    for path in [
        "/actuator",
        "/actuator/health",
        "/actuator/prometheus",
        "/v3/api-docs",
        "/swagger-ui/index.html",
        "/money/query/get-money-sum-by-address/",
        "/money/query/get-money-sum-by-address/Seocho/1",
    ] {
        let (status, body) = get(&query.service, &query, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_default_error(&body, 404, "Not Found", path);
    }
    for path in ["/actuator", "/actuator/env", "/actuator/info", "/unmapped"] {
        let (status, body) = get(&query.management, &query, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_default_error(&body, 404, "Not Found", path);
    }
    let response = query
        .client()
        .post(format!(
            "{}/money/query/get-money-sum-by-address/Seocho",
            query.service
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_default_error(
        &response.json().await.unwrap(),
        405,
        "Method Not Allowed",
        "/money/query/get-money-sum-by-address/Seocho",
    );
}
