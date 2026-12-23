mod support;

use std::sync::{Arc, Barrier};

use payment_service::application::SettlementRun;
use payment_service::failpoints::{
    SETTLEMENT_BEFORE_PERMIT_TO_RECORD, SETTLEMENT_BEFORE_PERMIT_TO_SEND,
    SETTLEMENT_BEFORE_TRANSFER,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Payment, Postgres, error,
    money::{BALANCED, Money},
};

const PAUSED_BY_THE_RELEASE_BEFORE: &str = "\
UPDATE payout_authority SET state = 'CUTOVER', cutover_id = gen_random_uuid(), source = '[]', \
  source_digest = md5('nothing in force'), environment = 'test', paused_at = now(), \
  paused_by = 'admin-kim', pause_reason_code = 'OTHER', pause_reason = 'Handover of the stops', \
  activation = NULL, finalized_at = NULL, finalized_by = NULL";
const HANDED_OVER_BY_THE_RELEASE_BEFORE: &str = include_str!("fixtures/handed_over_by_0_21_0.json");
const TABLES_OF_A_HANDOVER: [&str; 4] = [
    "payout_authority",
    "payout_authority_change",
    "payout_handover_receipt",
    "payout_stop",
];
const ENFORCED_FOR_THE_HANDOVER: &str = "\
INSERT INTO payout_control_activation \
  (activation_key, cutover_id, source_digest, environment, incarnation, activation_revision, run_id, \
   evidence_max_age_seconds, staff, reason_code, covered, preflight, activated_at) \
SELECT $1 ->> 'activationKey', ($1 ->> 'cutoverId')::uuid, $1 ->> 'sourceDigest', $1 ->> 'environment', \
  incarnation, revision, (SELECT max(run_id) FROM ledger_reconciliation_run), \
  ($1 ->> 'evidenceMaxAgeSeconds')::int, 'admin-kim', 'OTHER', '[]', '{}', now() \
FROM payout_control";

const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const ADMIN: &str = "admin-kim";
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
async fn only_an_admin_of_the_settlement_site_reads_the_authority() {
    let service = Payment::before_the_handover().await;
    let asked = |headers: &[(&str, &str)]| {
        let request = reqwest::Client::new()
            .get(format!("{}/settlement/payout-authority", service.service))
            .header("x-jaypay-staff-groups", "finance,risk");
        headers.iter().fold(request, |request, (name, value)| {
            request.header(*name, *value)
        })
    };

    for (headers, refusal) in [
        (
            [
                ("x-jaypay-staff", MANAGER),
                ("x-jaypay-staff-roles", "settlement-manager"),
            ],
            "VIEW_NOT_OPEN",
        ),
        (
            [("x-jaypay-staff", ADMIN), ("x-jaypay-staff-roles", "admin")],
            "VIEW_NOT_OPEN",
        ),
        (
            [
                ("x-jaypay-service", "smoke"),
                ("x-jaypay-staff-roles", "settlement-admin"),
            ],
            "HANDOVER_NEEDS_AN_ADMIN",
        ),
    ] {
        let (status, refused) = service.send(asked(&headers)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(error(&refused), refusal);
    }

    let read = authority(&service).await;
    assert_eq!(read["authority"], "LEGACY");
    assert_eq!(read["newEffectsAdmitted"], false);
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

#[tokio::test]
async fn the_requests_that_moved_a_handover_answer_404_to_an_admin_and_change_nothing() {
    let service = Payment::before_the_handover().await;
    let permit: i64 = sqlx::query_scalar(
        "INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor) \
         VALUES ('BANK_SEND', 7, 'settlement-7', 'an-instance-that-died') RETURNING permit_id",
    )
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    let before = authority(&service).await;
    assert_eq!(before["authority"], "LEGACY");
    assert_eq!(before["openPermits"][0]["permitId"], permit);

    for (path, body) in [
        (
            "pause",
            json!({"environment": "test", "evidence": {"instances": 1}}),
        ),
        (
            "activation",
            json!({"evidenceMaxAgeSeconds": 300, "preflight": {"instances": 1}}),
        ),
        ("hold", json!({})),
        ("hold/release", json!({})),
        (&format!("permits/{permit}/retirement"), json!({})),
    ] {
        let (status, answer) = as_staff(
            &service,
            ADMIN,
            "settlement-admin",
            &format!("/settlement/payout-authority/{path}"),
            &reasoned(body),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {answer}");
    }

    assert_eq!(authority(&service).await, before);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_authority_change")
            .await,
        0
    );
}

async fn rows_of(service: &Payment, table: &'static str) -> Value {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT coalesce(jsonb_agg(to_jsonb(kept)), '[]') FROM {table} kept"
    )))
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

