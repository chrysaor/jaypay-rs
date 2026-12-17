use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use jaypay_common::{
    instant,
    metrics::{Gauge, Metrics},
};
use outlast::outbox::BoxError;
use outlast::saga::Saga;
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use tokio::time::sleep;
use tracing::{error, info, warn};

use super::{
    history::Listed,
    ledger::{Ledger, OnTheLedger},
    money::{
        DRAIN_VERSION, Drain, LEGACY_TOP_UP, MoneyService, OTHER_CHANGE, OldTopUp,
        retired_on_every_page,
    },
    old_top_ups::FINISHED_IN_THIS_VERSION,
    top_up::{Stage, TopUp, TopUpState},
};

pub const DIFFERENCES: &str = "jaypay_wallet_handover_differences";
pub const DIFFERENCES_HELP: &str = "Top-ups that the newest finished comparison of the handover found different between wallet-service and money-service, 0 when it found none or none finished yet";
pub const COMPARISON_AGE: &str = "jaypay_wallet_handover_comparison_age_seconds";
pub const COMPARISON_AGE_HELP: &str = "Seconds since the newest comparison of the handover that finished, or since the oldest one that failed when none finished, 0 when the copy of the old top-ups is finished and was compared after that";
pub const COMPARISONS_SHOWN: i64 = 24;
pub const DIFFERENCES_SHOWN: i64 = 200;
const LOOK_FOR_A_DUE_COMPARISON_EVERY: Duration = Duration::from_secs(60);
const COMPARISON_TAKES_AT_MOST: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    OnlyOnTheLedger,
    OnlyInWalletService,
    TopUpDiffers,
    RunByBoth,
    OldTopUpNotCopied,
    OldTopUpDiffers,
    CopiedNotInMoneyService,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::OnlyOnTheLedger => "ONLY_ON_THE_LEDGER",
            Self::OnlyInWalletService => "ONLY_IN_WALLET_SERVICE",
            Self::TopUpDiffers => "TOP_UP_DIFFERS",
            Self::RunByBoth => "RUN_BY_BOTH",
            Self::OldTopUpNotCopied => "OLD_TOP_UP_NOT_COPIED",
            Self::OldTopUpDiffers => "OLD_TOP_UP_DIFFERS",
            Self::CopiedNotInMoneyService => "COPIED_NOT_IN_MONEY_SERVICE",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    pub request_id: String,
    pub kind: Kind,
    pub wallet_service: Option<String>,
    pub money_service: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certifiable {
    pub retirement_id: String,
    pub revision: i64,
    pub finished_at: OffsetDateTime,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compared {
    pub certifiable: Option<Certifiable>,
    pub copy_finished: bool,
    pub compared: i64,
    pub in_flight: i64,
    pub money_service_left: Option<Drain>,
    pub ledger_refused: i64,
    pub old_top_ups: i64,
    pub old_top_ups_not_copied_yet: i64,
    pub succeeded: i64,
    pub succeeded_amount: i64,
    pub credited: i64,
    pub credited_amount: i64,
    pub waiting_for_a_person: i64,
    pub waiting_for_a_person_amount: i64,
    pub held: i64,
    pub held_amount: i64,
    pub differences: Vec<Difference>,
}

#[derive(FromRow)]
struct CopySeen {
    finished: bool,
    revision: i64,
    finished_at: Option<OffsetDateTime>,
    certified: bool,
}

#[derive(FromRow)]
struct Certified {
    retirement_id: String,
    certified_at: OffsetDateTime,
    final_comparison_id: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Certification {
    retirement_id: String,
    certified_at: String,
    final_comparison_id: i64,
}

#[derive(FromRow)]
struct Kept {
    request_id: String,
    membership_id: String,
    amount: i64,
    copied_status: Option<String>,
    state: Option<Value>,
    ended: Option<bool>,
}

enum Here {
    Running,
    LedgerRefused,
    Ended {
        member: String,
        amount: i64,
        status: Listed,
    },
    Copied {
        member: String,
        amount: i64,
        status: Option<Listed>,
    },
}

impl Kept {
    fn here(self) -> Result<Here, BoxError> {
        let Some(state) = self.state else {
            return Ok(Here::Copied {
                member: self.membership_id,
                amount: self.amount,
                status: self.copied_status.as_deref().and_then(Listed::named),
            });
        };
        let TopUpState { order, stage } = serde_json::from_value(state)?;
        Ok(match stage {
            Stage::LedgerRefused { .. } => Here::LedgerRefused,
            _ if self.ended != Some(true) => Here::Running,
            stage => Here::Ended {
                member: order.member,
                amount: order.amount,
                status: Listed::of(&stage),
            },
        })
    }
}

fn expected(member: &str, amount: i64, status: Listed) -> String {
    let (credited, held) = match status {
        Listed::Succeeded => (amount, 0),
        Listed::RollbackUnconfirmed | Listed::ChargeRefusedButMoved => (0, amount),
        Listed::Pending | Listed::Failed => (0, 0),
    };
    written(member, amount, status.name(), credited, held)
}

fn written(member: &str, amount: i64, status: &str, credited: i64, held: i64) -> String {
    format!("member {member}, amount {amount}, status {status}, credited {credited}, held {held}")
}

fn on_the_ledger(top_up: &OnTheLedger) -> String {
    written(
        &top_up.membership_id,
        top_up.amount,
        &top_up.status,
        top_up.credited,
        top_up.held,
    )
}

fn copied(member: &str, amount: i64, status: Option<Listed>) -> String {
    format!(
        "member {member}, amount {amount}, status {}",
        status.map_or("none", Listed::name)
    )
}

fn old(top_up: &OldTopUp) -> String {
    copied(&top_up.member, top_up.amount, Some(top_up.status))
}

#[derive(Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct DifferenceFound {
    request_id: String,
    kind: String,
    wallet_service: Option<String>,
    money_service: Option<String>,
}

#[derive(FromRow)]
struct Run {
    comparison_id: i64,
    asked_by: Option<String>,
    started_at: OffsetDateTime,
    ended_at: Option<OffsetDateTime>,
    failure: Option<String>,
    copy_finished: Option<bool>,
    compared: Option<i64>,
    in_flight: Option<i64>,
    ledger_refused: Option<i64>,
    old_top_ups: Option<i64>,
    old_top_ups_not_copied_yet: Option<i64>,
    succeeded: Option<i64>,
    succeeded_amount: Option<i64>,
    credited: Option<i64>,
    credited_amount: Option<i64>,
    waiting_for_a_person: Option<i64>,
    waiting_for_a_person_amount: Option<i64>,
    held: Option<i64>,
    held_amount: Option<i64>,
    differences: Option<i64>,
    money_service_drained: Option<bool>,
    money_service_left: Option<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonShown {
    comparison_id: i64,
    asked_by: Option<String>,
    started_at: String,
    ended_at: Option<String>,
    failure: Option<String>,
    copy_finished: Option<bool>,
    compared: Option<i64>,
    in_flight: Option<i64>,
    ledger_refused: Option<i64>,
    old_top_ups: Option<i64>,
    old_top_ups_not_copied_yet: Option<i64>,
    succeeded: Option<i64>,
    succeeded_amount: Option<i64>,
    credited: Option<i64>,
    credited_amount: Option<i64>,
    waiting_for_a_person: Option<i64>,
    waiting_for_a_person_amount: Option<i64>,
    held: Option<i64>,
    held_amount: Option<i64>,
    differences: Option<i64>,
    money_service_drained: Option<bool>,
    money_service_left: Option<Value>,
    found: Vec<DifferenceFound>,
}

#[derive(Clone)]
pub struct ComparisonGauges {
    differences: Gauge,
    age: Gauge,
}

impl ComparisonGauges {
    pub fn new(metrics: &Metrics) -> Self {
        Self {
            differences: metrics.gauge(DIFFERENCES, DIFFERENCES_HELP),
            age: metrics.gauge(COMPARISON_AGE, COMPARISON_AGE_HELP),
        }
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let (differences, age): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT coalesce((SELECT differences FROM handover_comparison \
                 WHERE ended_at IS NOT NULL AND failure IS NULL ORDER BY comparison_id DESC LIMIT 1), 0)::bigint, \
             CASE WHEN {FINISHED_IN_THIS_VERSION} AND EXISTS (SELECT 1 FROM handover_comparison \
                 WHERE failure IS NULL AND ended_at IS NOT NULL AND started_at >= copy.finished_at) THEN 0 \
             ELSE coalesce(extract(epoch FROM now() - coalesce( \
                 (SELECT max(ended_at) FROM handover_comparison WHERE failure IS NULL AND ended_at IS NOT NULL), \
                 (SELECT min(started_at) FROM handover_comparison))), 0) END::bigint \
             FROM old_top_up_copy copy"
        )))
        .bind(DRAIN_VERSION)
        .fetch_one(pool)
        .await?;
        self.differences.set(differences);
        self.age.set(age);
        Ok(())
    }
}

