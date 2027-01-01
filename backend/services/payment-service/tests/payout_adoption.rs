mod support;

use std::{sync::Arc, time::Duration};

use payment_service::application::SettlementRun;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Payment, Postgres, error,
    money::{BALANCED, Money},
};

const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const ADMIN: &str = "admin-kim";
const MANAGER: &str = "manager-kim";
const ADOPTION: &str = "/settlement/payout-authority/adoption";

const INCARNATION_OF_MONEY_REPLACED: &str = "\
UPDATE payout_control SET incarnation = gen_random_uuid(), revision = revision + 1, changed_at = now()";

const BLOCKS_LOST_BY_THE_RESTORE: &str =
    "TRUNCATE payout_block, payout_block_event, payout_control_command CASCADE";

const ADOPTIONS_WAITING_FOR_THE_AUTHORITY: &str = "\
SELECT count(*) FROM pg_stat_activity \
WHERE wait_event_type = 'Lock' AND query LIKE '%payout_authority FOR UPDATE%' \
  AND pid <> pg_backend_pid()";

const BOTH_WAIT_WITHIN: Duration = Duration::from_secs(30);

const FIELDS_OF_AN_ACTIVATION_OF_0_21_0: [&str; 9] = [
    "activatedAt",
    "activationKey",
    "activationRevision",
    "cutoverId",
    "environment",
    "evidenceMaxAgeSeconds",
    "incarnation",
    "runId",
    "sourceDigest",
];

struct Restored {
    service: Arc<Payment>,
    money: Arc<Money>,
    from: String,
    to: String,
}

impl Restored {
    async fn after_money_held(ledger: &'static str) -> Self {
        let postgres = Postgres::start().await;
        let money = Arc::new(Money::beside(&postgres, ledger).await);
        let service = Payment::as_its_database_is_beside(postgres, money.clone(), true).await;
        money.is_adopted_by(&service.settlement).await;
        service.the_next_payout_day_begins().await;
        let mut restored = Self {
            service: Arc::new(service),
            money,
            from: String::new(),
            to: String::new(),
        };
        restored.from = restored.kept().await;
        restored
    }

    async fn after_money_lost(blocks: &'static str) -> Self {
        let mut restored = Self::after_money_held(BALANCED).await;
        restored.in_money(blocks).await;
        restored.replace().await;
        restored
    }

    async fn replace(&mut self) {
        self.in_money(INCARNATION_OF_MONEY_REPLACED).await;
        self.to = sqlx::query_scalar("SELECT incarnation::text FROM payout_control")
            .fetch_one(self.money.database.pool())
            .await
            .unwrap();
    }

    async fn in_money(&self, sql: &'static str) {
        sqlx::raw_sql(sql)
            .execute(self.money.database.pool())
            .await
            .unwrap();
    }

    async fn merchant(&self) -> String {
        self.service
            .merchant_with_account(ACCOUNT.0, ACCOUNT.1)
            .await
    }

    async fn kept(&self) -> String {
        sqlx::query_scalar("SELECT activation ->> 'incarnation' FROM payout_authority")
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }

    async fn activation(&self) -> Value {
        sqlx::query_scalar("SELECT activation FROM payout_authority")
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }

