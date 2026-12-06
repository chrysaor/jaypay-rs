mod support;

use jaypay_common::{
    http_client::{HttpClient, REQUEST_TIMEOUT},
    metrics::Metrics,
};
use money_aggregation_service::{
    adapter::{membership::MembershipService, money::MoneyService},
    application::{Balances, Members},
    domain::MoneySumNotConfirmed,
};
use reqwest::StatusCode;
use serde_json::json;
use support::Services;

fn client() -> HttpClient {
    HttpClient::new("test-caller", Metrics::default(), REQUEST_TIMEOUT).unwrap()
}

#[tokio::test]
async fn lists_the_membership_ids_at_an_address() {
    let services = Services::default();
    services
        .member("Seocho", "7", 3000)
        .member("Seocho", "8", 1200)
        .member("Gangnam", "9", 1);
    let members = MembershipService::new(client(), services.start().await);

    assert_eq!(members.ids_at("Seocho").await.unwrap(), ["7", "8"]);
}

#[tokio::test]
async fn reads_the_money_of_the_requested_members() {
    let services = Services::default();
    services
        .member("Seocho", "7", 3000)
        .member("Seocho", "8", 1200);
    let money = MoneyService::new(client(), services.start().await);

    let balances = money.of(&["7".to_owned(), "8".to_owned()]).await.unwrap();

    assert_eq!(balances, [3000, 1200]);
    assert_eq!(
        services.money_requests(),
        [json!({"targetMembershipIds": ["7", "8"]})]
    );
}

#[tokio::test]
async fn a_balance_the_answer_leaves_out_counts_as_zero() {
    let services = Services::default();
    services.money_answers(
        StatusCode::OK,
        r#"[{"memberMoneyId":1,"membershipId":"7"},{"membershipId":"8","balance":5}]"#,
    );
    let money = MoneyService::new(client(), services.start().await);

    assert_eq!(
        money.of(&["7".to_owned(), "8".to_owned()]).await.unwrap(),
        [0, 5]
    );
}

#[tokio::test]
async fn an_answer_that_is_not_2xx_does_not_confirm_the_sum() {
    let services = Services::default();
    services.membership_answers(StatusCode::NOT_FOUND, "[]");
    services.money_answers(StatusCode::BAD_GATEWAY, "[]");
    let url = services.start().await;

    assert_eq!(
        MembershipService::new(client(), url.clone())
            .ids_at("Seocho")
            .await,
        Err(MoneySumNotConfirmed)
    );
    assert_eq!(
        MoneyService::new(client(), url).of(&["7".to_owned()]).await,
        Err(MoneySumNotConfirmed)
    );
}
