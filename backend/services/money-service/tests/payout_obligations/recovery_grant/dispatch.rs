use super::super::grant_caller::{Caller, Decision, Fence};
use super::{
    BEFORE_RESERVATION, BUDGET_LOCK, Money, PRICE, PayoutObligation, Prepared, approve_limit,
    attempt, bound, control, enforcing, identity, limits, new_member, offset_payout, overlap,
    posted, recorded_usage, register, stop_every_payout,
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

    fn attempt(&self) -> Prepared<'_> {
        attempt(&self.payout, self.account, &self.key)
    }

    fn granted(&self) -> Decision {
        Decision::Granted {
            reservation_revision: self.fence.revision,
        }
    }

    async fn client(&self, lose_success: bool) -> (Caller, Arc<AtomicUsize>) {
        self.proxy(if lose_success {
            Proxy::Lose
        } else {
            Proxy::Deliver
        })
        .await
    }

    async fn proxy(&self, reply: Proxy) -> (Caller, Arc<AtomicUsize>) {
        let (address, calls) = self.ledger_peer(reply).await;
        let client = Caller::new(&url(address));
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
        let proxy = from_fn(move |mut request: Request, next: Next| {
            let reply = reply.clone();
            let credential = credential.clone();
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
    let staged = peer.ask(&competing, fence);
    tokio::pin!(staged);
    tokio::select! {
        result = &mut staged => panic!("request bypassed the gate: {result:?}"),
        _ = meet(&gate) => {}
    }
    let (winner, late) = overlap(
        &case.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        first.ask(&request, case.fence),
        async {
            meet(&gate).await;
            staged.await
        },
    )
    .await;
    assert_eq!(winner.unwrap(), case.granted());
    assert_eq!(late.unwrap(), Decision::Refused);
    assert_eq!(
        peer.ask(&request, case.fence).await.unwrap(),
        case.granted()
    );
    assert_eq!(
        first.ask(&competing, fence).await.unwrap(),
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
    let original = first.ask(&request, case.fence);
    tokio::pin!(original);
    tokio::select! {
        result = &mut original => panic!("reply bypassed the gate: {result:?}"),
        _ = meet(&gate) => {}
    }
    case.check((1, PRICE / 2)).await;
    stop_every_payout(&case.money).await;
    assert_eq!(
        peer.ask(&request, case.fence).await.unwrap(),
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
        assert_eq!(peer.ask(&request, seen).await.unwrap(), Decision::Refused);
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
        first.ask(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(
        peer.ask(&request, case.fence).await.unwrap(),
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
            client.ask(&request, case.fence).await.unwrap(),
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
        first.ask(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
    drop(first);
    stop_every_payout(&case.money).await;
    let (replacement, retries) = case.client(false).await;
    assert_eq!(
        replacement.ask(&request, case.fence).await.unwrap(),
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
        first.ask(&request, case.fence).await.unwrap(),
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
        first.ask(&request, case.fence),
        peer.ask(&request, case.fence),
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
        first.ask(&request, case.fence).await.unwrap(),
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
        peer.ask(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((0, 0)).await;
    for _ in 0..2 {
        assert_eq!(
            peer.ask(&request, changed).await.unwrap(),
            Decision::Granted {
                reservation_revision: changed.revision
            }
        );
    }
    assert_eq!(
        peer.ask(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_ne!(changed.revision, case.fence.revision);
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
