use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode as Answered,
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{database::Database, flow::FlowEvents, http_client::Url, metrics::Metrics};
use money_service::{
    adapter::{
        payout_batch::{HandoverAnswer, HandoverAsked, hand_over, recorded_for},
        web::reconciliation_routes,
    },
    application::PayoutRequest,
};
use payment_service::{Neighbours, domain::debit_request_id, failpoints::PAYMENT_BEFORE_DEBIT};
use reqwest::StatusCode;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use super::{
    JayPay, Payment, Postgres,
    faults::{Faults, with_faults},
    money::{EMPTY, Money, settings},
    payment, request_id, serve, test_policy,
};

pub const REFUNDED: i64 = 2_000;
pub const PRICE: i64 = 10_000;
pub const FEE: i64 = 250;

#[derive(Clone)]
pub struct Terms {
    pub payer: String,
    pub merchant: String,
    pub price: i64,
    pub fee: i64,
}

pub struct Beside {
    pub service: Arc<Payment>,
    pub money: Database,
    books: Arc<money_service::Money>,
    pub ledger: Url,
    pub faults: Faults,
}

fn handovers_told_by(money: Database) -> Router {
    Router::new()
        .route("/ledger/payout-batches/handovers", post(handed_over))
        .route("/ledger/payout-batches/recorded/{paymentId}", get(recorded))
        .with_state(money)
}

