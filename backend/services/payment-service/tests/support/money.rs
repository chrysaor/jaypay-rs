use std::{sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{approval::Tiers, database::Database, http_client::Url, metrics::Metrics};
use money_service::{
    ASKED_RECONCILIATIONS, DEADLINE_ATTEMPTS, Reconciliations, Settings,
    adapter::web::{payout_control_routes, payout_ledger_lift_routes},
    application::{AskedReads, Freshness, ReconciliationTiming},
};
use payment_service::{Payments, domain::PayoutAuthorityState};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use tokio::{sync::Mutex, time::Instant};
use uuid::Uuid;

use super::Postgres;

pub const NOWHERE: &str = "http://127.0.0.1:9";
const AN_HOUR: Duration = Duration::from_secs(60 * 60);
const RUN_ENDS_WITHIN: Duration = Duration::from_secs(20);

pub const EMPTY: &str = "SELECT 1";

pub const BALANCED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('balanced', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('balanced', 'BANK', '', 1, 'KRW'), ('balanced', 'FEE_REVENUE', '', -1, 'KRW')";

pub const LOPSIDED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('lopsided', 'BANK', '', 1, 'KRW')";

const LOPSIDED_NO_LONGER: &str = "\
DELETE FROM ledger_line WHERE entry_key = 'lopsided'; \
DELETE FROM ledger_entry WHERE entry_key = 'lopsided'";

const NO_BLOCK: i64 = 0;
const THE_RELEASE_BEFORE: i64 = 69;
const USED_BY_THE_RELEASE_BEFORE: &str = "\
INSERT INTO ledger_reconciliation_run \
  (reason, algorithm_version, instance, outcome, result, started_at, deadline_at, ended_at, failure) \
VALUES ('ON_DEMAND', 3, 'of the release before', 'FAILED', 'INCOMPLETE', \
  now() - interval '2 hours', now() - interval '1 hour', now() - interval '1 hour', \
  'The release before ran it')";

pub struct Money {
    pub database: Database,
    reconciliations: Arc<Reconciliations>,
    lopsided: Mutex<bool>,
}

pub fn settings(membership: Url) -> Settings {
    Settings {
        membership,
        banking: Url::parse(NOWHERE).unwrap(),
        request_timeout: Duration::from_secs(5),
        recharge: Default::default(),
        deadline_attempts: DEADLINE_ATTEMPTS,
        tiers: Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
        approval_waits_at_most: Duration::from_secs(7 * 24 * 60 * 60),
        holds_open: true,
        top_ups_open: true,
        starts_top_ups: true,
        compares_bank_balances: true,
        failpoints: Arc::default(),
    }
}

impl Money {
    pub async fn beside(postgres: &Postgres, ledger: &'static str) -> Self {
        Self::beside_after(postgres, ledger, None).await
    }

    pub async fn used_before_the_handover(postgres: &Postgres, ledger: &'static str) -> Self {
        Self::beside_after(postgres, ledger, Some(USED_BY_THE_RELEASE_BEFORE)).await
    }

    async fn beside_after(
        postgres: &Postgres,
        ledger: &'static str,
        used_by_the_release_before: Option<&'static str>,
    ) -> Self {
        sqlx::raw_sql("CREATE DATABASE money")
            .execute(postgres.database().await.pool())
            .await
            .unwrap();
        let url = postgres.url.replace("/payment", "/money");
        let database = Database::connect(&url, None, &Metrics::default())
            .await
            .unwrap();
        sqlx::raw_sql("CREATE ROLE money_service NOLOGIN")
            .execute(database.pool())
            .await
            .unwrap();
        if let Some(used) = used_by_the_release_before {
            let mut alone = PgConnection::connect(&url).await.unwrap();
            money_service::adapter::persistence::migrations()
                .run_to(THE_RELEASE_BEFORE, &mut alone)
                .await
                .unwrap();
            sqlx::raw_sql(used).execute(&mut alone).await.unwrap();
        }
        database
            .migrate(money_service::adapter::persistence::migrations())
            .await
            .unwrap();
        sqlx::raw_sql(ledger)
            .execute(database.pool())
            .await
            .unwrap();
        let timing = ReconciliationTiming {
            every: AN_HOUR,
            scheduled_budget: Duration::from_secs(5),
            on_demand_budget: Duration::from_secs(5),
            abandoned_after: Duration::from_millis(200),
            asked: AskedReads {
                spacing: Duration::ZERO,
                ..ASKED_RECONCILIATIONS
            },
        };
        let reconciliations = Arc::new(money_service::reconciliations(
            &database,
            &settings(Url::parse(NOWHERE).unwrap()),
            &Metrics::default(),
            "beside-payment",
            2,
            timing,
        ));
        Self {
            database,
            reconciliations,
            lopsided: Mutex::new(false),
        }
    }

    pub fn reconciliations(&self) -> Arc<Reconciliations> {
        self.reconciliations.clone()
    }

    pub fn routes(&self) -> Router {
        payout_control_routes(self.database.pool().clone())
            .merge(payout_ledger_lift_routes(self.reconciliations()))
    }

    pub async fn scalar(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    pub async fn the_ledger_is(&self, balanced: bool) {
        let mut lopsided = self.lopsided.lock().await;
        if *lopsided == balanced {
            sqlx::raw_sql(if balanced {
                LOPSIDED_NO_LONGER
            } else {
                LOPSIDED
            })
            .execute(self.database.pool())
            .await
            .unwrap();
            *lopsided = !balanced;
        }
    }

    pub async fn reconciles(&self) {
        self.reconciliations
            .read_now(
                Freshness::Shared,
                (Instant::now() + RUN_ENDS_WITHIN).into_std(),
            )
            .await
            .unwrap();
    }

    pub async fn open_blocks(&self) -> Vec<(String, String, Option<String>)> {
        sqlx::query_as(
            "SELECT scope, cause, merchant_id FROM payout_block WHERE closed_at IS NULL \
             ORDER BY block_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    pub async fn stops_nothing(&self) {
        self.the_ledger_is(true).await;
        sqlx::raw_sql("TRUNCATE payout_block, payout_block_event, payout_control_command CASCADE")
            .execute(self.database.pool())
            .await
            .unwrap();
        self.reconciles().await;
    }

    pub async fn naming_the_block(&self, mut body: Value) -> Value {
        let merchant = body["merchantId"].as_str().map(str::to_owned);
        let (incarnation, revision, block): (String, i64, Option<i64>) = sqlx::query_as(
            "SELECT incarnation::text, revision, \
               (SELECT block_id FROM payout_block WHERE closed_at IS NULL \
                  AND merchant_id IS NOT DISTINCT FROM $1 ORDER BY cause = 'STAFF' DESC LIMIT 1) \
             FROM payout_control",
        )
        .bind(merchant)
        .fetch_one(self.database.pool())
        .await
        .unwrap();
        body["commandKey"] = json!(format!("lift-{}", Uuid::new_v4()));
        body["blockId"] = json!(block.unwrap_or(NO_BLOCK));
        body["incarnation"] = json!(incarnation);
        body["revision"] = json!(revision);
        body
    }

    pub async fn is_adopted_by(&self, payments: &Payments, payment: &Database) {
        self.reconciles().await;
        let authority = payments.authority_after_its_first_control().await.unwrap();
        assert_eq!(
            (
                authority.state,
                authority.activation.map(|kept| kept.run_id)
            ),
            (PayoutAuthorityState::Money, Some(0)),
            "the payout control of a new database was not adopted"
        );
        sqlx::query("UPDATE refund_line_authority SET mode = 'LEDGER', activated_at = now()")
            .execute(payment.pool())
            .await
            .unwrap();
    }
}
