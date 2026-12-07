mod support;

use reqwest::StatusCode;
use support::Shop;

#[tokio::test]
async fn the_management_port_answers_health_and_the_service_port_does_not() {
    let shop = Shop::start().await;

    for path in ["/health", "/health/live", "/health/ready"] {
        let (status, body) = shop.management(path).await;

        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
        assert_eq!(shop.get(path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
}