#[derive(Clone)]
pub struct Handover {
    pool: PgPool,
    ledger: Ledger,
    money: MoneyService,
    confirm_after: Duration,
}

impl Handover {
    pub fn new(pool: PgPool, ledger: Ledger, money: MoneyService, confirm_after: Duration) -> Self {
        Self {
            pool,
            ledger,
            money,
            confirm_after,
        }
    }

    async fn kept(&self, only: Option<&str>) -> Result<Vec<Kept>, sqlx::Error> {
        sqlx::query_as(
            "SELECT top_up.request_id, top_up.membership_id, top_up.amount, top_up.copied_status, saga.state, \
             saga.ended_at IS NOT NULL AS ended \
             FROM top_up LEFT JOIN outlast_saga saga ON saga.kind = $1 AND saga.id = top_up.request_id \
             WHERE $2::text IS NULL OR top_up.request_id = $2 \
             UNION ALL \
             SELECT saga.id, saga.state -> 'order' ->> 'member', (saga.state -> 'order' ->> 'amount')::bigint, NULL, saga.state, \
             saga.ended_at IS NOT NULL \
             FROM outlast_saga saga WHERE saga.kind = $1 AND ($2::text IS NULL OR saga.id = $2) \
             AND NOT EXISTS (SELECT 1 FROM top_up WHERE top_up.request_id = saga.id)",
        )
        .bind(TopUp::KIND)
        .bind(only)
        .fetch_all(&self.pool)
        .await
    }

