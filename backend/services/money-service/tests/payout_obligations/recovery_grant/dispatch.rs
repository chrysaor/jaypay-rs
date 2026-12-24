use super::{
    BEFORE_RESERVATION, BUDGET_LOCK, Money, Outcome, PRICE, PayoutObligation, approve_limit,
    attempt, bound, control, enforcing, identity, limits, new_member, offset_payout, overlap,
    posted, record, recorded_usage, register, stop_every_payout,
};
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
use money_service::adapter::web::dispatch_routes;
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

    async fn client(&self, lose_success: bool) -> (Client, Arc<AtomicUsize>) {
        self.proxy(if lose_success {
            Proxy::Lose
        } else {
            Proxy::Deliver
        })
        .await
    }

    async fn proxy(&self, reply: Proxy) -> (Client, Arc<AtomicUsize>) {
        let (verifier, headers) = identity().await;
        let direct = Guard::proven("money-service", &Metrics::default(), verifier);
        let routes = guard(
            dispatch_routes(self.money.postgres.database().await),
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
        let client = Client::new(
            self.money.postgres.banking_database().await,
            Metrics::default(),
            url(address),
        )
        .unwrap();
        (client, calls)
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
    let staged = peer.prepare(&competing, fence);
    tokio::pin!(staged);
    tokio::select! {
        result = &mut staged => panic!("request bypassed the gate: {result:?}"),
        _ = meet(&gate) => {}
    }
    let (winner, late) = overlap(
        &case.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        first.prepare(&request, case.fence),
        async {
            meet(&gate).await;
            staged.await
        },
    )
    .await;
    assert_eq!(winner.unwrap(), Decision::GrantedNow);
    assert_eq!(late.unwrap(), Decision::Refused);
    assert_eq!(
        peer.recover(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(
        first.recover(&competing, fence).await.unwrap(),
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
async fn a_grant_held_past_a_stop_reaches_only_the_original_caller() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let gate = Arc::new(Barrier::new(2));
    let (first, calls) = case.proxy(Proxy::DelayReply(gate.clone())).await;
    let (sender, mut observed) = mpsc::unbounded_channel();
    let (peer, retries) = case.proxy(Proxy::Observe(sender)).await;
    let original = first.prepare(&request, case.fence);
    tokio::pin!(original);
    tokio::select! {
        result = &mut original => panic!("reply bypassed the gate: {result:?}"),
        _ = meet(&gate) => {}
    }
    case.check((1, PRICE / 2)).await;
    stop_every_payout(&case.money).await;
    assert_eq!(
        peer.recover(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    case.check((1, PRICE / 2)).await;
    let reply = observed.try_recv().unwrap();
    assert_eq!(reply["decision"], "INQUIRE_ONLY");
    assert_eq!(reply["attemptKey"], case.key);
    meet(&gate).await;
    assert_eq!(original.await.unwrap(), Decision::GrantedNow);
    assert_eq!(
        peer.prepare(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_posting_keeps_the_entry_and_refuses_dispatch_and_recovery() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (first, calls) = case.client(false).await;
    let (peer, retries) = case.client(false).await;
    stop_every_payout(&case.money).await;
    assert_eq!(
        first.prepare(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(
        peer.recover(&request, case.fence).await.unwrap(),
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
async fn only_the_first_preparation_requests_permission_and_it_charges_the_net_amount() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (client, calls) = case.client(false).await;
    assert_eq!(
        client.prepare(&request, case.fence).await.unwrap(),
        Decision::GrantedNow
    );
    assert_eq!(
        client.prepare(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_grant_reply_survives_restart_and_stop_without_a_second_permission() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (first, calls) = case.client(true).await;
    assert_eq!(
        first.prepare(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
    drop(first);
    stop_every_payout(&case.money).await;
    let (replacement, retries) = case.client(false).await;
    assert_eq!(
        replacement.recover(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_refusal_only_one_of_two_recovery_workers_can_win_the_first_grant() {
    let case = PreparedPayout::new().await;
    let request = case.attempt();
    let (first, calls) = case.client(false).await;
    assert_eq!(
        first.prepare(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    case.check((0, 0)).await;
    limits(&case.money, &case.payout).await;
    assert_eq!(
        first.prepare(&request, case.fence).await.unwrap(),
        Decision::InquireOnly
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (peer, retries) = case.client(false).await;
    let (winner, late) = overlap(
        &case.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        first.recover(&request, case.fence),
        peer.recover(&request, case.fence),
    )
    .await;
    assert_eq!(winner.unwrap(), Decision::GrantedNow);
    assert_eq!(late.unwrap(), Decision::InquireOnly);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    case.check((1, PRICE / 2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recovery_worker_cannot_refresh_the_control_revision_of_a_prepared_attempt() {
    let case = PreparedPayout::new().await;
    let request = case.attempt();
    let (first, _) = case.client(false).await;
    assert_eq!(
        first.prepare(&request, case.fence).await.unwrap(),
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
        peer.prepare(&request, changed).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(
        peer.recover(&request, changed).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        peer.recover(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    case.check((0, 0)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_or_legacy_attempt_has_no_control_evidence_for_recovery() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let request = case.attempt();
    let (worker, calls) = case.client(false).await;
    assert_eq!(
        worker.recover(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(
        record(&case.bank, &request).await.unwrap(),
        Outcome::Recorded
    );
    assert_eq!(
        worker.recover(&request, case.fence).await.unwrap(),
        Decision::Refused
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    case.check((0, 0)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_never_requests_permission_after_conflicting_observations() {
    let case = PreparedPayout::new().await;
    let request = case.attempt();
    let (first, _) = case.client(false).await;
    assert_eq!(
        first.prepare(&request, case.fence).await.unwrap(),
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
    assert_ne!(
        peer.recover(&request, case.fence).await.unwrap(),
        Decision::GrantedNow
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
        client.prepare(&request, case.fence).await.unwrap(),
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
        .prepare(&case.attempt(), case.fence)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().code().as_deref(),
        Some("42P01")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    case.check((0, 0)).await;
}
