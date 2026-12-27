use super::{
    BEFORE_RESERVATION, BUDGET_LOCK, Money, Outcome, PRICE, PayoutObligation, approve_limit,
    attempt, bound, control, enforcing, identity, limits, new_member, offset_payout, overlap,
    posted, record, recorded_usage, register, stop_every_payout, terms_of,
};
use crate::lift_the_stop;
use crate::support::{serve, url};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::StatusCode,
    middleware::{Next, from_fn},
    response::IntoResponse,
};
use banking_service::adapter::{
    dispatch_grant::{Client, Decision, Fence},
    payout_attempt::Attempt,
};
use jaypay_common::{
    database::Database,
    http_client::REQUEST_TIMEOUT,
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use money_service::payout_routes;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::{
    sync::{Barrier, mpsc},
    time::timeout,
};

#[derive(Clone)]
enum Proxy {
    Deliver,
    Lose,
    Contradict,
    StageFirstRequest(Arc<Barrier>),
    DelayReply(Arc<Barrier>),
    Observe(mpsc::UnboundedSender<serde_json::Value>),
}

async fn meet(gate: &Barrier) {
    timeout(REQUEST_TIMEOUT, gate.wait()).await.unwrap();
}

struct PreparedPayout {
    money: Money,
    bank: Database,
    payout: PayoutObligation,
    account: i64,
    key: String,
    fence: Fence,
}

impl PreparedPayout {
    async fn new() -> Self {
        let money = enforcing().await;
        let bank = money.postgres.banking_database().await;
        let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
        let account = register(&bank, &payout.merchant_id).await;
        let seen = control(&money).await;
        let fence = Fence {
            incarnation: seen.incarnation,
            revision: seen.revision,
            obligation_revision: payout.control_revision.unwrap(),
        };
        Self {
            money,
            bank,
            payout,
            account,
            key: new_member(),
            fence,
        }
    }

    fn attempt(&self) -> Attempt<'_> {
        attempt(&self.payout, self.account, &self.key)
    }

    fn granted(&self) -> Decision {
        Decision::Granted {
            reservation_revision: self.fence.revision,
        }
    }

    async fn client(&self, lose_success: bool) -> (Client, Arc<AtomicUsize>) {
        self.proxy(if lose_success {
            Proxy::Lose
        } else {
            Proxy::Deliver
        })
        .await
    }

    async fn proxy(&self, reply: Proxy) -> (Client, Arc<AtomicUsize>) {
        let (address, calls) = self.ledger_peer(reply).await;
        let client = Client::new(
            self.money.postgres.banking_database().await,
            Metrics::default(),
            url(address),
            crate::support::business_zone(),
        )
        .unwrap();
        (client, calls)
    }

    async fn ledger_peer(&self, reply: Proxy) -> (std::net::SocketAddr, Arc<AtomicUsize>) {
        let (verifier, headers) = identity().await;
        let direct = Guard::proven("money-service", &Metrics::default(), verifier);
        let routes = guard(
            payout_routes(self.money.postgres.database().await, true),
            direct,
        );
        let credential = headers[TOKEN_HEADER].clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let bank = self.bank.clone();
        let key = self.key.clone();
        let proxy = from_fn(move |mut request: Request, next: Next| {
            let reply = reply.clone();
            let credential = credential.clone();
            let bank = bank.clone();
            let key = key.clone();
            let first = counter.fetch_add(1, Ordering::SeqCst) == 0;
            async move {
                request.headers_mut().insert(TOKEN_HEADER, credential);
                if first && let Proxy::StageFirstRequest(gate) = &reply {
                    meet(gate).await;
                    meet(gate).await;
                }
                let response = next.run(request).await;
                if response.status() != StatusCode::OK {
                    return response;
                }
                match reply {
                    Proxy::Deliver | Proxy::StageFirstRequest(_) => {}
                    Proxy::Lose => return StatusCode::BAD_GATEWAY.into_response(),
                    Proxy::Contradict => {
                        sqlx::query("INSERT INTO bank_evidence (attempt_key, answer) VALUES ($1,'LANDED'), ($1,'CANCELLED')")
                            .bind(&key).execute(bank.pool()).await.unwrap();
                    }
                    Proxy::Observe(sender) => {
                        let (parts, body) = response.into_parts();
                        let bytes = to_bytes(body, 4096).await.unwrap();
                        sender
                            .send(serde_json::from_slice(&bytes).unwrap())
                            .unwrap();
                        return axum::response::Response::from_parts(parts, Body::from(bytes));
                    }
                    Proxy::DelayReply(gate) => {
                        meet(&gate).await;
                        meet(&gate).await;
                    }
                }
                response
            }
        });
        let address = serve(routes.layer(proxy)).await;
        (address, calls)
    }

    async fn asked_of(
        &self,
        ledger: std::net::SocketAddr,
        seen: super::super::Control,
    ) -> (StatusCode, serde_json::Value) {
        let request = self.attempt();
        let call = uuid::Uuid::new_v4().to_string();
        let response = reqwest::Client::new()
            .post(format!("http://{ledger}/ledger/payouts/dispatch-grants"))
            .json(&serde_json::json!({
                "paymentId": request.payment_id.to_string(),
                "merchantId": request.merchant_id.to_string(),
                "accountId": request.account_id.to_string(),
                "amount": request.amount,
                "currency": request.currency,
                "attemptKey": request.attempt_key,
                "controlIncarnation": seen.incarnation.to_string(),
                "controlRevision": seen.revision,
                "obligationRevision": self.fence.obligation_revision,
                "callId": call,
            }))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        if status == StatusCode::OK {
            assert_eq!(body["callId"], call);
            assert_eq!(body["attemptKey"], self.key);
        }
        (status, body)
    }

    async fn check(&self, usage: (i64, i64)) {
        assert_eq!(recorded_usage(&self.money).await, usage);
        self.check_bank(1).await;
    }

    async fn check_bank(&self, attempts: i64) {
        let evidence: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM payout_attempt), (SELECT count(*) FROM bank_transfer),
                    (SELECT count(*) FROM pretend_bank_received_transfer)",
        )
        .fetch_one(self.bank.pool())
        .await
        .unwrap();
        assert_eq!(evidence, (attempts, 0, 0));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn distinct_attempts_share_one_merchant_budget_across_dispatch_instances() {
    let case = PreparedPayout::new().await;
    let merchant = &case.payout.merchant_id;
    let other = bound(&case.money, posted(&case.money, merchant).await).await;
    approve_limit(&case.money, None, 2).await;
    approve_limit(&case.money, Some(merchant), 1).await;
    race_for_budget(&case, &other, case.account).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn distinct_merchants_share_the_last_won_of_the_round_across_dispatch_instances() {
    let case = PreparedPayout::new().await;
    let other = bound(&case.money, posted(&case.money, &new_member()).await).await;
    let account = register(&case.bank, &other.merchant_id).await;
    approve_limit(&case.money, None, 2).await;
    for merchant in [&case.payout.merchant_id, &other.merchant_id] {
        approve_limit(&case.money, Some(merchant), 2).await;
    }
    sqlx::query("UPDATE payout_budget_limit SET round_amount = $1 WHERE currency = 'KRW' AND merchant_id IS NULL")
        .bind(PRICE / 2 + PRICE - 1)
        .execute(case.money.owner.pool())
        .await
        .unwrap();
    race_for_budget(&case, &other, account).await;
}

async fn race_for_budget(case: &PreparedPayout, other: &PayoutObligation, account: i64) {
    let key = new_member();
    let request = case.attempt();
    let competing = attempt(other, account, &key);
    let fence = Fence {
        obligation_revision: other.control_revision.unwrap(),
        ..case.fence
    };
    let (first, calls) = case.client(false).await;
    let gate = Arc::new(Barrier::new(2));
    let (peer, retries) = case.proxy(Proxy::StageFirstRequest(gate.clone())).await;
    let competing_terms = terms_of(&competing);
    let staged = peer.prepare(&competing_terms, fence);
    tokio::pin!(staged);
    tokio::select! {
        result = &mut staged => panic!("request bypassed the gate: {result:?}"),
        _ = meet(&gate) => {}
    }
    let (winner, late) = overlap(
        &case.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        first.prepare(&terms_of(&request), case.fence),
        async {
            meet(&gate).await;
            staged.await
        },
    )
    .await;
    assert_eq!(winner.unwrap(), case.granted());
    assert_eq!(late.unwrap(), Decision::Refused);
    assert_eq!(
        peer.prepare(&terms_of(&request), case.fence).await.unwrap(),
        case.granted()
    );
    assert_eq!(
        first.prepare(&terms_of(&competing), fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(retries.load(Ordering::SeqCst), 2);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    let reserved: String = sqlx::query_scalar("SELECT attempt_key FROM payout_reservation")
        .fetch_one(case.money.database.pool())
        .await
        .unwrap();
    assert_eq!(reserved, case.key);
    case.check_bank(2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_held_past_a_stop_reaches_the_original_caller_and_is_refused_to_every_later_one() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let gate = Arc::new(Barrier::new(2));
    let (first, calls) = case.proxy(Proxy::DelayReply(gate.clone())).await;
    let (sender, mut observed) = mpsc::unbounded_channel();
    let (peer, retries) = case.proxy(Proxy::Observe(sender)).await;
    let terms = terms_of(&request);
    let original = first.prepare(&terms, case.fence);
    tokio::pin!(original);
    tokio::select! {
        result = &mut original => panic!("reply bypassed the gate: {result:?}"),
        _ = meet(&gate) => {}
    }
    case.check((1, PRICE / 2)).await;
    stop_every_payout(&case.money).await;
    assert_eq!(
        peer.prepare(&terms_of(&request), case.fence).await.unwrap(),
        Decision::Refused
    );
    case.check((1, PRICE / 2)).await;
    meet(&gate).await;
    assert_eq!(original.await.unwrap(), case.granted());
    let stopped = Fence {
        revision: control(&case.money).await.revision,
        ..case.fence
    };
    for seen in [case.fence, stopped] {
        assert_eq!(
            peer.prepare(&terms_of(&request), seen).await.unwrap(),
            Decision::Refused
        );
    }
    assert!(observed.try_recv().is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(retries.load(Ordering::SeqCst), 3);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_posting_keeps_the_entry_and_refuses_every_request_to_dispatch() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (first, calls) = case.client(false).await;
    let (peer, retries) = case.client(false).await;
    stop_every_payout(&case.money).await;
    assert_eq!(
        first
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::Refused
    );
    assert_eq!(
        peer.prepare(&terms_of(&request), case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    assert_eq!(
        case.money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                &case.payout.entry_key,
            )
            .await,
        1
    );
    case.check((0, 0)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_preparation_asks_the_ledger_and_the_net_amount_is_charged_once() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (client, calls) = case.client(false).await;
    for _ in 0..3 {
        assert_eq!(
            client
                .prepare(&terms_of(&request), case.fence)
                .await
                .unwrap(),
            case.granted()
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_grant_reply_is_refused_a_second_permission_under_a_stop() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (first, calls) = case.client(true).await;
    assert_eq!(
        first
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
    drop(first);
    stop_every_payout(&case.money).await;
    let (replacement, retries) = case.client(false).await;
    assert_eq!(
        replacement
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::Refused
    );
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_refusal_two_instances_are_granted_one_reservation() {
    let case = PreparedPayout::new().await;
    let request = case.attempt();
    let (first, calls) = case.client(false).await;
    assert_eq!(
        first
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::Refused
    );
    case.check((0, 0)).await;
    limits(&case.money, &case.payout).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (peer, retries) = case.client(false).await;
    let (winner, late) = overlap(
        &case.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        first.prepare(&terms_of(&request), case.fence),
        peer.prepare(&terms_of(&request), case.fence),
    )
    .await;
    assert_eq!(winner.unwrap(), case.granted());
    assert_eq!(late.unwrap(), case.granted());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_is_granted_under_the_control_it_carries_and_refused_under_an_older_one() {
    let case = PreparedPayout::new().await;
    let request = case.attempt();
    let (first, _) = case.client(false).await;
    assert_eq!(
        first
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::Refused
    );
    sqlx::query("UPDATE payout_control SET revision = revision + 1, changed_at = now()")
        .execute(case.money.owner.pool())
        .await
        .unwrap();
    limits(&case.money, &case.payout).await;
    let (peer, calls) = case.client(false).await;
    let changed = Fence {
        revision: control(&case.money).await.revision,
        ..case.fence
    };
    assert_eq!(
        peer.prepare(&terms_of(&request), case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((0, 0)).await;
    for _ in 0..2 {
        assert_eq!(
            peer.prepare(&terms_of(&request), changed).await.unwrap(),
            Decision::Granted {
                reservation_revision: changed.revision
            }
        );
    }
    assert_eq!(
        peer.prepare(&terms_of(&request), case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_ne!(changed.revision, case.fence.revision);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_recorded_without_a_control_is_never_asked_about() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (worker, calls) = case.client(false).await;
    assert_eq!(
        record(&case.bank, &request).await.unwrap(),
        Outcome::Recorded
    );
    assert_eq!(
        worker
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    case.check((0, 0)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_never_asks_the_ledger_after_conflicting_observations() {
    let case = PreparedPayout::new().await;
    let request = case.attempt();
    let (first, _) = case.client(false).await;
    assert_eq!(
        first
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::Refused
    );
    let landed = super::BankLookup::Received {
        decision: super::BankDecision::Accepted,
        money_moved: true,
    };
    for answer in [landed, super::BankLookup::Cancelled] {
        assert!(
            super::observe(&case.bank, &request, Some(&answer))
                .await
                .unwrap()
        );
    }
    limits(&case.money, &case.payout).await;
    let (peer, calls) = case.client(false).await;
    assert_eq!(
        peer.prepare(&terms_of(&request), case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    case.check((0, 0)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn conflicting_observations_before_the_grant_reply_keep_the_reservation_for_inquiry() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (client, calls) = case.proxy(Proxy::Contradict).await;
    assert_eq!(
        client
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_bank_evidence_read_before_dispatch_is_reported_without_contacting_the_ledger() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (client, calls) = case.client(false).await;
    sqlx::query("ALTER TABLE bank_evidence RENAME TO unavailable_bank_evidence")
        .execute(case.bank.pool())
        .await
        .unwrap();
    let error = client
        .prepare(&terms_of(&case.attempt()), case.fence)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().code().as_deref(),
        Some("42P01")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    case.check((0, 0)).await;
}

const PREPARE: &str = "/banking/payouts/prepare";

#[test]
fn prepare_route_accepts_only_payment_service() {
    let allowed = jaypay_common::service_identity::callers()
        .get("banking-service")
        .and_then(|routes| routes.get(&format!("POST {PREPARE}")));
    assert_eq!(
        allowed.map(Vec::as_slice),
        Some(["payment-service".to_string()].as_slice())
    );
}

fn banking_routes(case: &PreparedPayout, client: Option<Client>) -> axum::Router {
    banking_service::banking_routes(
        Arc::new(
            banking_service::banking(
                case.bank.clone(),
                crate::support::NOWHERE.parse().unwrap(),
                banking_service::adapter::bank::PretendBank::new(
                    case.bank.clone(),
                    crate::support::business_zone(),
                ),
                Metrics::default(),
                REQUEST_TIMEOUT,
            )
            .unwrap(),
        ),
        client,
    )
}

async fn preparation(
    case: &PreparedPayout,
    reply: Proxy,
) -> (reqwest::RequestBuilder, serde_json::Value, Arc<AtomicUsize>) {
    let (prepare, _, body, calls) = payment_requests(case, reply, false).await;
    (prepare, body, calls)
}

async fn payment_requests(
    case: &PreparedPayout,
    reply: Proxy,
    simulate: bool,
) -> (
    reqwest::RequestBuilder,
    reqwest::RequestBuilder,
    serde_json::Value,
    Arc<AtomicUsize>,
) {
    let (client, calls) = case.proxy(reply).await;
    let client = if simulate {
        client.with_simulated_payouts()
    } else {
        client
    };
    let (verifier, headers) =
        super::super::grant_identity::identity_for("banking-service", "payment-service").await;
    let proof = Guard::proven("banking-service", &Metrics::default(), verifier);
    let routes = banking_routes(case, Some(client));
    let address = serve(guard(routes, proof)).await;
    let inquire = reqwest::Client::new()
        .post(format!("http://{address}/banking/payouts/inquire"))
        .headers(headers.clone());
    let request = reqwest::Client::new()
        .post(format!("http://{address}{PREPARE}"))
        .headers(headers);
    let body = serde_json::json!({
        "paymentId":case.payout.payment_id,"merchantId":case.payout.merchant_id,
        "amount":case.attempt().amount,"currency":"KRW",
        "attemptKey":format!("settlement-{}",case.payout.payment_id),
        "controlIncarnation":case.fence.incarnation.to_string(),"controlRevision":case.fence.revision,
        "obligationRevision":case.fence.obligation_revision
    });
    (request, inquire, body, calls)
}

async fn prepare_status(request: &reqwest::RequestBuilder, body: &serde_json::Value) -> StatusCode {
    let reply = request
        .try_clone()
        .unwrap()
        .json(body)
        .send()
        .await
        .unwrap();
    let status = reply.status();
    if status == StatusCode::ACCEPTED {
        assert!(reply.bytes().await.unwrap().is_empty());
    }
    status
}

#[tokio::test(flavor = "multi_thread")]
async fn prepare_route_never_forwards_a_grant_even_after_a_late_reply_or_restart() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let gate = Arc::new(Barrier::new(2));
    let (request, body, calls) = preparation(&case, Proxy::DelayReply(gate.clone())).await;
    let (peer, _, retries) = preparation(&case, Proxy::Deliver).await;
    let original = prepare_status(&request, &body);
    tokio::pin!(original);
    tokio::select! {
        status = &mut original => panic!("reply bypassed the gate: {status}"),
        _ = meet(&gate) => {}
    }
    case.check((1, PRICE / 2)).await;
    stop_every_payout(&case.money).await;
    assert_eq!(prepare_status(&peer, &body).await, StatusCode::CONFLICT);
    meet(&gate).await;
    assert_eq!(original.await, StatusCode::ACCEPTED);
    let mut changed = body.clone();
    changed["amount"] = PRICE.into();
    assert_eq!(prepare_status(&peer, &changed).await, StatusCode::CONFLICT);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn prepare_route_rejects_bad_terms_and_asks_again_after_a_lost_grant() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (request, body, calls) = preparation(&case, Proxy::Lose).await;
    for (field, value) in [
        ("paymentId", "01".into()),
        ("merchantId", "0".into()),
        ("accountId", "-1".into()),
        ("currency", "USD".into()),
        (
            "attemptKey",
            format!("remittance-{}-transfer", case.payout.payment_id).into(),
        ),
        (
            "attemptKey",
            format!("settlement-{}-2", case.payout.payment_id).into(),
        ),
        ("amount", 0.into()),
        ("amount", (banking_service::AMOUNT_MAX + 1).into()),
        ("controlRevision", 0.into()),
        ("obligationRevision", 0.into()),
        ("controlIncarnation", uuid::Uuid::nil().to_string().into()),
        ("callId", new_member().into()),
    ] {
        let mut invalid = body.clone();
        invalid[field] = value;
        assert_eq!(
            prepare_status(&request, &invalid).await,
            StatusCode::BAD_REQUEST
        );
    }
    case.check_bank(0).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn prepare_route_and_grants_stay_closed_when_disabled_or_only_declared() {
    let case = PreparedPayout::new().await;
    let (client, calls) = case.client(false).await;
    let http = reqwest::Client::new();
    for (routes, path, caller, status) in [
        (
            banking_routes(&case, None),
            PREPARE,
            "payment-service",
            StatusCode::NOT_FOUND,
        ),
        (
            payout_routes(case.money.database.clone(), false),
            "/ledger/payouts/dispatch-grants",
            "banking-service",
            StatusCode::NOT_FOUND,
        ),
        (
            banking_routes(&case, Some(client)),
            PREPARE,
            "payment-service",
            StatusCode::FORBIDDEN,
        ),
        (
            payout_routes(case.money.database.clone(), true),
            "/ledger/payouts/dispatch-grants",
            "banking-service",
            StatusCode::FORBIDDEN,
        ),
        (
            payout_routes(case.money.database.clone(), false),
            "/ledger/payouts/movements",
            "banking-service",
            StatusCode::FORBIDDEN,
        ),
    ] {
        let address = serve(routes).await;
        let response = http
            .post(format!("http://{address}{path}"))
            .header("x-jaypay-service", caller)
            .header("x-jaypay-service-proof", "PROVEN")
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    case.check_bank(0).await;
    assert_eq!(recorded_usage(&case.money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn prepare_route_keeps_an_attempt_under_a_stop_and_is_refused_each_time_it_asks() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (request, body, calls) = preparation(&case, Proxy::Deliver).await;
    stop_every_payout(&case.money).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    case.check((0, 0)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn simulated_route_a_grant_held_past_a_stop_books_the_original_destination_once() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let gate = Arc::new(Barrier::new(2));
    let (first, _, body, calls) =
        payment_requests(&case, Proxy::DelayReply(gate.clone()), true).await;
    let (peer, inquiry, _, retries) = payment_requests(&case, Proxy::Deliver, true).await;
    let original = prepare_status(&first, &body);
    tokio::pin!(original);
    tokio::select! {
        status = &mut original => panic!("reply bypassed the gate: {status}"),
        _ = meet(&gate) => {}
    }
    case.check((1, PRICE / 2)).await;
    stop_every_payout(&case.money).await;
    let changed = register(&case.bank, &case.payout.merchant_id).await;
    assert_ne!(changed, case.account);
    assert_eq!(prepare_status(&peer, &body).await, StatusCode::CONFLICT);
    case.check((1, PRICE / 2)).await;
    meet(&gate).await;
    assert_eq!(original.await, StatusCode::ACCEPTED);
    let movement: (i64, i64) = sqlx::query_as(
        "SELECT count(*), coalesce(sum(r.amount), 0)::bigint FROM pretend_bank_received_transfer r
         JOIN payout_attempt a ON a.attempt_key = r.request_id
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
         WHERE r.money_moved AND r.to_account = b.bank_account_number AND a.account_id = $1",
    )
    .bind(case.account)
    .fetch_one(case.bank.pool())
    .await
    .unwrap();
    assert_eq!(movement, (1, PRICE / 2));
    let query = serde_json::json!({"attemptKey":body["attemptKey"]});
    assert_eq!(prepare_status(&inquiry, &query).await, StatusCode::ACCEPTED);
    assert_eq!(prepare_status(&peer, &body).await, StatusCode::ACCEPTED);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    let counts: (i64,i64,i64,i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM pretend_bank_received_transfer), (SELECT count(*) FROM bank_transfer),
                (SELECT count(*) FROM payout_movement_delivery), (SELECT count(*) FROM bank_evidence WHERE answer = 'LANDED')"
    ).fetch_one(case.bank.pool()).await.unwrap();
    assert_eq!((counts.0, counts.1, counts.2), (1, 0, 1));
    assert_eq!(counts.3, 3);
    let (peer, deliveries) = case.ledger_peer(Proxy::Deliver).await;
    let worker = banking_service::adapter::movement_delivery::Delivery::new(
        case.bank.clone(),
        Metrics::default(),
        url(peer),
        crate::support::business_zone(),
    )
    .unwrap()
    .with_simulated_returns(true);
    assert!(worker.deliver_once().await.unwrap());
    sqlx::query(
        "WITH receipt AS (
        INSERT INTO pretend_bank_received_transfer
          (request_id, bank_decision, money_moved, amount, from_account, to_account)
        SELECT 'return-original', 'ACCEPTED', true, amount, to_account, from_account
        FROM pretend_bank_received_transfer RETURNING transaction_number
    ) INSERT INTO pretend_bank_return (original_number, return_number)
      SELECT o.transaction_number, receipt.transaction_number
      FROM pretend_bank_received_transfer o, receipt",
    )
    .execute(case.bank.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE payout_movement_delivery SET due_at=statement_timestamp()")
        .execute(case.bank.pool())
        .await
        .unwrap();
    assert!(worker.deliver_once().await.unwrap());
    assert_eq!(deliveries.load(Ordering::SeqCst), 2);
    let receipts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_reservation), (SELECT count(*) FROM payout_movement),
                (SELECT count(*) FROM payout_return)",
    )
    .fetch_one(case.money.database.pool())
    .await
    .unwrap();
    assert_eq!(receipts, (1, 1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn simulated_route_a_lost_grant_is_sent_once_by_a_later_request_after_an_inquiry() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (first, _, body, calls) = payment_requests(&case, Proxy::Lose, true).await;
    let (peer, inquiry, _, retries) = payment_requests(&case, Proxy::Deliver, true).await;
    let query = serde_json::json!({"attemptKey":body["attemptKey"]});
    assert_eq!(
        prepare_status(&inquiry, &query).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(prepare_status(&first, &body).await, StatusCode::ACCEPTED);
    assert_eq!(prepare_status(&inquiry, &query).await, StatusCode::ACCEPTED);
    case.check((1, PRICE / 2)).await;
    for _ in 0..2 {
        assert_eq!(prepare_status(&peer, &body).await, StatusCode::ACCEPTED);
    }
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    let sent: (i64, i64, Vec<String>) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM pretend_bank_received_transfer WHERE money_moved),
                (SELECT count(*) FROM payout_movement_delivery),
                (SELECT array_agg(answer ORDER BY evidence_id) FROM bank_evidence)",
    )
    .fetch_one(case.bank.pool())
    .await
    .unwrap();
    assert_eq!(
        sent,
        (
            1,
            1,
            ["NEVER_RECEIVED", "LANDED", "LANDED"]
                .map(String::from)
                .to_vec()
        )
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_with_any_changed_term_is_refused_before_the_ledger_is_asked() {
    let case = PreparedPayout::new().await;
    let request = case.attempt();
    let (client, calls) = case.client(false).await;
    assert_eq!(
        client
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    limits(&case.money, &case.payout).await;
    let replacement = register(&case.bank, &case.payout.merchant_id).await;
    assert_ne!(replacement, case.account);
    let other_key = new_member();
    for changed in [
        attempt(&case.payout, case.account, &other_key),
        Attempt {
            amount: PRICE,
            ..case.attempt()
        },
        Attempt {
            merchant_id: request.merchant_id + 1,
            ..case.attempt()
        },
        Attempt {
            payment_id: request.payment_id + 1,
            ..case.attempt()
        },
        Attempt {
            currency: "USD",
            ..case.attempt()
        },
    ] {
        assert_eq!(
            client
                .prepare(&terms_of(&changed), case.fence)
                .await
                .unwrap(),
            Decision::Refused
        );
    }
    for changed in [
        Fence {
            incarnation: uuid::Uuid::new_v4(),
            ..case.fence
        },
        Fence {
            revision: case.fence.revision + 1,
            obligation_revision: case.fence.obligation_revision + 1,
            ..case.fence
        },
    ] {
        assert_eq!(
            client.prepare(&terms_of(&request), changed).await.unwrap(),
            Decision::Refused
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((0, 0)).await;
    assert_eq!(
        client
            .prepare(&terms_of(&request), case.fence)
            .await
            .unwrap(),
        case.granted()
    );
    let bindings: Vec<(i64, String, i64)> =
        sqlx::query_as("SELECT account_id, attempt_key, sent FROM payout_reservation")
            .fetch_all(case.money.database.pool())
            .await
            .unwrap();
    assert_eq!(bindings, [(case.account, case.key.clone(), PRICE / 2)]);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_answer_to_every_grant_carries_the_revision_of_the_one_reservation() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (ledger, _) = case.ledger_peer(Proxy::Deliver).await;
    let seen = control(&case.money).await;
    let granted = serde_json::json!("GRANTED_NOW");
    for _ in 0..2 {
        let (status, answer) = case.asked_of(ledger, seen).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["decision"], granted, "{answer}");
        assert_eq!(answer["controlRevision"], seen.revision, "{answer}");
    }
    let stop = stop_every_payout(&case.money).await;
    let stopped = control(&case.money).await;
    for observed in [seen, stopped] {
        assert_eq!(
            case.asked_of(ledger, observed).await.0,
            StatusCode::CONFLICT
        );
    }
    lift_the_stop(&case.money, &stop).await;
    let lifted = control(&case.money).await;
    assert_eq!(case.asked_of(ledger, seen).await.0, StatusCode::CONFLICT);
    let (status, answer) = case.asked_of(ledger, lifted).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["decision"], granted, "{answer}");
    assert_eq!(answer["controlRevision"], seen.revision, "{answer}");
    assert_ne!(lifted.revision, seen.revision);
    let reserved: Vec<i64> = sqlx::query_scalar("SELECT control_revision FROM payout_reservation")
        .fetch_all(case.money.database.pool())
        .await
        .unwrap();
    assert_eq!(reserved, [seen.revision]);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
}

#[path = "dispatch/asked_again.rs"]
mod asked_again;