    async fn adoptions(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT jsonb_build_object('staff', staff, 'detail', detail) \
             FROM payout_authority_change \
             WHERE change = 'INCARNATION_ADOPTED' AND detail ->> 'from' IS NOT NULL \
             ORDER BY change_id",
        )
        .fetch_all(self.service.database.pool())
        .await
        .unwrap()
    }

    async fn blocks_read(&self) -> Vec<(i64, i64)> {
        sqlx::query_as("SELECT block_id, merchant_number FROM payout_block_read ORDER BY block_id")
            .fetch_all(self.service.database.pool())
            .await
            .unwrap()
    }

    fn asked(&self) -> Value {
        reasoned(json!({"from": self.from, "to": self.to}))
    }

    async fn adopt(&self, body: &Value) -> (StatusCode, Value) {
        self.service
            .send_once(admin(&self.service).json(body))
            .await
    }

    async fn adopted(&self) -> Value {
        let (status, adopted) = self.adopt(&self.asked()).await;
        assert_eq!(status, StatusCode::OK, "{adopted}");
        adopted
    }

    async fn refused(&self, body: &Value, status: StatusCode, refusal: &str) -> Value {
        let before = (self.activation().await, self.adoptions().await);
        let (answered, refused) = self.adopt(body).await;
        assert_eq!(answered, status, "{refused}");
        assert_eq!(error(&refused), refusal, "{refused}");
        assert_eq!((self.activation().await, self.adoptions().await), before);
        refused
    }

    async fn manager(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.service
            .send_once(
                self.service
                    .client()
                    .post(format!("{}{path}", self.service.service))
                    .header("x-jaypay-staff", MANAGER)
                    .json(&body),
            )
            .await
    }

    async fn stopped(&self, merchant: Option<&str>, command_key: &str) -> Value {
        let mut stop = reasoned(json!({"commandKey": command_key}));
        if let Some(merchant) = merchant {
            stop["merchantId"] = json!(merchant);
        }
        let (status, opened) = self.manager("/settlement/payout-stop", stop).await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        assert_eq!(opened["outcome"], "OPENED", "{opened}");
        opened
    }

    async fn run(&self) -> SettlementRun {
        self.service
            .settlement
            .pay_merchants_by_batch(&support::batches::tokyo(), &support::Unleased)
            .await
            .unwrap()
    }
}

fn admin(service: &Payment) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("{}{ADOPTION}", service.service))
        .header("x-jaypay-staff", ADMIN)
        .header("x-jaypay-staff-roles", "settlement-admin")
        .header("x-jaypay-staff-groups", "finance")
}