    async fn here(&self, request_id: &str) -> Result<Option<Here>, BoxError> {
        self.kept(Some(request_id))
            .await?
            .into_iter()
            .next()
            .map(Kept::here)
            .transpose()
    }

    fn with_the_ledger(
        request_id: &str,
        here: Option<&Here>,
        ledger: Option<&OnTheLedger>,
    ) -> Option<Difference> {
        let difference = |kind, wallet_service: Option<String>| Difference {
            request_id: request_id.to_owned(),
            kind,
            wallet_service,
            money_service: ledger.map(on_the_ledger),
        };
        match (here, ledger) {
            (Some(Here::Running | Here::LedgerRefused), _) | (None, None) => None,
            (
                Some(Here::Ended {
                    member,
                    amount,
                    status,
                }),
                Some(ledger),
            ) => {
                let expected = expected(member, *amount, *status);
                (expected != on_the_ledger(ledger))
                    .then(|| difference(Kind::TopUpDiffers, Some(expected)))
            }
            (
                Some(Here::Ended {
                    member,
                    amount,
                    status,
                }),
                None,
            ) => Some(difference(
                Kind::OnlyInWalletService,
                Some(expected(member, *amount, *status)),
            )),
            (
                Some(Here::Copied {
                    member,
                    amount,
                    status,
                }),
                Some(_),
            ) => Some(difference(
                Kind::OnlyOnTheLedger,
                Some(copied(member, *amount, *status)),
            )),
            (Some(Here::Copied { .. }), None) => None,
            (None, Some(_)) => Some(difference(Kind::OnlyOnTheLedger, None)),
        }
    }

