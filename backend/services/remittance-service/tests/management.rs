mod support;

use reqwest::StatusCode;
use support::{Remittance, request_id, to_member};

#[tokio::test]
async fn the_health_reports_the_database_and_liveness_and_readiness_do_not() {
    let remittance = Remittance::start().await;
    let health = |path: &'static str| {
        let request = remittance
            .client()
            .get(format!("{}{path}", remittance.management));
        async { remittance.send(request).await }
    };

    for path in [
        "/actuator/health",
        "/actuator/health/liveness",
        "/actuator/health/readiness",
    ] {
        let (status, body) = health(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }

    remittance.postgres.container.stop().await.unwrap();

    let (status, body) = health("/actuator/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "DOWN");
    for path in ["/actuator/health/liveness", "/actuator/health/readiness"] {
        let (status, body) = health(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }
}

#[tokio::test]
async fn the_management_port_answers_the_pool_and_the_request_timings_under_the_names_the_dashboards_read()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "1000"))
        .await;

    let text = remittance
        .client()
        .get(format!("{}/actuator/prometheus", remittance.management))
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
    assert!(text.contains(r#"http_server_requests_seconds_count{method="POST",uri="/remittance/request",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_client_requests_seconds_count{method="POST",uri="/money/decrease",status="200",outcome="SUCCESS"} 1"#), "{text}");
}
