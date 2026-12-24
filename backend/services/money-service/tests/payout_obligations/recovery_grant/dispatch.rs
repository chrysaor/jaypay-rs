use super::{
    BEFORE_RESERVATION, BUDGET_LOCK, Money, Outcome, PRICE, PayoutObligation, approve_limit,
    attempt, bound, control, enforcing, identity, limits, new_member, offset_payout, overlap,
    posted, record, recorded_usage, register, stop_every_payout,
};
use crate::support::{serve, url};
use axum::{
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
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use money_service::adapter::web::dispatch_routes;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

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
        self.proxy(lose_success, false).await
    }

    async fn proxy(&self, lose_success: bool, contradict: bool) -> (Client, Arc<AtomicUsize>) {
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
            let credential = credential.clone();
            let bank = bank.clone();
            let key = key.clone();
            counter.fetch_add(1, Ordering::SeqCst);
            async move {
                request.headers_mut().insert(TOKEN_HEADER, credential);
                let response = next.run(request).await;
                if contradict && response.status() == StatusCode::OK {
                    sqlx::query("INSERT INTO bank_evidence (attempt_key, answer) VALUES ($1,'LANDED'), ($1,'CANCELLED')")
                        .bind(&key).execute(bank.pool()).await.unwrap();
                }
                if lose_success && response.status() == StatusCode::OK {
                    return StatusCode::BAD_GATEWAY.into_response();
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
    let key = new_member();
    let request = case.attempt();
    let competing = attempt(&other, case.account, &key);
    let fence = Fence {
        obligation_revision: other.control_revision.unwrap(),
        ..case.fence
    };
    let (first, calls) = case.client(false).await;
    let (peer, retries) = case.client(false).await;
    let (winner, late) = overlap(
        &case.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        first.prepare(&request, case.fence),
        peer.prepare(&competing, fence),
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
    let (client, calls) = case.proxy(false, true).await;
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