    fn copied_alone(
        request_id: &str,
        here: Option<&Here>,
        copy_finished: bool,
    ) -> Option<Difference> {
        match here {
            Some(Here::Copied {
                member,
                amount,
                status,
            }) if copy_finished => Some(Difference {
                request_id: request_id.to_owned(),
                kind: Kind::CopiedNotInMoneyService,
                wallet_service: Some(copied(member, *amount, *status)),
                money_service: None,
            }),
            _ => None,
        }
    }

    fn with_the_old(
        here: Option<&Here>,
        old_top_up: &OldTopUp,
        copy_finished: bool,
    ) -> Option<Difference> {
        let difference = |kind, wallet_service: Option<String>| Difference {
            request_id: old_top_up.request_id.clone(),
            kind,
            wallet_service,
            money_service: Some(old(old_top_up)),
        };
        match here {
            None => copy_finished.then(|| difference(Kind::OldTopUpNotCopied, None)),
            Some(Here::Running | Here::LedgerRefused) => Some(difference(Kind::RunByBoth, None)),
            Some(Here::Ended {
                member,
                amount,
                status,
            }) => Some(difference(
                Kind::RunByBoth,
                Some(expected(member, *amount, *status)),
            )),
            Some(Here::Copied {
                member,
                amount,
                status,
            }) => {
                let same_order = (member, amount) == (&old_top_up.member, &old_top_up.amount);
                let behind = *status != Some(old_top_up.status)
                    && !copy_finished
                    && !status.is_some_and(Listed::settled);
                let same = same_order && (*status == Some(old_top_up.status) || behind);
                (!same).then(|| {
                    difference(
                        Kind::OldTopUpDiffers,
                        Some(copied(member, *amount, *status)),
                    )
                })
            }
        }
    }

    async fn confirmed(
        &self,
        suspected: Vec<Difference>,
        copy_finished: bool,
    ) -> Result<Vec<Difference>, BoxError> {
        if suspected.is_empty() {
            return Ok(suspected);
        }
        sleep(self.confirm_after).await;
        let mut confirmed = Vec::new();
        for difference in suspected {
            let here = self.here(&difference.request_id).await?;
            let again = match difference.kind {
                Kind::OnlyOnTheLedger | Kind::OnlyInWalletService | Kind::TopUpDiffers => {
                    let ledger = self.ledger.listed(&difference.request_id).await?;
                    Self::with_the_ledger(&difference.request_id, here.as_ref(), ledger.as_ref())
                }
                Kind::RunByBoth
                | Kind::OldTopUpNotCopied
                | Kind::OldTopUpDiffers
                | Kind::CopiedNotInMoneyService => {
                    match self.money.one(&difference.request_id).await?.top_up {
                        Some(old) => Self::with_the_old(here.as_ref(), &old, copy_finished),
                        None => {
                            Self::copied_alone(&difference.request_id, here.as_ref(), copy_finished)
                        }
                    }
                }
            };
            confirmed.extend(again);
        }
        Ok(confirmed)
    }

