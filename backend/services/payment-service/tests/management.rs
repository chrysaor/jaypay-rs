mod support;

use reqwest::StatusCode;
use support::{Payment, payment, request_id};

#[tokio::test]
async fn the_health_reports_the_database_and_liveness_and_readiness_do_not() {
    let service = Payment::start().await;
    let health = |path: &'static str| {
        let request = service
            .client()
            .get(format!("{}{path}", service.management));
        async { service.send(request).await }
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

    service.postgres.container.stop().await.unwrap();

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
async fn the_management_port_answers_the_pool_the_request_timings_and_the_payout_stop_under_the_names_the_dashboards_and_the_alert_read()
 {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(5000);
    let merchant = service.jaypay.merchant();
    service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;

    let text = service.metrics().await;

    for name in [
        "hikaricp_connections_active ",
        "hikaricp_connections_idle ",
        "hikaricp_connections_pending 0",
        "hikaricp_connections_max 3",
        "# TYPE jaypay_settlement_payouts_stopped gauge",
        "# HELP jaypay_settlement_payouts_stopped 1 while settlement pays nothing out until an admin lifts the payout stop, 0 while it pays out",
        "jaypay_settlement_payouts_stopped 0",
    ] {
        assert!(
            text.lines().any(|line| line.starts_with(name)),
            "{name}: {text}"
        );
    }
    assert!(text.contains(r#"http_server_requests_seconds_count{method="POST",uri="/payment/request",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_client_requests_seconds_count{method="POST",uri="/money/decrease",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_client_requests_seconds_count{method="GET",uri="/memberships/{membershipId}",status="200",outcome="SUCCESS"} 2"#), "{text}");
}