fn rows_of_the_release_before() -> Value {
    let mut kept: Value = serde_json::from_str(HANDED_OVER_BY_THE_RELEASE_BEFORE).unwrap();
    let handover = |activation: &Value| {
        json!(format!(
            "payment-handover-{}",
            activation["cutoverId"].as_str().unwrap()
        ))
    };
    for activation in [
        "/payout_authority/0/activation",
        "/payout_authority_change/1/detail/activation",
    ] {
        let activation = kept.pointer_mut(activation).unwrap();
        activation["activationKey"] = handover(activation);
    }
    for (receipts, block, command) in [
        (
            "/payout_authority_change/1/detail/receipts",
            "blockId",
            "commandKey",
        ),
        ("/payout_handover_receipt", "block_id", "command_key"),
    ] {
        for receipt in kept.pointer_mut(receipts).unwrap().as_array_mut().unwrap() {
            receipt[command] = json!(format!("payment-stop-{}", receipt[block]));
        }
    }
    kept
}

async fn handed_over_by_the_release_before() -> (Payment, Value) {
    let handed_over = rows_of_the_release_before();
    let activation = &handed_over["payout_authority"][0]["activation"];
    let postgres = Postgres::start().await;
    let money = Arc::new(Money::beside(&postgres, BALANCED).await);
    sqlx::query("UPDATE payout_control SET incarnation = $1::uuid")
        .bind(activation["incarnation"].as_str().unwrap())
        .execute(money.database.pool())
        .await
        .unwrap();
    money.reconciles().await;
    sqlx::query(ENFORCED_FOR_THE_HANDOVER)
        .bind(activation)
        .execute(money.database.pool())
        .await
        .unwrap();
    let service = Payment::as_its_database_is_beside(postgres, money, true).await;
    in_payment(&service, "DELETE FROM payout_authority").await;
    for table in TABLES_OF_A_HANDOVER {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {table} OVERRIDING SYSTEM VALUE \
             SELECT * FROM jsonb_populate_recordset(NULL::{table}, $1)"
        )))
        .bind(&handed_over[table])
        .execute(service.database.pool())
        .await
        .unwrap();
    }
    (service, handed_over)
}

#[tokio::test]
async fn a_database_that_the_release_before_handed_over_pays_by_money_and_its_own_stops_are_history()
 {
    let (service, handed_over) = handed_over_by_the_release_before().await;
    let kept = &handed_over["payout_authority"][0];
    let now = service
        .payments
        .authority_after_its_first_control()
        .await
        .unwrap();
    assert_eq!(payment_service::starts_under(&now), Ok(()));

    let read = authority(&service).await;
    assert_eq!(read["authority"], "MONEY");
    assert_eq!(read["newEffectsAdmitted"], true);
    assert_eq!(read["activation"], kept["activation"]);
    assert_eq!(read["cutover"]["cutoverId"], kept["cutover_id"]);
    assert_eq!(read["cutover"]["sourceDigest"], kept["source_digest"]);
    assert_eq!(
        read["cutover"]["stops"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stop| (
                stop["commandKey"].as_str().unwrap(),
                stop["cause"].as_str().unwrap(),
                stop["merchantId"].as_str(),
                stop["stoppedBy"].as_str(),
                stop["reference"].as_str(),
            ))
            .collect::<Vec<_>>(),
        [
            (
                "payment-stop-1",
                "STAFF",
                None,
                Some(MANAGER),
                Some("CASE-729")
            ),
            (
                "payment-stop-2",
                "STAFF",
                Some("9001"),
                Some(MANAGER),
                Some("CASE-729")
            ),
        ]
    );

    let paid = service.paid(&merchant(&service), 9700).await;
    service.settle().await;

    assert_eq!(service.status_of(paid).await, "SETTLED");
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{paid}")]);
    assert_eq!(service.payout_stop().await["stopped"], false);
    for table in TABLES_OF_A_HANDOVER {
        assert_eq!(
            rows_of(&service, table).await,
            handed_over[table],
            "{table}"
        );
    }
}

#[tokio::test]
async fn a_control_that_was_adopted_is_kept_in_the_fields_that_a_handover_of_the_release_before_filled()
 {
    let handed_over = rows_of_the_release_before();
    let service = Payment::start().await;
    let filled = |row: &Value| -> Vec<String> {
        row.as_object()
            .unwrap()
            .iter()
            .filter(|(_, kept)| !kept.is_null())
            .map(|(field, _)| field.clone())
            .collect()
    };
    let adopted = &rows_of(&service, "payout_authority").await[0];
    let handed_over = &handed_over["payout_authority"][0];

    assert_eq!(
        filled(&adopted["activation"]),
        filled(&handed_over["activation"])
    );
    let only_a_person_fills = ["evidence", "pause_reference"];
    assert_eq!(
        filled(adopted),
        filled(handed_over)
            .into_iter()
            .filter(|field| !only_a_person_fills.contains(&field.as_str()))
            .collect::<Vec<_>>()
    );
}
