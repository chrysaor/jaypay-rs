use axum::http::{HeaderMap, StatusCode};
use jaypay_common::{
    database::Database,
    metrics::Metrics,
    service_identity::{Guard, guard},
};
use serde_json::{Value, json};

use super::{Money, as_0_22_0, business_zone, identity::identity_for, serve};

pub const RECORDING: &str = "/ledger/payout-batches/payouts";

pub struct Proven {
    pub address: String,
    pub headers: HeaderMap,
}

impl Proven {
    pub async fn of(money: &Money, service: &str) -> Self {
        Self::of_an_instance_on(money, service, money.database.clone()).await
    }

    pub async fn of_an_instance_on(money: &Money, service: &str, database: Database) -> Self {
        let (verifier, headers) = identity_for("money-service", service).await;
        let direct = Guard::proven("money-service", &Metrics::default(), verifier);
        let routes = money_service::adapter::web::batch_routes(
            database,
            money.ledger.clone(),
            business_zone(),
        );
        let address = serve(guard(routes, direct)).await;
        Self {
            address: format!("http://{address}"),
            headers,
        }
    }
}

fn alone_in_a_request(payout: &Value) -> Value {
    let mut payment = payout.clone();
    let merchant = payment
        .as_object_mut()
        .and_then(|fields| fields.remove("merchantId"))
        .unwrap_or(Value::Null);
    json!({"merchantId": merchant, "payments": [payment]})
}

pub fn assert_payout_refused(refused: &Value, asked: &Value, error: &str, message: &str) {
    assert_eq!(
        refused,
        &json!({ "paymentId": asked["paymentId"], "error": error, "message": message })
    );
}

pub fn answer_of_the_one(status: StatusCode, mut answer: Value) -> (StatusCode, Value) {
    if status != StatusCode::OK {
        return (status, answer);
    }
    let payment = answer["payments"][0].take();
    if payment.get("error").is_some() {
        (StatusCode::CONFLICT, payment)
    } else {
        (StatusCode::OK, payment)
    }
}

impl Money {
    pub async fn payment_service(&self) -> &Proven {
        self.payment_service
            .get_or_init(|| Proven::of(self, "payment-service"))
            .await
    }

    pub async fn payout_request(&self, payout: &Value) -> reqwest::RequestBuilder {
        let caller = self.payment_service().await;
        self.client()
            .post(format!("{}{RECORDING}", caller.address))
            .headers(caller.headers.clone())
            .json(&alone_in_a_request(payout))
    }

    pub async fn record_payout(&self, payout: &Value) -> (StatusCode, Value) {
        let (status, answer) = self.send(self.payout_request(payout).await).await;
        answer_of_the_one(status, answer)
    }

    pub async fn record_payout_once(&self, payout: &Value) -> (StatusCode, Value) {
        let (status, answer) = self.send_once(self.payout_request(payout).await).await;
        answer_of_the_one(status, answer)
    }

    pub async fn payout_recorded(&self, payout: &Value) -> Value {
        let (status, answer) = self.record_payout(payout).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    pub async fn payout_recorded_as_0_22_0_did(&self, payout: &Value) -> Value {
        let recorded = self.payout_recorded(payout).await;
        let payment_id = payout["paymentId"].as_str().unwrap();
        as_0_22_0::not_listed_for_a_batch(self.owner.pool(), payment_id).await;
        recorded
    }

    pub async fn payout_confirmed_as_0_22_0_did(&self, payment_id: &str) {
        as_0_22_0::confirmed_by_the_bank(&self.ledger, payment_id).await;
    }

    pub async fn paid_twice_as_0_23_0_booked_it(
        &self,
        payment_id: &str,
        merchant_id: &str,
        transfer: &str,
        amount: i64,
    ) {
        as_0_22_0::paid_twice(
            &self.ledger,
            self.owner.pool(),
            payment_id,
            merchant_id,
            transfer,
            amount,
        )
        .await;
    }
}
