mod support;

use std::sync::{Arc, Barrier};

use payment_service::application::SettlementRun;
use payment_service::failpoints::{
    SETTLEMENT_BEFORE_PERMIT_TO_RECORD, SETTLEMENT_BEFORE_PERMIT_TO_SEND,
    SETTLEMENT_BEFORE_TRANSFER,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, error};

const PAUSED_BY_THE_RELEASE_BEFORE: &str = "\
UPDATE payout_authority SET state = 'CUTOVER', cutover_id = gen_random_uuid(), source = '[]', \
  source_digest = md5('nothing in force'), environment = 'test', paused_at = now(), \
  paused_by = 'admin-kim', pause_reason_code = 'OTHER', pause_reason = 'Handover of the stops', \
  activation = NULL, finalized_at = NULL, finalized_by = NULL";
const STOPS_OF_THE_RELEASE_BEFORE: &str = "\
INSERT INTO payout_stop (reason, stopped_at) VALUES ('The ledger does not reconcile', now()); \
INSERT INTO payout_stop (reason, stopped_at, cause, merchant_id, stopped_by, reason_code, reference, \
  lifted_at, lifted_by, lift_reason) \
VALUES ('The payouts are looked at', now(), 'STAFF', 987, 'manager-kim', 'OTHER', 'CASE-729', \
  now(), 'manager-kim', 'Looked at'); \
INSERT INTO payout_stop (reason, stopped_at, cause, merchant_id, stopped_by, reason_code, reference) \
VALUES ('The payouts are looked at', now(), 'STAFF', 987, 'manager-kim', 'OTHER', 'CASE-729')";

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

async fn in_payment(service: &Payment, sql: &'static str) {
    sqlx::raw_sql(sql)
        .execute(service.database.pool())
        .await
        .unwrap();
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
async fn a_send_that_was_permitted_is_an_open_permit_until_it_returned() {
    let service = Arc::new(Payment::start().await);
    let one = service.paid(&merchant(&service), 9700).await;
    let suspended = Suspended::at(&service, SETTLEMENT_BEFORE_TRANSFER).await;

    let during = authority(&service).await;
    assert_eq!(during["authority"], "MONEY");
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
async fn a_worker_that_wakes_once_the_authority_is_not_with_money_gets_no_permit_and_sends_nothing_to_the_bank()
 {
    let service = Arc::new(Payment::start().await);
    let one = service.paid(&merchant(&service), 9700).await;
    let suspended = Suspended::at(&service, SETTLEMENT_BEFORE_PERMIT_TO_SEND).await;

    in_payment(&service, PAUSED_BY_THE_RELEASE_BEFORE).await;
    suspended.resume().await;

    assert_eq!(service.jaypay.payout_records().len(), 1);
    assert_eq!(service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(service.status_of(one).await, "PAID");
    assert_eq!(
        permits(&service, Some("RETURNED")).await,
        [("LEDGER_ENTRY".to_owned(), format!("payout-{one}"))]
    );
    assert_eq!(permits(&service, None).await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_that_wakes_once_the_authority_is_not_with_money_gets_no_permit_and_records_nothing_in_the_ledger()
 {
    let service = Arc::new(Payment::start().await);
    let one = service.paid(&merchant(&service), 9700).await;
    let suspended = Suspended::at(&service, SETTLEMENT_BEFORE_PERMIT_TO_RECORD).await;

    in_payment(&service, PAUSED_BY_THE_RELEASE_BEFORE).await;
    suspended.resume().await;

    assert_eq!(service.jaypay.payout_records(), Vec::<String>::new());
    assert_eq!(service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(service.status_of(one).await, "PAID");
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_effect_permit")
            .await,
        0
    );
}

#[tokio::test]
async fn a_run_without_the_authority_with_money_starts_nothing_and_still_asks_the_bank_and_confirms_what_it_paid()
 {
    let service = Payment::start().await;
    let merchant = merchant(&service);
    let sent = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.processing_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;
    let waiting = service.paid(&merchant, 500).await;

    in_payment(&service, PAUSED_BY_THE_RELEASE_BEFORE).await;
    service
        .jaypay
        .transfer_becomes(&format!("settlement-{sent}"), "SUCCEEDED");
    let run = service.payments.settle_paid_payments().await.unwrap();

    assert_eq!(run, SettlementRun::ControlUnread);
    assert_eq!(service.status_of(sent).await, "SETTLED");
    assert_eq!(service.jaypay.confirmed_payouts().len(), 1);
    assert_eq!(service.status_of(waiting).await, "PAID");
    assert_eq!(service.jaypay.payout_records().len(), 1);
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{sent}")]);
}

#[tokio::test]
async fn a_new_attempt_by_hand_without_the_authority_with_money_is_refused_and_sends_nothing() {
    let service = Payment::start().await;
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

    in_payment(&service, PAUSED_BY_THE_RELEASE_BEFORE).await;
    let (status, refused) = manager(
        &service,
        &format!("/settlement/payouts/{payout}/new-attempt"),
        json!({"reasonCode": "SYSTEM_FAULT", "reason": "The bank accepts the account again"}),
    )
    .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(error(&refused), "PAYOUT_CONTROL_NOT_READ");
    assert_eq!(service.jaypay.asked_ids(), before);
    assert_eq!(service.jaypay.payout_records().len(), 1);
}

#[tokio::test]
async fn the_pause_freezes_the_stops_in_force_and_no_stop_is_written_or_lifted_after_it() {
    let service = Payment::before_the_handover().await;
    in_payment(&service, STOPS_OF_THE_RELEASE_BEFORE).await;

    let cutover = paused(&service).await;

    let stops = cutover["stops"].as_array().unwrap();
    assert_eq!(
        stops
            .iter()
            .map(|stop| (
                stop["commandKey"].as_str().unwrap(),
                stop["cause"].as_str().unwrap(),
                stop["merchantId"].as_str(),
                stop["stoppedBy"].as_str(),
                stop["reasonCode"].as_str(),
                stop["reference"].as_str(),
            ))
            .collect::<Vec<_>>(),
        [
            (
                "payment-stop-1",
                "LEDGER_DOES_NOT_RECONCILE",
                None,
                None,
                None,
                None
            ),
            (
                "payment-stop-3",
                "STAFF",
                Some("987"),
                Some(MANAGER),
                Some("OTHER"),
                Some("CASE-729")
            ),
        ]
    );
    assert_eq!(cutover["sourceDigest"].as_str().unwrap().len(), 64);

    for path in ["/settlement/payout-stop", "/settlement/payout-stop/lift"] {
        let (status, refused) = manager(
            &service,
            path,
            json!({"reasonCode": "OTHER", "reason": "The payouts are looked at"}),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}: {refused}");
        assert_eq!(error(&refused), "PAYOUT_CONTROL_NOT_READ", "{path}");
    }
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

#[tokio::test]
async fn only_an_admin_pauses_and_a_second_admin_resumes_the_same_handover() {
    let service = Payment::before_the_handover().await;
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
    let unchanged = authority(&service).await;
    assert_eq!(unchanged["authority"], "LEGACY");
    assert_eq!(unchanged["newEffectsAdmitted"], false);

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
