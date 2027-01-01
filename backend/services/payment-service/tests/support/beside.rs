use std::sync::Arc;

use axum::{
    Router,
    extract::Request,
    middleware::{Next, from_fn, from_fn_with_state},
};
use jaypay_common::{
    database::Database,
    flow::FlowEvents,
    http_client::Url,
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use money_service::adapter::web::reconciliation_routes;
use payment_service::{Neighbours, domain::debit_request_id, failpoints::PAYMENT_BEFORE_DEBIT};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    JayPay, Payment, Postgres,
    batches::tokyo,
    faults::{Faults, with_faults},
    money::{Money, settings},
    payment, request_id, serve, test_policy,
};

#[path = "../../../money-service/tests/support/as_0_22_0.rs"]
mod as_0_22_0;
#[path = "../../../money-service/tests/support/identity.rs"]
mod identity;

async fn called_by(routes: Router, service: &str) -> Router {
    let (verifier, headers) = identity::identity_for("money-service", service).await;
    let proof = headers[TOKEN_HEADER].clone();
    guard(
        routes,
        Guard::proven("money-service", &Metrics::default(), verifier),
    )
    .layer(from_fn(move |mut request: Request, next: Next| {
        request.headers_mut().insert(TOKEN_HEADER, proof.clone());
        next.run(request)
    }))
}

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

pub struct Paid {
    pub merchant: String,
    pub credential: String,
    pub payment_id: i64,
}

impl Beside {
    pub async fn start() -> Self {
        let postgres = Postgres::start().await;
        let control = Arc::new(Money::paying_batches_beside(&postgres).await);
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
        let batches =
            || money_service::adapter::web::batch_routes(money.clone(), recording.clone(), tokyo());
        let faults = Faults::default();
        let ledger = Url::parse(&format!(
            "http://{}",
            serve(
                money_service::router(books, approvals, &settings)
                    .merge(reconciliation_routes(control.reconciliations()))
                    .merge(called_by(batches(), "payment-service").await)
                    .layer(from_fn_with_state(faults.clone(), with_faults))
            )
            .await
        ))
        .unwrap();
        jaypay.sends_the_batches_of(super::url(
            serve(called_by(batches(), "banking-service").await).await,
        ));
        let neighbours = Neighbours {
            membership: others.clone(),
            banking: others,
            money: ledger.clone(),
        };
        let service = Payment::start_among(
            postgres,
            test_policy(),
            jaypay,
            neighbours,
            Some(control.clone()),
        )
        .await;
        control.pays_batches().await;
        Self {
            service: Arc::new(service),
            money,
            books: recording,
            ledger,
            faults,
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

    pub async fn paid_out_as_0_22_0_did(
        &self,
        payment_id: i64,
        merchant: &str,
        sent: i64,
        fee: i64,
    ) {
        let payment = payment_id.to_string();
        let answer = self
            .asks_as(
                None,
                "/ledger/payout-batches/payouts",
                json!({"merchantId": merchant, "payments": [{
                    "paymentId": payment, "debitRequestId": debit_request_id(payment_id),
                    "amount": sent, "fee": fee, "offset": 0,
                }]}),
            )
            .await;
        assert_eq!(answer["payments"][0]["recorded"], "NOW", "{answer}");
        as_0_22_0::not_listed_for_a_batch(self.money.pool(), &payment).await;
        as_0_22_0::confirmed_by_the_bank(&self.books, &payment).await;
    }

    pub async fn paid_twice_as_0_23_0_booked_it(
        &self,
        payment_id: &str,
        merchant_id: &str,
        transfer: &str,
        amount: i64,
    ) {
        as_0_22_0::paid_twice(
            &self.books,
            self.money.pool(),
            payment_id,
            merchant_id,
            transfer,
            amount,
        )
        .await;
    }

    pub async fn asks(&self, path: &str, body: Value) -> Value {
        self.asks_as(Some("operator-kim"), path, body).await
    }

    async fn asks_as(&self, staff: Option<&str>, path: &str, body: Value) -> Value {
        let named_by_no_gateway = reqwest::Client::new();
        let client = match staff {
            Some(_) => self.service.client(),
            None => &named_by_no_gateway,
        };
        let asked = client
            .post(format!(
                "{}{path}",
                self.ledger.as_str().trim_end_matches('/')
            ))
            .header("content-type", "application/json")
            .header("x-jaypay-service", "payment-service")
            .body(body.to_string());
        let asked = match staff {
            Some(staff) => asked.header("x-jaypay-staff", staff),
            None => asked,
        };
        let (status, answer) = self.service.send(asked).await;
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
