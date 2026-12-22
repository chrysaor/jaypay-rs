mod support;

use std::sync::{Arc, Barrier};

use payment_service::application::SettlementRun;
use payment_service::failpoints::{
    SETTLEMENT_BEFORE_PERMIT_TO_RECORD, SETTLEMENT_BEFORE_PERMIT_TO_SEND, SETTLEMENT_BEFORE_STOP,
    SETTLEMENT_BEFORE_TRANSFER,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, error};

const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const ADMIN: &str = "admin-kim";
const OTHER_ADMIN: &str = "admin-lee";
const MANAGER: &str = "manager-kim";

fn merchant(service: &Payment) -> String {
    service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1)
}

fn reasoned(mut body: Value) -> Value {
    body["reasonCode"] = json!("OTHER");
    body["reason"] = json!("The stops of the payouts move to money-service");
    body["reference"] = json!("CHANGE-729");
    body
}

async fn as_staff(
    service: &Payment,
    staff: &str,
    roles: &str,
    path: &str,
    body: &Value,
) -> (StatusCode, Value) {
    service
        .send(
            reqwest::Client::new()
                .post(format!("{}{path}", service.service))
                .header("x-jaypay-staff", staff)
                .header("x-jaypay-staff-roles", roles)
                .header("x-jaypay-staff-groups", "finance,risk")
                .json(body),
        )
        .await
}

async fn pause_as(service: &Payment, staff: &str) -> (StatusCode, Value) {
    as_staff(
        service,
        staff,
        "settlement-admin",
        "/settlement/payout-authority/pause",
        &reasoned(json!({"environment": "test", "evidence": {"instances": 1}})),
    )
    .await
}

async fn paused(service: &Payment) -> Value {
    let (status, cutover) = pause_as(service, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{cutover}");
    cutover
}

async fn authority(service: &Payment) -> Value {
    let (status, authority) = service
        .send(
            service
                .client()
                .get(format!("{}/settlement/payout-authority", service.service))
                .header("x-jaypay-staff", ADMIN)
                .header("x-jaypay-staff-roles", "settlement-admin")
                .header("x-jaypay-staff-groups", "finance"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{authority}");
    authority
}

async fn manager(service: &Payment, path: &str, body: Value) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}{path}", service.service))
                .header("x-jaypay-staff", MANAGER)
                .json(&body),
        )
        .await
}

async fn stop(service: &Payment, merchant: Option<&str>) -> (StatusCode, Value) {
    let mut body = json!({"reasonCode": "OTHER", "reason": "The payouts are looked at", "reference": "CASE-729"});
    if let Some(merchant) = merchant {
        body["merchantId"] = json!(merchant);
    }
    manager(service, "/settlement/payout-stop", body).await
}

struct Suspended {
    reached: Arc<Barrier>,
    resumed: Arc<Barrier>,
    run: tokio::task::JoinHandle<SettlementRun>,
    point: &'static str,
    service: Arc<Payment>,
}

impl Suspended {
    async fn at(service: &Arc<Payment>, point: &'static str) -> Self {
        let reached = Arc::new(Barrier::new(2));
        let resumed = Arc::new(Barrier::new(2));
        let (reaches, waits) = (reached.clone(), resumed.clone());
        fail_parallel::cfg_callback(service.payments.failpoints(), point, move || {
            tokio::task::block_in_place(|| {
                reaches.wait();
                waits.wait();
            });
        })
        .unwrap();
        let payments = service.payments.clone();
        let run = tokio::spawn(async move { payments.settle_paid_payments().await.unwrap() });
        let reaches = reached.clone();
        tokio::task::spawn_blocking(move || reaches.wait())
            .await
            .unwrap();
        Self {
            reached,
            resumed,
            run,
            point,
            service: service.clone(),
        }
    }