async fn handed_over(State(money): State<Database>, Json(sent): Json<Value>) -> Response {
    let text = |field: &str| sent[field].as_str().unwrap().to_owned();
    let asked = HandoverAsked {
        run_id: text("runId").parse().unwrap(),
        payment_id: text("paymentId").parse().unwrap(),
        merchant_id: text("merchantId").parse().unwrap(),
        sent: sent["sent"].as_i64().unwrap(),
        attempts: sent["attempts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|attempt| attempt.as_str().unwrap().to_owned())
            .collect(),
        staff: text("staff"),
        reason_code: text("reasonCode"),
        reason: text("reason"),
        reference: sent["reference"].as_str().map(str::to_owned),
        service: "payment-service",
    };
    match hand_over(&money, &asked).await.unwrap() {
        HandoverAnswer::HandedOver { run_id, at } => Json(json!({
            "decision": "HANDED_OVER", "runId": run_id.to_string(),
            "handedOverAt": at.format(&Rfc3339).unwrap(),
        }))
        .into_response(),
        HandoverAnswer::Refused(why) => {
            Json(json!({"decision": "REFUSED", "reason": why.name()})).into_response()
        }
        HandoverAnswer::ControlNotRead => Answered::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn recorded(
    State(money): State<Database>,
    Path(payment): Path<i64>,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant: i64 = asked
        .iter()
        .find(|(name, _)| name == "merchantId")
        .unwrap()
        .1
        .parse()
        .unwrap();
    match recorded_for(&money, payment, merchant).await.unwrap() {
        Some(read) => Json(json!({
            "paymentId": payment.to_string(), "nothingRecorded": read.nothing,
            "singleGrantsClosed": read.single_grants_closed,
            "payoutsStopped": read.payouts_stopped,
        }))
        .into_response(),
        None => Answered::SERVICE_UNAVAILABLE.into_response(),
    }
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
            )
            .unwrap(),
        );
        let approvals = money_service::approvals(books.clone(), &settings, &metrics);
        let recording = books.clone();
        let faults = Faults::default();
        let ledger = Url::parse(&format!(
            "http://{}",
            serve(
                money_service::router(books, approvals, &settings)
                    .merge(reconciliation_routes(control.reconciliations()))
                    .merge(handovers_told_by(money.clone()))
                    .layer(from_fn_with_state(faults.clone(), with_faults))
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
            books: recording,
            ledger,
            faults,
        }
    }

    pub async fn records_for_a_batch(&self, merchant: &str, id: i64, fee: i64) -> &'static str {
        let request = PayoutRequest {
            payment_id: id.to_string(),
            debit_request_id: debit_request_id(id),
            merchant_id: merchant.to_owned(),
            amount: PRICE - fee,
            fee: Some(fee),
            offset: 0,
        };
        let answers = self
            .books
            .record_payouts_for_a_batch("payment-service", merchant, &[request])
            .await
            .unwrap();
        let [Ok(fact)] = &answers[..] else {
            panic!("{answers:?}");
        };
        fact.recorded.name()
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

    pub async fn asks(&self, path: &str, body: Value) -> Value {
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
                    .header("x-jaypay-service", "payment-service")
                    .header("x-jaypay-staff", "operator-kim")
                    .body(body.to_string()),
            )
            .await;
        assert!(status.is_success(), "{path}: {answer}");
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
            .merchant_with_account("KB", &format!("acct-{}", Uuid::new_v4().simple()))
            .await;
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

    pub async fn a_merchant(&self) -> String {
        self.service
            .merchant_with_account("KB", &format!("acct-{}", Uuid::new_v4().simple()))
            .await
    }

    pub async fn a_merchant_that_pays(&self, basis_points: i32) -> String {
        let merchant = self.a_merchant().await;
        sqlx::query(
            "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
             VALUES ($1, $2, 'ACTIVE') \
             ON CONFLICT (merchant_id) DO UPDATE SET fee_rate_basis_points = $2",
        )
        .bind(merchant.parse::<i64>().unwrap())
        .bind(basis_points)
        .execute(self.service.database.pool())
        .await
        .unwrap();
        merchant
    }

    pub async fn pays(&self, payer: &str, merchant: &str) -> (i64, Value) {
        let answer = self
            .service
            .pay(&payment(&request_id(), payer, merchant, &PRICE.to_string()))
            .await;
        (answer["paymentId"].as_i64().unwrap(), answer)
    }

    pub async fn dies_before_its_debit(&self, terms: &Terms) -> i64 {
        let failpoints = self.service.payments.failpoints();
        fail_parallel::cfg(failpoints.clone(), PAYMENT_BEFORE_DEBIT, "panic").unwrap();
        let asked = request_id();
        let died = self
            .service
            .client()
            .post(format!("{}/payment/request", self.service.service))
            .header("content-type", "application/json")
            .body(payment(
                &asked,
                &terms.payer,
                &terms.merchant,
                &terms.price.to_string(),
            ))
            .send()
            .await;
        assert!(died.is_err(), "the payment did not die before its debit");
        fail_parallel::remove(failpoints, PAYMENT_BEFORE_DEBIT);
        let (id, fee): (i64, i64) =
            sqlx::query_as("SELECT payment_id, fee FROM payment WHERE request_id = $1")
                .bind(&asked)
                .fetch_one(self.service.database.pool())
                .await
                .unwrap();
        assert_eq!(fee, terms.fee);
        id
    }

    pub async fn is_debited_as(&self, id: i64, terms: &Terms) {
        let answer = self
            .ledger(
                "/money/decrease",
                json!({
                    "requestId": debit_request_id(id), "targetMembershipId": terms.payer,
                    "amount": terms.price, "merchantId": terms.merchant, "fee": terms.fee,
                }),
            )
            .await;
        assert_eq!(answer["moneyChangingResultStatus"], 1, "{answer}");
    }

    pub async fn ends_as(&self, id: i64, status: &str) {
        sqlx::query(
            "UPDATE payment SET payment_status = $2, \
             approved_at = CASE WHEN $2 = 'PAID' THEN now() END WHERE payment_id = $1",
        )
        .bind(id)
        .bind(status)
        .execute(self.service.database.pool())
        .await
        .unwrap();
    }

    pub async fn paid_but_debited_as(&self, paid: &Terms, debited: &Terms) -> i64 {
        let id = self.dies_before_its_debit(paid).await;
        self.is_debited_as(id, debited).await;
        self.ends_as(id, "PAID").await;
        id
    }
}