    async fn copy_seen(&self) -> Result<CopySeen, sqlx::Error> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT coalesce({FINISHED_IN_THIS_VERSION}, false) AS finished, copy.revision, copy.finished_at, \
             copy.certified_at IS NOT NULL AS certified FROM old_top_up_copy copy"
        )))
        .bind(DRAIN_VERSION)
        .fetch_one(&self.pool)
        .await
    }

    async fn the_lists_differ_only_by_direct_credits(
        &self,
        listed_by_money_service: &HashSet<&str>,
    ) -> Result<bool, BoxError> {
        let mut legacy = HashSet::new();
        let mut after: Option<String> = None;
        loop {
            let (listed, next) = self.money.legacy_after(after.as_deref()).await?;
            for top_up in listed {
                if !top_up.proven(LEGACY_TOP_UP)
                    || !listed_by_money_service.contains(top_up.request_id.as_str())
                {
                    info!(
                        request_id = top_up.request_id,
                        used_as = top_up.used_as,
                        problems = ?top_up.problems,
                        "The copy of the old top-ups is not certified, because the ledger lists an old top-up that money-service does not list as one or cannot tell what it is"
                    );
                    return Ok(false);
                }
                legacy.insert(top_up.request_id);
            }
            match next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        for request_id in listed_by_money_service {
            if legacy.contains(*request_id) {
                continue;
            }
            let used = self.money.used_as(request_id).await?;
            if !used.proven(OTHER_CHANGE) {
                info!(
                    request_id,
                    used_as = used.used_as,
                    problems = ?used.problems,
                    "The copy of the old top-ups is not certified, because money-service lists an old top-up that the ledger neither lists nor proves a direct credit"
                );
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub async fn compare(&self) -> Result<Compared, BoxError> {
        let seen = self.copy_seen().await?;
        let copy_finished = seen.finished;
        let on_the_ledger = self.ledger.top_ups().await?;
        let mut old_top_ups = Vec::new();
        let mut after: Option<String> = None;
        let mut left_on_each_page = Vec::new();
        let mut retired_on_each_page = Vec::new();
        loop {
            let read = self.money.after(None, after.as_deref()).await?;
            left_on_each_page.push(read.money_service_left);
            retired_on_each_page.push(read.money_service_retired_as);
            old_top_ups.extend(read.top_ups);
            match read.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let mut here = HashMap::new();
        let mut copied_here = HashSet::new();
        for kept in self.kept(None).await? {
            if kept.copied_status.is_some() {
                copied_here.insert(kept.request_id.clone());
            }
            here.insert(kept.request_id.clone(), kept.here()?);
        }
        let mut compared = Compared {
            copy_finished,
            old_top_ups: old_top_ups.len() as i64,
            money_service_left: Drain::of_every_page(&left_on_each_page),
            ..Compared::default()
        };
        let listed_by_money_service: HashSet<&str> = old_top_ups
            .iter()
            .map(|old_top_up| old_top_up.request_id.as_str())
            .collect();
        let mut suspected = Vec::new();
        for (request_id, kept) in &here {
            match kept {
                Here::Running => compared.in_flight += 1,
                Here::LedgerRefused => compared.ledger_refused += 1,
                Here::Copied { .. } => {
                    if !listed_by_money_service.contains(request_id.as_str()) {
                        suspected.extend(Self::copied_alone(request_id, Some(kept), copy_finished));
                    }
                }
                Here::Ended { amount, status, .. } => {
                    compared.compared += 1;
                    match status {
                        Listed::Succeeded => {
                            compared.succeeded += 1;
                            compared.succeeded_amount += amount;
                        }
                        Listed::RollbackUnconfirmed | Listed::ChargeRefusedButMoved => {
                            compared.waiting_for_a_person += 1;
                            compared.waiting_for_a_person_amount += amount;
                        }
                        Listed::Pending | Listed::Failed => {}
                    }
                    if !on_the_ledger
                        .iter()
                        .any(|ledger| &ledger.request_id == request_id)
                    {
                        suspected.extend(Self::with_the_ledger(request_id, Some(kept), None));
                    }
                }
            }
        }
        for ledger in &on_the_ledger {
            if ledger.credited > 0 {
                compared.credited += 1;
                compared.credited_amount += ledger.credited;
            }
            if ledger.held > 0 {
                compared.held += 1;
                compared.held_amount += ledger.held;
            }
            suspected.extend(Self::with_the_ledger(
                &ledger.request_id,
                here.get(&ledger.request_id),
                Some(ledger),
            ));
        }
        for old_top_up in &old_top_ups {
            let kept = here.get(&old_top_up.request_id);
            if kept.is_none() && !copy_finished {
                compared.old_top_ups_not_copied_yet += 1;
            }
            suspected.extend(Self::with_the_old(kept, old_top_up, copy_finished));
        }
        let confirmed = self.confirmed(suspected, copy_finished).await?;
        compared.differences = confirmed;
        compared
            .differences
            .sort_by(|one, other| one.request_id.cmp(&other.request_id));
        let legacy_differences = compared
            .differences
            .iter()
            .filter(|difference| {
                listed_by_money_service.contains(difference.request_id.as_str())
                    || copied_here.contains(&difference.request_id)
            })
            .count();
        let retired_as = retired_on_every_page(&retired_on_each_page);
        if let (Some(retirement_id), Some(finished_at)) = (retired_as, seen.finished_at)
            && copy_finished
            && !seen.certified
            && legacy_differences == 0
            && compared.money_service_left.is_some_and(Drain::is_drained)
            && self
                .the_lists_differ_only_by_direct_credits(&listed_by_money_service)
                .await?
            && self.money.retired_as().await?.as_deref() == Some(retirement_id.as_str())
        {
            compared.certifiable = Some(Certifiable {
                retirement_id,
                revision: seen.revision,
                finished_at,
            });
        }
        Ok(compared)
    }

    pub async fn certification(&self) -> Result<Option<Certification>, sqlx::Error> {
        let kept: Option<Certified> = sqlx::query_as(
            "SELECT retirement_id::text AS retirement_id, certified_at, final_comparison_id \
             FROM old_top_up_copy WHERE certified_at IS NOT NULL",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(kept.map(|kept| Certification {
            retirement_id: kept.retirement_id,
            certified_at: instant::text(kept.certified_at),
            final_comparison_id: kept.final_comparison_id,
        }))
    }

    pub async fn begin(&self, asked_by: Option<&str>) -> Result<i64, sqlx::Error> {
        let left: Vec<i64> = sqlx::query_scalar(
            "UPDATE handover_comparison SET ended_at = now(), failure = $2 \
             WHERE ended_at IS NULL AND started_at <= now() - make_interval(secs => $1) RETURNING comparison_id",
        )
        .bind(COMPARISON_TAKES_AT_MOST.as_secs_f64())
        .bind(format!(
            "The comparison did not end within {} seconds",
            COMPARISON_TAKES_AT_MOST.as_secs()
        ))
        .fetch_all(&self.pool)
        .await?;
        for comparison_id in left {
            warn!(
                comparison_id,
                "A comparison of the handover never ended, so it is recorded as failed"
            );
        }
        sqlx::query_scalar(
            "INSERT INTO handover_comparison (asked_by) VALUES ($1) RETURNING comparison_id",
        )
        .bind(asked_by)
        .fetch_one(&self.pool)
        .await
    }

    async fn failed(&self, comparison_id: i64, failure: String) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE handover_comparison SET ended_at = now(), failure = $2 \
             WHERE comparison_id = $1 AND ended_at IS NULL",
        )
        .bind(comparison_id)
        .bind(failure)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn finish(&self, comparison_id: i64) -> Result<(), sqlx::Error> {
        let compared = match self.compare().await {
            Ok(compared) => compared,
            Err(failure) => {
                warn!(comparison_id, %failure, "Could not compare the top-ups of wallet-service with money-service");
                return self.failed(comparison_id, failure.to_string()).await;
            }
        };
        if let Err(failure) = self.keep(comparison_id, &compared).await {
            warn!(comparison_id, %failure, "Could not keep a comparison of the top-ups of wallet-service with money-service");
            return self
                .failed(
                    comparison_id,
                    format!("The comparison was not kept: {failure}"),
                )
                .await;
        }
        for difference in &compared.differences {
            error!(
                comparison_id,
                request_id = difference.request_id,
                kind = difference.kind.name(),
                wallet_service = difference.wallet_service,
                money_service = difference.money_service,
                "A top-up differs between wallet-service and money-service"
            );
        }
        info!(
            comparison_id,
            compared = compared.compared,
            in_flight = compared.in_flight,
            money_service_drained = compared.money_service_left.map(|left| left.drained),
            old_top_ups = compared.old_top_ups,
            succeeded_amount = compared.succeeded_amount,
            credited_amount = compared.credited_amount,
            waiting_for_a_person_amount = compared.waiting_for_a_person_amount,
            held_amount = compared.held_amount,
            differences = compared.differences.len(),
            "Compared the top-ups of wallet-service with the ledger and the top-ups money-service started"
        );
        Ok(())
    }

    pub async fn run(&self, asked_by: Option<&str>) -> Result<i64, sqlx::Error> {
        let comparison_id = self.begin(asked_by).await?;
        self.finish(comparison_id).await?;
        Ok(comparison_id)
    }

    async fn keep(&self, comparison_id: i64, compared: &Compared) -> Result<(), sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        for difference in &compared.differences {
            sqlx::query(
                "INSERT INTO handover_difference (comparison_id, request_id, kind, wallet_service, money_service) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
            )
            .bind(comparison_id)
            .bind(&difference.request_id)
            .bind(difference.kind.name())
            .bind(&difference.wallet_service)
            .bind(&difference.money_service)
            .execute(&mut *transaction)
            .await?;
        }
        let ended = sqlx::query(
            "UPDATE handover_comparison SET ended_at = now(), copy_finished = $2, compared = $3, in_flight = $4, \
             ledger_refused = $5, old_top_ups = $6, old_top_ups_not_copied_yet = $7, succeeded = $8, succeeded_amount = $9, \
             credited = $10, credited_amount = $11, waiting_for_a_person = $12, waiting_for_a_person_amount = $13, \
             held = $14, held_amount = $15, differences = $16, money_service_drained = $17, money_service_left = $18 \
             WHERE comparison_id = $1 AND ended_at IS NULL",
        )
        .bind(comparison_id)
        .bind(compared.copy_finished)
        .bind(compared.compared)
        .bind(compared.in_flight)
        .bind(compared.ledger_refused)
        .bind(compared.old_top_ups)
        .bind(compared.old_top_ups_not_copied_yet)
        .bind(compared.succeeded)
        .bind(compared.succeeded_amount)
        .bind(compared.credited)
        .bind(compared.credited_amount)
        .bind(compared.waiting_for_a_person)
        .bind(compared.waiting_for_a_person_amount)
        .bind(compared.held)
        .bind(compared.held_amount)
        .bind(compared.differences.len() as i64)
        .bind(compared.money_service_left.map(|left| left.drained))
        .bind(compared.money_service_left.map(sqlx::types::Json))
        .execute(&mut *transaction)
        .await?
        .rows_affected();
        if ended == 0 {
            return Err(sqlx::Error::RowNotFound);
        }
        if let Some(certifiable) = &compared.certifiable {
            let certified = sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE old_top_up_copy copy SET retirement_id = $1::uuid, certified_at = now(), \
                 final_comparison_id = $2, revision = copy.revision + 1 \
                 WHERE copy.certified_at IS NULL AND copy.revision = $3 AND copy.finished_at = $4 \
                 AND {}",
                FINISHED_IN_THIS_VERSION.replace("$1", "$5")
            )))
            .bind(&certifiable.retirement_id)
            .bind(comparison_id)
            .bind(certifiable.revision)
            .bind(certifiable.finished_at)
            .bind(DRAIN_VERSION)
            .execute(&mut *transaction)
            .await?
            .rows_affected()
                == 1;
            if certified {
                warn!(
                    comparison_id,
                    retirement_id = certifiable.retirement_id,
                    "The copy of the old top-ups was certified against the retirement of the old top-ups of money-service, and no copy round writes to it again"
                );
            } else {
                info!(
                    comparison_id,
                    "The copy of the old top-ups changed while it was compared or was certified already, so this comparison does not certify it"
                );
            }
        }
        transaction.commit().await
    }

    pub async fn shown(&self, only: Option<i64>) -> Result<Vec<ComparisonShown>, sqlx::Error> {
        let runs: Vec<Run> = sqlx::query_as(
            "SELECT comparison_id, asked_by, started_at, ended_at, failure, copy_finished, compared, in_flight, money_service_drained, money_service_left, \
             ledger_refused, old_top_ups, old_top_ups_not_copied_yet, succeeded, succeeded_amount, credited, \
             credited_amount, waiting_for_a_person, waiting_for_a_person_amount, held, held_amount, differences \
             FROM handover_comparison WHERE $1::bigint IS NULL OR comparison_id = $1 \
             ORDER BY comparison_id DESC LIMIT $2",
        )
        .bind(only)
        .bind(COMPARISONS_SHOWN)
        .fetch_all(&self.pool)
        .await?;
        let mut shown = Vec::new();
        for run in runs {
            let found: Vec<DifferenceFound> = sqlx::query_as(
                "SELECT request_id, kind, wallet_service, money_service FROM handover_difference \
                 WHERE comparison_id = $1 ORDER BY request_id, kind LIMIT $2",
            )
            .bind(run.comparison_id)
            .bind(DIFFERENCES_SHOWN)
            .fetch_all(&self.pool)
            .await?;
            shown.push(ComparisonShown {
                comparison_id: run.comparison_id,
                asked_by: run.asked_by,
                started_at: instant::text(run.started_at),
                ended_at: run.ended_at.map(instant::text),
                failure: run.failure,
                copy_finished: run.copy_finished,
                compared: run.compared,
                in_flight: run.in_flight,
                money_service_drained: run.money_service_drained,
                money_service_left: run.money_service_left,
                ledger_refused: run.ledger_refused,
                old_top_ups: run.old_top_ups,
                old_top_ups_not_copied_yet: run.old_top_ups_not_copied_yet,
                succeeded: run.succeeded,
                succeeded_amount: run.succeeded_amount,
                credited: run.credited,
                credited_amount: run.credited_amount,
                waiting_for_a_person: run.waiting_for_a_person,
                waiting_for_a_person_amount: run.waiting_for_a_person_amount,
                held: run.held,
                held_amount: run.held_amount,
                differences: run.differences,
                found,
            });
        }
        Ok(shown)
    }

    pub async fn claimed(&self, every: Duration) -> Result<bool, sqlx::Error> {
        let claimed: Option<bool> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "UPDATE old_top_up_copy copy SET comparison_claimed_at = now() \
             WHERE (copy.comparison_claimed_at IS NULL OR copy.comparison_claimed_at <= now() - make_interval(secs => $3)) \
             AND NOT EXISTS (SELECT 1 FROM handover_comparison done \
                 WHERE done.failure IS NULL AND done.ended_at IS NOT NULL \
                 AND done.started_at >= coalesce(CASE WHEN {FINISHED_IN_THIS_VERSION} THEN copy.finished_at END, \
                     now() - make_interval(secs => $2))) \
             RETURNING true"
        )))
        .bind(DRAIN_VERSION)
        .bind(every.as_secs_f64())
        .bind(every.min(COMPARISON_TAKES_AT_MOST).as_secs_f64())
        .fetch_optional(&self.pool)
        .await?;
        Ok(claimed.is_some())
    }

    pub async fn turn(&self, every: Duration) -> Result<Option<i64>, sqlx::Error> {
        if !self.claimed(every).await? {
            return Ok(None);
        }
        let run = self.run(None).await;
        sqlx::query("UPDATE old_top_up_copy SET comparison_claimed_at = NULL")
            .execute(&self.pool)
            .await?;
        run.map(Some)
    }

    pub async fn compare_every(self, every: Duration, gauges: ComparisonGauges) {
        loop {
            if let Err(failure) = self.turn(every).await {
                warn!(error = %failure, "Could not record a comparison of the handover of the top-ups");
            }
            if let Err(failure) = gauges.read(&self.pool).await {
                warn!(error = %failure, "Could not read the comparisons of the handover of the top-ups");
            }
            sleep(every.min(LOOK_FOR_A_DUE_COMPARISON_EVERY)).await;
        }
    }
}