    async fn resume(self) -> SettlementRun {
        fail_parallel::remove(self.service.payments.failpoints(), self.point);
        let resumes = self.resumed.clone();
        tokio::task::spawn_blocking(move || resumes.wait())
            .await
            .unwrap();
        drop(self.reached);
        self.run.await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_that_was_permitted_before_the_pause_keeps_the_handover_from_being_drained_until_it_returned()
 {
    let service = Arc::new(Payment::before_the_handover().await);
    let one = service.paid(&merchant(&service), 9700).await;
    let suspended = Suspended::at(&service, SETTLEMENT_BEFORE_TRANSFER).await;

    paused(&service).await;

    let during = authority(&service).await;
    assert_eq!(during["authority"], "CUTOVER");
    assert_eq!(during["newEffectsAdmitted"], false);
    assert_eq!(during["drained"], false, "{during}");
    assert_eq!(during["openPermits"][0]["effect"], "BANK_SEND");
    assert_eq!(
        during["openPermits"][0]["requestId"],
        format!("settlement-{one}")
    );
    assert_eq!(service.jaypay.asked_ids(), Vec::<String>::new());

    suspended.resume().await;

    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
    assert_eq!(authority(&service).await["drained"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_that_wakes_after_the_pause_without_a_permit_sends_nothing_to_the_bank() {
    let service = Arc::new(Payment::before_the_handover().await);
    let one = service.paid(&merchant(&service), 9700).await;
    let suspended = Suspended::at(&service, SETTLEMENT_BEFORE_PERMIT_TO_SEND).await;

    paused(&service).await;
    assert_eq!(authority(&service).await["drained"], true);
    suspended.resume().await;

    assert_eq!(service.jaypay.payout_records().len(), 1);
    assert_eq!(service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(service.status_of(one).await, "PAID");
    assert_eq!(authority(&service).await["drained"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_that_wakes_after_the_pause_without_a_permit_records_nothing_in_the_ledger() {
    let service = Arc::new(Payment::before_the_handover().await);
    let one = service.paid(&merchant(&service), 9700).await;
    let suspended = Suspended::at(&service, SETTLEMENT_BEFORE_PERMIT_TO_RECORD).await;

    paused(&service).await;
    suspended.resume().await;

    assert_eq!(service.jaypay.payout_records(), Vec::<String>::new());
    assert_eq!(service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(service.status_of(one).await, "PAID");
}

#[tokio::test]
async fn a_run_during_the_pause_starts_nothing_and_still_asks_the_bank_and_confirms_what_it_paid() {
    let service = Payment::before_the_handover().await;
    let merchant = merchant(&service);
    let sent = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.processing_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;
    let waiting = service.paid(&merchant, 500).await;

    paused(&service).await;
    service
        .jaypay
        .transfer_becomes(&format!("settlement-{sent}"), "SUCCEEDED");
    let run = service.payments.settle_paid_payments().await.unwrap();

    assert_eq!(run, SettlementRun::AuthorityInCutover);
    assert_eq!(service.status_of(sent).await, "SETTLED");
    assert_eq!(service.jaypay.confirmed_payouts().len(), 1);
    assert_eq!(service.status_of(waiting).await, "PAID");
    assert_eq!(service.jaypay.payout_records().len(), 1);
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{sent}")]);
}

#[tokio::test]
async fn a_new_attempt_by_hand_during_the_pause_is_refused_and_sends_nothing() {
    let service = Payment::before_the_handover().await;
    let one = service.paid(&merchant(&service), 9700).await;
    service.jaypay.with(|ledger| {
        ledger.refused_accounts.insert(ACCOUNT.1.to_owned());
        ledger
            .refusal_codes
            .insert(ACCOUNT.1.to_owned(), "BANK_ERROR".to_owned());
    });
    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.clear());
    let payout: i64 = sqlx::query_scalar(
        "SELECT payout_id FROM payout_payment WHERE payment_id = $1 ORDER BY attempt DESC LIMIT 1",
    )
    .bind(one)
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    let before = service.jaypay.asked_ids();

    paused(&service).await;
    let (status, refused) = manager(
        &service,
        &format!("/settlement/payouts/{payout}/new-attempt"),
        json!({"reasonCode": "SYSTEM_FAULT", "reason": "The bank accepts the account again"}),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(error(&refused), "PAYOUT_AUTHORITY_IN_CUTOVER");
    assert_eq!(service.jaypay.asked_ids(), before);
    assert_eq!(service.jaypay.payout_records().len(), 1);
}

#[tokio::test]
async fn the_pause_freezes_the_stops_in_force_and_no_stop_is_written_or_lifted_after_it() {
    let service = Payment::before_the_handover().await;
    let merchant = merchant(&service);
    assert_eq!(stop(&service, None).await.0, StatusCode::OK);
    assert_eq!(stop(&service, Some(&merchant)).await.0, StatusCode::OK);
    let lifted = manager(
        &service,
        "/settlement/payout-stop/lift",
        json!({"merchantId": merchant, "reasonCode": "OTHER", "reason": "Looked at"}),
    )
    .await;
    assert_eq!(lifted.0, StatusCode::OK, "{}", lifted.1);
    assert_eq!(stop(&service, Some(&merchant)).await.0, StatusCode::OK);

    let cutover = paused(&service).await;

    let stops = cutover["stops"].as_array().unwrap();
    assert_eq!(
        stops
            .iter()
            .map(|stop| (
                stop["commandKey"].as_str().unwrap(),
                stop["cause"].as_str().unwrap(),
                stop["merchantId"].as_str(),
                stop["stoppedBy"].as_str().unwrap(),
                stop["reasonCode"].as_str().unwrap(),
                stop["reference"].as_str().unwrap(),
            ))
            .collect::<Vec<_>>(),
        [
            (
                "payment-stop-1",
                "STAFF",
                None,
                MANAGER,
                "OTHER",
                "CASE-729"
            ),
            (
                "payment-stop-3",
                "STAFF",
                Some(merchant.as_str()),
                MANAGER,
                "OTHER",
                "CASE-729"
            ),
        ]
    );
    assert_eq!(cutover["sourceDigest"].as_str().unwrap().len(), 64);

    let (status, refused) = stop(&service, Some("987654")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(error(&refused), "PAYOUT_AUTHORITY_IN_CUTOVER");
    let (status, refused) = manager(
        &service,
        "/settlement/payout-stop/lift",
        json!({"reasonCode": "OTHER", "reason": "Looked at"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(error(&refused), "PAYOUT_AUTHORITY_IN_CUTOVER");
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_stop WHERE lifted_at IS NULL")
            .await,
        2
    );
    assert_eq!(
        authority(&service).await["cutover"]["stops"],
        cutover["stops"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_for_the_ledger_that_wakes_after_the_pause_is_not_written_and_one_before_it_is_frozen()
 {
    let service = Arc::new(Payment::before_the_handover().await);
    service.paid(&merchant(&service), 9700).await;
    service.jaypay.reconciliation_answers(
        200,
        r#"{"balanced":false,"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#,
    );
    let suspended = Suspended::at(&service, SETTLEMENT_BEFORE_STOP).await;

    let cutover = paused(&service).await;
    let run = suspended.resume().await;

    assert_eq!(run, SettlementRun::LedgerNotReconciled);
    assert_eq!(cutover["stops"], json!([]));
    assert_eq!(service.count("SELECT count(*) FROM payout_stop").await, 0);
    assert_eq!(service.jaypay.payout_records(), Vec::<String>::new());

    let other = Payment::before_the_handover().await;
    other.paid(&merchant(&other), 9700).await;
    other.jaypay.reconciliation_answers(
        200,
        r#"{"balanced":false,"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#,
    );
    other.settle().await;
    let frozen = paused(&other).await;
    assert_eq!(frozen["stops"][0]["cause"], "LEDGER_DOES_NOT_RECONCILE");
    assert_eq!(frozen["stops"][0]["commandKey"], "payment-stop-1");
}

#[tokio::test]
async fn only_an_admin_pauses_and_a_second_admin_resumes_the_same_handover() {
    let service = Payment::before_the_handover().await;
    assert_eq!(stop(&service, None).await.0, StatusCode::OK);
    let body = reasoned(json!({"environment": "test", "evidence": {"instances": 1}}));

    for (staff, roles) in [(MANAGER, "settlement-manager"), (ADMIN, "admin")] {
        let (status, refused) = as_staff(
            &service,
            staff,
            roles,
            "/settlement/payout-authority/pause",
            &body,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(error(&refused), "VIEW_NOT_OPEN");
    }
    let (status, refused) = service
        .send(
            reqwest::Client::new()
                .post(format!(
                    "{}/settlement/payout-authority/pause",
                    service.service
                ))
                .header("x-jaypay-service", "smoke")
                .header("x-jaypay-staff-roles", "settlement-admin")
                .header("x-jaypay-staff-groups", "finance")
                .json(&body),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(error(&refused), "HANDOVER_NEEDS_AN_ADMIN");
    let (status, refused) = as_staff(
        &service,
        ADMIN,
        "settlement-admin",
        "/settlement/payout-authority/pause",
        &reasoned(json!({"environment": "test"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(error(&refused), "INVALID_HANDOVER");
    assert_eq!(authority(&service).await["authority"], "LEGACY");

    let first = paused(&service).await;
    let (status, second) = pause_as(&service, OTHER_ADMIN).await;

    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second, first);
    assert_eq!(second["pausedBy"], ADMIN);
    let changes: Vec<(String, String)> =
        sqlx::query_as("SELECT change, staff FROM payout_authority_change ORDER BY change_id")
            .fetch_all(service.database.pool())
            .await
            .unwrap();
    assert_eq!(
        changes,
        [
            ("PAUSED".to_owned(), ADMIN.to_owned()),
            ("RESUMED".to_owned(), OTHER_ADMIN.to_owned())
        ]
    );
}

#[tokio::test]
async fn a_pause_under_a_name_money_would_refuse_is_refused_and_only_an_admin_reads_the_authority()
{
    let service = Payment::before_the_handover().await;

    let (status, refused) = as_staff(
        &service,
        ADMIN,
        "settlement-admin",
        "/settlement/payout-authority/pause",
        &reasoned(json!({"environment": "prod.tokyo", "evidence": {"instances": 1}})),
    )
    .await;
    let unnamed = service.get("/settlement/payout-authority").await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_HANDOVER");
    assert_eq!(authority(&service).await["authority"], "LEGACY");
    assert_eq!(unnamed.0, StatusCode::FORBIDDEN, "{}", unnamed.1);
    assert_eq!(unnamed.1["error"], "HANDOVER_NEEDS_AN_ADMIN");
}

async fn permits(service: &Payment, closed_as: Option<&str>) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT effect, request_id FROM payout_effect_permit \
         WHERE closed_as IS NOT DISTINCT FROM $1 ORDER BY permit_id",
    )
    .bind(closed_as)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_permit_stays_open_while_its_receiver_has_not_answered_and_a_later_answer_under_the_same_id_closes_it()
 {
    let service = Payment::start().await;
    let one = service.paid(&merchant(&service), 9700).await;
    let (entry, send) = (format!("payout-{one}"), format!("settlement-{one}"));
    service.jaypay.with(|ledger| ledger.records_lost = 1);

    service.settle().await;
    assert_eq!(
        permits(&service, None).await,
        [("LEDGER_ENTRY".to_owned(), entry.clone())]
    );

    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;
    assert_eq!(
        permits(&service, Some("ANSWERED_LATER")).await,
        [("LEDGER_ENTRY".to_owned(), entry.clone())]
    );
    assert_eq!(
        permits(&service, Some("RETURNED")).await,
        [("LEDGER_ENTRY".to_owned(), entry)]
    );
    assert_eq!(
        permits(&service, None).await,
        [("BANK_SEND".to_owned(), send.clone())]
    );
    assert_eq!(authority(&service).await["drained"], false);

    service.jaypay.with(|ledger| ledger.silent_accounts.clear());
    service
        .jaypay
        .already_paid(&send, ACCOUNT.0, ACCOUNT.1, 9700);
    service.settle().await;

    assert_eq!(
        permits(&service, Some("ANSWERED_LATER")).await.last(),
        Some(&("BANK_SEND".to_owned(), send))
    );
    assert_eq!(permits(&service, None).await, []);
}
