use std::time::Duration;

use jaypay_common::{
    http_client::{HttpClient, Method, Url},
    jobs::{
        Begun, Definition, Ending, Every, HeldRun, Job, LastRun, LeasedRuns, OpenRun, Standing,
    },
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection, PgPool};
use tracing::{info, warn};

pub const JOB: &str = "designate-first-payout-accounts";
const ROUTE: &str = "/banking/payout-accounts/{merchantId}/designation";
const UNREACHABLE: &str = "NO_ANSWER";
const REFUSALS_THAT_STAY: [&str; 6] = [
    "BANK_ACCOUNT_HOLDER_MISMATCH",
    "BANK_ACCOUNT_SUSPENDED",
    "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK",
    "BANK_NAME_NOT_LISTED",
    "INVALID_BANK_ACCOUNT",
    "REGISTERED_ACCOUNT_NOT_FOUND",
];

const NEXT: &str = "SELECT merchant_id, first_payout_account.account_registration, source, business_number \
     FROM first_payout_account JOIN merchant_admission USING (merchant_id) \
     WHERE outcome IS NULL AND merchant_id > $1 ORDER BY merchant_id LIMIT 1";
const ANSWERED: &str = "UPDATE first_payout_account SET asked_at = clock_timestamp(), \
         asked_times = asked_times + 1, last_answer = $2, outcome = $3, \
         concluded_at = CASE WHEN $3::text IS NOT NULL THEN clock_timestamp() END \
     WHERE merchant_id = $1 AND outcome IS NULL";

#[derive(FromRow)]
struct Waiting {
    merchant_id: i64,
    account_registration: i64,
    source: String,
    business_number: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Asked<'a> {
    account_registration: String,
    holder_business_number: &'a str,
    source: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Designated {
    merchant_id: String,
    revision: i64,
}

#[derive(Deserialize)]
struct Refused {
    error: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Designated,
    Refused(String),
    AskAgain(String),
}

impl Answer {
    fn read(merchant_id: i64, status: StatusCode, body: &[u8]) -> Self {
        if status.is_success() {
            return match serde_json::from_slice::<Designated>(body) {
                Ok(now) if now.merchant_id == merchant_id.to_string() && now.revision > 0 => {
                    Self::Designated
                }
                _ => Self::AskAgain("UNREADABLE_ANSWER".to_owned()),
            };
        }
        match serde_json::from_slice::<Refused>(body) {
            Ok(refused) if REFUSALS_THAT_STAY.contains(&refused.error.as_str()) => {
                Self::Refused(refused.error)
            }
            _ => Self::AskAgain(format!("HTTP_{}", status.as_u16())),
        }
    }

    fn outcome(&self) -> Option<&'static str> {
        match self {
            Self::Designated => Some("DESIGNATED"),
            Self::Refused(_) => Some("REFUSED"),
            Self::AskAgain(_) => None,
        }
    }

    fn said(&self) -> Option<&str> {
        match self {
            Self::Designated => None,
            Self::Refused(why) | Self::AskAgain(why) => Some(why),
        }
    }
}

#[derive(Clone)]
pub struct FirstPayoutAccounts {
    pool: PgPool,
    client: HttpClient,
    banking: Url,
    runs: LeasedRuns,
}

impl FirstPayoutAccounts {
    pub fn new(
        pool: PgPool,
        client: HttpClient,
        banking: Url,
        instance: String,
        every: Every,
        lease: Duration,
    ) -> Self {
        Self {
            runs: LeasedRuns::new(pool.clone(), JOB, every, instance, lease),
            pool,
            client,
            banking,
        }
    }

    async fn asked(&self, waiting: &Waiting) -> Answer {
        let request = Asked {
            account_registration: waiting.account_registration.to_string(),
            holder_business_number: &waiting.business_number,
            source: &waiting.source,
        };
        match self
            .client
            .exchange(
                Method::POST,
                &self.banking,
                ROUTE,
                &[&waiting.merchant_id.to_string()],
                |builder| builder.json(&request),
            )
            .await
        {
            Ok(reply) => Answer::read(waiting.merchant_id, reply.status, &reply.body),
            Err(unanswered) => {
                warn!(merchant_id = waiting.merchant_id, error = %unanswered, "banking-service did not answer the first payout account of a merchant");
                Answer::AskAgain(UNREACHABLE.to_owned())
            }
        }
    }

    async fn work(&self, held: &HeldRun) -> Result<Option<Ending<'static>>, sqlx::Error> {
        let mut last = 0;
        let mut done = 0;
        loop {
            match self.runs.stop_asked_while_held(held, done).await? {
                None => return Ok(None),
                Some(true) => return Ok(Some(Ending::Stopped)),
                Some(false) => {}
            }
            let next: Option<Waiting> = sqlx::query_as(NEXT)
                .bind(last)
                .fetch_optional(&self.pool)
                .await?;
            let Some(waiting) = next else {
                return Ok(Some(Ending::Done));
            };
            last = waiting.merchant_id;
            let answer = self.asked(&waiting).await;
            sqlx::query(ANSWERED)
                .bind(waiting.merchant_id)
                .bind(answer.said())
                .bind(answer.outcome())
                .execute(&self.pool)
                .await?;
            done = u64::from(answer == Answer::Designated);
            info!(
                merchant_id = waiting.merchant_id,
                answer = ?answer,
                "Asked banking-service for the first payout account of merchant {}",
                waiting.merchant_id
            );
        }
    }

    pub async fn turn(&self) -> Result<bool, sqlx::Error> {
        let Some(held) = self.runs.take().await? else {
            return Ok(false);
        };
        match self.work(&held).await {
            Ok(Some(ending)) => self.runs.end(&held, ending).await?,
            Ok(None) => warn!(
                run = held.run_id,
                "Lost the lease of a run that designates first payout accounts, so the look after it goes on"
            ),
            Err(failure) => {
                self.runs.end(&held, Ending::Failed("STORE_FAILED")).await?;
                return Err(failure);
            }
        }
        Ok(true)
    }
}

impl Job for FirstPayoutAccounts {
    fn definition(&self) -> Definition {
        Definition {
            name: JOB,
            schedule: self.runs.every(),
        }
    }

    async fn standing(&self, holding_the_job: &mut PgConnection) -> Result<Standing, sqlx::Error> {
        self.runs.standing(holding_the_job).await
    }

    async fn begin(
        &self,
        holding_the_job: &mut PgConnection,
        begun: Begun,
    ) -> Result<bool, sqlx::Error> {
        self.runs.begin(holding_the_job, begun).await
    }

    async fn ask_to_stop(
        &self,
        holding_the_job: &mut PgConnection,
        change: i64,
    ) -> Result<(), sqlx::Error> {
        self.runs.ask_to_stop(holding_the_job, change).await
    }

    async fn turn(&self) -> Result<(), sqlx::Error> {
        FirstPayoutAccounts::turn(self).await.map(|_| ())
    }

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        self.runs.open_run(reading).await
    }

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        self.runs.last_run(reading).await
    }
}
