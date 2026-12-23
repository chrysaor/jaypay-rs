use std::sync::Arc;

use jaypay_common::{database::Database, flow::FlowEvents, http_client::Url, metrics::Metrics};
use money_service::adapter::web::reconciliation_routes;
use payment_service::Neighbours;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    JayPay, Payment, Postgres,
    money::{EMPTY, Money, settings},
    payment, request_id, serve, test_policy,
};

pub const REFUNDED: i64 = 2_000;
pub const PRICE: i64 = 10_000;
pub const FEE: i64 = 250;

pub struct Beside {
    pub service: Arc<Payment>,
    pub money: Database,
    pub ledger: Url,
}

pub struct Paid {
    pub merchant: String,
    pub credential: String,
    pub payment_id: i64,
}

impl Beside {
    pub async fn start() -> Self {
        let postgres = Postgres::start().await;
        let control = Arc::new(Money::beside(&postgres, EMPTY).await);
        let money = control.database.clone();
        let jaypay = JayPay::default();
        let others = jaypay.start_beside(axum::Router::new()).await;
        let settings = settings(others.clone());
        let metrics = Metrics::default();
        let books = Arc::new(
            money_service::money(
                money.clone(),
                &settings,
                FlowEvents::waiting().0,
                metrics.clone(),
                None,
            )
            .unwrap(),
        );
        let approvals = money_service::approvals(books.clone(), &settings, &metrics);
        let ledger = Url::parse(&format!(
            "http://{}",
            serve(
                money_service::router(books, approvals, &settings)
                    .merge(reconciliation_routes(control.reconciliations()))
            )
            .await
        ))
        .unwrap();
        let neighbours = Neighbours {
            membership: others.clone(),
            banking: others,
            money: ledger.clone(),
        };
        let service =
            Payment::start_among(postgres, test_policy(), jaypay, neighbours, Some(control)).await;
        Self {
            service: Arc::new(service),
            money,
            ledger,
        }
    }

    pub async fn ledger(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self
            .service
            .send(
                self.service
                    .client()
                    .post(format!(
                        "{}{path}",
                        self.ledger.as_str().trim_end_matches('/')
                    ))
                    .header("content-type", "application/json")
                    .body(body.to_string()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
        answer
    }

    pub async fn payer_with(&self, balance: i64) -> String {
        let payer = self.service.jaypay.member_with_balance(0);
        self.ledger(
            "/money/create-member-money",
            json!({ "membershipId": payer }),
        )
        .await;
        let credited = self
            .ledger(
                "/money/increase",
                json!({"requestId": request_id(), "targetMembershipId": payer, "amount": balance}),
            )
            .await;
        assert_eq!(credited["moneyChangingResultStatus"], 1, "{credited}");
        payer
    }

    pub async fn paid_to(&self, merchant: &str) -> i64 {
        let payer = self.payer_with(PRICE).await;
        let answer = self
            .service
            .pay(&payment(
                &request_id(),
                &payer,
                merchant,
                &PRICE.to_string(),
            ))
            .await;
        assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
        assert_eq!(answer["fee"], FEE, "{answer}");
        answer["paymentId"].as_i64().unwrap()
    }

    pub async fn refunded(&self, paid: &Paid) -> Value {
        let service = &self.service;
        let (status, answer) = service
            .send(
                service
                    .client()
                    .post(format!(
                        "{}/payments/{}/refunds",
                        service.service, paid.payment_id
                    ))
                    .header("content-type", "application/json")
                    .header("Idempotency-Key", Uuid::new_v4().to_string())
                    .bearer_auth(&paid.credential)
                    .body(json!({"amount": REFUNDED, "reason": "DUPLICATE"}).to_string()),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        answer
    }

    pub async fn paid(&self) -> Paid {
        let service = &self.service;
        let merchant = service
            .jaypay
            .merchant_with_account("KB", &format!("acct-{}", Uuid::new_v4().simple()));
        let payment_id = self.paid_to(&merchant).await;
        let (status, issued) = service
            .send(
                service.by_staff(
                    service
                        .client()
                        .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
                ),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        Paid {
            merchant,
            credential: issued["key"].as_str().unwrap().to_owned(),
            payment_id,
        }
    }
}