fn reasoned(mut body: Value) -> Value {
    body["reasonCode"] = json!("SYSTEM_FAULT");
    body["reason"] = json!("The database of money-service was restored from a backup");
    body["reference"] = json!("INCIDENT-748");
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_incarnation_is_adopted_under_a_stop_of_every_payout_and_pays_once_the_stop_is_lifted() {
    let mut restored = Restored::after_money_held(BALANCED).await;
    let paid = restored
        .service
        .paid(&restored.merchant().await, 9700)
        .await;
    restored.service.the_next_payout_day_begins().await;
    let before = restored.activation().await;
    restored.replace().await;
    assert_eq!(restored.run().await, SettlementRun::ControlUnread);
    restored.stopped(None, "stop-for-the-adoption").await;
    restored.money.reconciles().await;

    let adopted = restored.adopted().await;

    assert_eq!(adopted["outcome"], "ADOPTED");
    assert_eq!(adopted["from"], restored.from);
    assert_eq!(adopted["to"], restored.to);
    assert!(adopted["evidenceReadAt"].is_string(), "{adopted}");
    assert_eq!(adopted["blocks"][0]["cause"], "STAFF");
    assert_eq!(adopted["blocks"][0]["merchantId"], Value::Null);
    let mut expected = before;
    expected["incarnation"] = json!(restored.to);
    let kept = restored.activation().await;
    assert_eq!(kept, expected);
    let mut fields: Vec<&str> = kept
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(fields, FIELDS_OF_AN_ACTIVATION_OF_0_21_0);

    let now = restored.service.payout_stop().await;
    assert_eq!(now["control"]["read"], true);
    assert_eq!(now["control"]["incarnation"], restored.to);
    assert_eq!(now["newPayoutsStart"], false);
    assert_eq!(now["newPayoutsHeldBy"], "BLOCK");
    assert_eq!(restored.run().await, SettlementRun::PayoutsStopped);
    assert_eq!(
        restored.service.jaypay.payout_records(),
        Vec::<String>::new()
    );
    assert_eq!(restored.service.jaypay.sent(), Vec::<String>::new());

    let (status, lifted) = restored
        .manager(
            "/settlement/payout-stop/lift",
            reasoned(json!({
                "commandKey": "lift-after-the-adoption",
                "blockId": now["blockId"],
                "incarnation": now["control"]["incarnation"],
                "revision": now["control"]["revision"],
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    restored.service.settle_today().await;
    assert_eq!(
        restored.service.jaypay.sent(),
        [format!("{}:9700 SUCCEEDED", ACCOUNT.1)]
    );
    assert_eq!(restored.service.status_of(paid).await, "SETTLED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_before_the_adoption_opens_its_block_in_money_service() {
    let mut restored = Restored::after_money_held(BALANCED).await;
    let merchant = restored.merchant().await;
    restored.replace().await;

    restored.stopped(None, "stop-of-every-payout").await;
    restored.stopped(Some(&merchant), "stop-of-one").await;

    let open: Vec<(String, Option<String>)> = restored
        .money
        .open_blocks()
        .await
        .into_iter()
        .map(|(_, cause, merchant)| (cause, merchant))
        .collect();
    assert_eq!(
        open,
        [
            ("STAFF".to_owned(), None),
            ("STAFF".to_owned(), Some(merchant))
        ]
    );
    assert_eq!(restored.kept().await, restored.from);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_adopted_without_a_stop_of_every_payout_by_staff_or_an_answer_of_money() {
    let mut restored = Restored::after_money_held(BALANCED).await;
    let merchant = restored.merchant().await;
    restored.replace().await;
    restored.money.reconciles().await;
    restored.stopped(Some(&merchant), "stop-of-one").await;

    restored
        .refused(
            &restored.asked(),
            StatusCode::CONFLICT,
            "PAYOUTS_NOT_STOPPED_FOR_THE_ADOPTION",
        )
        .await;

    restored.money.the_ledger_is(false).await;
    restored.money.reconciles().await;
    assert!(
        restored
            .money
            .open_blocks()
            .await
            .iter()
            .any(|(_, cause, merchant)| cause != "STAFF" && merchant.is_none()),
        "the ledger opened no block of every payout"
    );
    restored
        .refused(
            &restored.asked(),
            StatusCode::CONFLICT,
            "PAYOUTS_NOT_STOPPED_FOR_THE_ADOPTION",
        )
        .await;

    restored.stopped(None, "stop-of-every-payout").await;
    restored
        .in_money("ALTER TABLE payout_control RENAME TO payout_control_away")
        .await;
    restored
        .refused(
            &restored.asked(),
            StatusCode::SERVICE_UNAVAILABLE,
            "PAYOUT_CONTROL_NOT_READ",
        )
        .await;
    restored
        .in_money("ALTER TABLE payout_control_away RENAME TO payout_control")
        .await;

    assert_eq!(restored.adopted().await["outcome"], "ADOPTED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_adopted_from_or_to_another_incarnation_or_before_a_reconciliation_of_it() {
    let mut restored = Restored::after_money_held(BALANCED).await;
    restored.replace().await;
    restored.stopped(None, "stop-of-every-payout").await;
    let another = uuid::Uuid::new_v4().to_string();

    let unread = restored
        .refused(
            &restored.asked(),
            StatusCode::CONFLICT,
            "NO_RECONCILIATION_OF_THE_INCARNATION",
        )
        .await;
    assert_eq!(unread["incarnation"], restored.to);
    restored.money.reconciles().await;

    let elsewhere = restored
        .refused(
            &reasoned(json!({"from": restored.from, "to": another})),
            StatusCode::CONFLICT,
            "NOT_THE_INCARNATION_OF_THE_CONTROL",
        )
        .await;
    assert_eq!(elsewhere["incarnation"], restored.to);
    let not_kept = restored
        .refused(
            &reasoned(json!({"from": another, "to": restored.to})),
            StatusCode::CONFLICT,
            "NOT_THE_INCARNATION_KEPT",
        )
        .await;
    assert_eq!(not_kept["incarnation"], restored.from);
    for unreadable in [
        json!({"to": restored.to}),
        json!({"from": restored.from}),
        json!({"from": restored.from, "to": "the-new-one"}),
        json!({"from": 7, "to": restored.to}),
    ] {
        restored
            .refused(
                &reasoned(unreadable),
                StatusCode::BAD_REQUEST,
                "INVALID_REQUEST",
            )
            .await;
    }
    restored
        .refused(
            &json!({"from": restored.from, "to": restored.to}),
            StatusCode::BAD_REQUEST,
            "REVIEW_REASON_REQUIRED",
        )
        .await;

    restored
        .in_money(
            "UPDATE payout_control SET enforced_since = NULL, evidence_max_age_seconds = NULL",
        )
        .await;
    restored
        .refused(
            &restored.asked(),
            StatusCode::CONFLICT,
            "PAYOUT_CONTROL_NOT_ENFORCED",
        )
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_of_a_merchant_that_the_restore_lost_is_put_back_before_the_adoption() {
    let mut restored = Restored::after_money_held(BALANCED).await;
    let merchant = restored.merchant().await;
    let other = restored
        .service
        .merchant_with_account("jaybank", "100-2")
        .await;
    let lost = restored
        .stopped(Some(&merchant), "stop-before-the-backup")
        .await;
    restored.run().await;
    let number: i64 = merchant.parse().unwrap();
    let read_before = restored.blocks_read().await;
    assert_eq!(read_before, [(lost["blockId"].as_i64().unwrap(), number)]);

    restored.in_money(BLOCKS_LOST_BY_THE_RESTORE).await;
    restored.replace().await;
    restored.stopped(None, "stop-of-every-payout").await;
    restored.stopped(Some(&other), "stop-of-another").await;
    restored.money.reconciles().await;

    let refused = restored
        .refused(
            &restored.asked(),
            StatusCode::CONFLICT,
            "STOPS_NOT_PUT_BACK",
        )
        .await;
    assert_eq!(refused["merchantIds"], json!([merchant]));
    assert_eq!(restored.blocks_read().await, read_before);

    let again = restored
        .stopped(Some(&format!("0{merchant}")), "stop-put-back")
        .await;
    assert_ne!(again["blockId"], lost["blockId"]);
    let adopted = restored.adopted().await;
    assert_eq!(adopted["outcome"], "ADOPTED");

    let record = restored.adoptions().await;
    assert_eq!(record.len(), 1, "{record:?}");
    assert_eq!(record[0]["staff"], ADMIN);
    let detail = &record[0]["detail"];
    assert_eq!(detail["from"], restored.from);
    assert_eq!(detail["to"], restored.to);
    assert_eq!(detail["reasonCode"], "SYSTEM_FAULT");
    assert_eq!(
        detail["reason"],
        "The database of money-service was restored from a backup"
    );
    assert_eq!(detail["reference"], "INCIDENT-748");
    assert_eq!(detail["revision"], adopted["revision"]);
    assert_eq!(detail["evidenceReadAt"], adopted["evidenceReadAt"]);
    assert_eq!(detail["blocks"].as_array().unwrap().len(), 3, "{detail}");
    assert_eq!(detail["blocksReadBefore"].as_array().unwrap().len(), 1);
    assert_eq!(detail["blocksReadBefore"][0]["blockId"], lost["blockId"]);
    assert_eq!(detail["blocksReadBefore"][0]["merchantId"], merchant);
    assert_eq!(detail["blocksReadBefore"][0]["cause"], "STAFF");

    restored.service.payout_stop().await;
    let mut read_after: Vec<i64> = restored
        .blocks_read()
        .await
        .into_iter()
        .map(|(_, merchant)| merchant)
        .collect();
    read_after.sort_unstable();
    let mut expected = [other.parse::<i64>().unwrap(), number];
    expected.sort_unstable();
    assert_eq!(read_after, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_adoption_asked_again_answers_the_first_one_and_keeps_one_record() {
    let restored = Restored::after_money_lost("SELECT 1").await;
    restored.stopped(None, "stop-of-every-payout").await;
    restored.money.reconciles().await;
    restored.adopted().await;

    let mut another = restored.asked();
    another["reason"] = json!("Asked again with other words");
    let (status, again) = restored.adopt(&another).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["outcome"], "ADOPTED_BEFORE");
    assert_eq!(again["from"], restored.from);
    assert_eq!(again["to"], restored.to);
    assert_eq!(again["adoptedBy"], ADMIN);
    assert!(again["adoptedAt"].is_string(), "{again}");
    let records = restored.adoptions().await;
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(
        records[0]["detail"]["reason"],
        "The database of money-service was restored from a backup"
    );

    restored
        .in_money("ALTER TABLE payout_control RENAME TO payout_control_away")
        .await;
    let (status, unasked) = restored.adopt(&restored.asked()).await;
    assert_eq!(status, StatusCode::OK, "{unasked}");
    assert_eq!(unasked["outcome"], "ADOPTED_BEFORE");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_adoptions_at_once_keep_one_record() {
    let restored = Restored::after_money_lost("SELECT 1").await;
    restored.stopped(None, "stop-of-every-payout").await;
    restored.money.reconciles().await;
    let mut held = restored.service.database.pool().begin().await.unwrap();
    sqlx::raw_sql("SELECT state FROM payout_authority FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let asked = restored.asked();
    let both: Vec<_> = (0..2)
        .map(|_| {
            let (service, asked) = (restored.service.clone(), asked.clone());
            tokio::spawn(async move { service.send_once(admin(&service).json(&asked)).await })
        })
        .collect();
    tokio::time::timeout(BOTH_WAIT_WITHIN, async {
        loop {
            let waiting: i64 = sqlx::query_scalar(ADOPTIONS_WAITING_FOR_THE_AUTHORITY)
                .fetch_one(restored.service.database.pool())
                .await
                .unwrap();
            if waiting == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both adoptions wait for the row of the authority");
    held.commit().await.unwrap();

    let mut outcomes = Vec::new();
    for asked in both {
        let (status, answer) = asked.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{answer}");
        outcomes.push(answer["outcome"].as_str().unwrap().to_owned());
    }
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["ADOPTED", "ADOPTED_BEFORE"]);
    assert_eq!(restored.adoptions().await.len(), 1);
    assert_eq!(restored.kept().await, restored.to);
}

#[tokio::test]
async fn a_database_that_adopted_no_control_adopts_none_by_the_request() {
    let service = Payment::before_the_handover().await;
    let asked = reasoned(json!({
        "from": uuid::Uuid::new_v4().to_string(),
        "to": uuid::Uuid::new_v4().to_string(),
    }));

    let (status, refused) = service.send_once(admin(&service).json(&asked)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(error(&refused), "NOTHING_ADOPTED_YET");
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_authority_change")
            .await,
        0
    );
}

#[tokio::test]
async fn only_an_admin_of_the_settlement_site_adopts_an_incarnation() {
    let service = Payment::before_the_handover().await;
    let asked = reasoned(json!({
        "from": uuid::Uuid::new_v4().to_string(),
        "to": uuid::Uuid::new_v4().to_string(),
    }));
    let sent = |headers: [(&'static str, &'static str); 2]| {
        let request = reqwest::Client::new()
            .post(format!("{}{ADOPTION}", service.service))
            .header("x-jaypay-staff-groups", "finance,risk")
            .json(&asked);
        headers.into_iter().fold(request, |request, (name, value)| {
            request.header(name, value)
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
        let (status, refused) = service.send_once(sent(headers)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(error(&refused), refusal);
    }
}
