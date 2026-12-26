use super::payout_control;
use crate::{application::Books, domain::Entry};
use jaypay_common::{
    approval::{Approval, Needed, Tiers, Why, satisfied},
    approval_book::{ApprovalRequest, CarriedOut, NewApproval, Opened, carried_out_in, open_in},
    staff::StaffReason,
};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub enum Kind {
    WriteOff,
    Collection {
        account: String,
        transaction_number: i64,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub struct Action {
    pub request_id: Uuid,
    pub merchant_id: i64,
    pub amount: i64,
    pub kind: Kind,
}

impl Action {
    fn movement(&self) -> (Option<&str>, Option<i64>) {
        match &self.kind {
            Kind::WriteOff => (None, None),
            Kind::Collection {
                account,
                transaction_number,
            } => (Some(account), Some(*transaction_number)),
        }
    }

    fn name(&self) -> &'static str {
        match self.kind {
            Kind::WriteOff => "MERCHANT_WRITE_OFF",
            Kind::Collection { .. } => "MERCHANT_COLLECTION",
        }
    }

    fn subject(&self) -> String {
        format!("money:receivable:{}", self.request_id)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Disabled,
    Waiting(i64),
    Posted(String),
    Conflict,
    Held,
}

#[derive(Clone)]
pub struct Actions {
    pool: PgPool,
    tiers: Tiers,
    lock_wait: std::time::Duration,
    receipts: Option<std::sync::Arc<tokio::sync::Mutex<Vec<Action>>>>,
}

#[derive(sqlx::FromRow)]
struct Request {
    approval_id: i64,
    merchant_id: i64,
    amount: i64,
    company_account: Option<String>,
    transaction_number: Option<i64>,
    control_incarnation: Uuid,
    control_revision: i64,
    merchant_lines: i64,
    receivable: i64,
    payable: i64,
    requested_by: String,
    reason_code: String,
    reason: String,
    reference: String,
    status: String,
    needed: String,
    entry_key: Option<String>,
}

impl Request {
    fn action(&self, request_id: Uuid) -> Result<Action, sqlx::Error> {
        let kind = match (&self.company_account, self.transaction_number) {
            (None, None) => Kind::WriteOff,
            (Some(account), Some(number)) => Kind::Collection {
                account: account.clone(),
                transaction_number: number,
            },
            _ => {
                return Err(sqlx::Error::Protocol(
                    "Incomplete collection identity".into(),
                ));
            }
        };
        Ok(Action {
            request_id,
            merchant_id: self.merchant_id,
            amount: self.amount,
            kind,
        })
    }

    fn outcome(&self) -> Outcome {
        match (&self.entry_key, self.status.as_str()) {
            (Some(key), "CARRIED_OUT") => Outcome::Posted(key.clone()),
            (None, "WAITING" | "APPROVED") => Outcome::Waiting(self.approval_id),
            _ => Outcome::Held,
        }
    }
}

async fn request(db: &mut PgConnection, id: Uuid) -> Result<Option<Request>, sqlx::Error> {
    sqlx::query_scalar::<_, ()>(
        "SELECT pg_advisory_xact_lock(hashtextextended('receivable-action:' || $1::uuid::text, 0))",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    sqlx::query_as(
        "SELECT r.*, a.requested_by, a.reason_code, a.reason, a.reference, a.status, a.needed, p.entry_key
         FROM merchant_receivable_request r JOIN approval_request a USING (approval_id)
         LEFT JOIN merchant_receivable_posting p ON p.request_id = r.request_id
         WHERE r.request_id = $1 AND a.amount = r.amount
           AND a.subject = 'money:receivable:' || r.request_id::text
           AND a.action = CASE WHEN r.company_account IS NULL THEN 'MERCHANT_WRITE_OFF' ELSE 'MERCHANT_COLLECTION' END
         FOR UPDATE OF a",
    ).bind(id).fetch_optional(db).await
}

struct Snapshot {
    control: payout_control::Control,
    lines: i64,
    receivable: i64,
    payable: i64,
}

async fn snapshot(
    db: &mut PgConnection,
    action: &Action,
    wait: std::time::Duration,
) -> Result<Option<Snapshot>, sqlx::Error> {
    let payout_control::Changing::Held(control) = payout_control::changing(db, wait).await? else {
        return Err(sqlx::Error::Configuration(Box::new(
            payout_control::ControlNotHeld,
        )));
    };
    let merchant = action.merchant_id.to_string();
    let receivable = Books::receivable_of(&mut *db, &merchant)
        .await
        .map_err(|_| sqlx::Error::Protocol("Cannot read the merchant receivable".into()))?;
    let Some((payable, 0)) = sqlx::query_as::<_, (i64, i64)>(
        "SELECT booked, reserved FROM account_balance WHERE account_type='MERCHANT_PAYABLES'
         AND account_owner=$1 AND currency='KRW' FOR UPDATE",
    )
    .bind(&merchant)
    .fetch_optional(&mut *db)
    .await?
    else {
        return Ok(None);
    };
    let (lines, backed, krw): (i64, i64, bool) = sqlx::query_as(
        "SELECT count(*), -coalesce(sum(amount) FILTER (WHERE account_type='MERCHANT_PAYABLES'),0)::bigint,
                coalesce(bool_and(currency='KRW'),false)
         FROM ledger_line WHERE account_owner=$1 AND account_type IN ('MERCHANT_PAYABLES','MERCHANT_RECEIVABLES')",
    ).bind(&merchant).fetch_one(&mut *db).await?;
    if !krw
        || payable < 0
        || payable != backed
        || !matches!(receivable.checked_sub(payable),Some(limit) if limit>=action.amount)
    {
        return Ok(None);
    }
    let reconciled: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM merchant_receivable_check
         WHERE merchant_id=$1 AND receivable=$2 AND unmatched_entries=0
           AND ($3 OR written_off=0))",
    )
    .bind(&merchant)
    .bind(receivable)
    .bind(action.kind == Kind::WriteOff)
    .fetch_one(&mut *db)
    .await?;
    if !reconciled {
        return Ok(None);
    }
    Ok(Some(Snapshot {
        control,
        lines,
        receivable,
        payable,
    }))
}

impl Actions {
    pub fn disabled(pool: PgPool, tiers: Tiers) -> Self {
        Self {
            pool,
            tiers,
            lock_wait: payout_control::WAIT_OF_A_COMMAND,
            receipts: None,
        }
    }

    #[cfg(feature = "failpoints")]
    pub fn rehearsal(pool: PgPool, tiers: Tiers) -> Self {
        Self {
            pool,
            tiers,
            lock_wait: payout_control::WAIT_OF_A_COMMAND,
            receipts: Some(Default::default()),
        }
    }

    #[cfg(feature = "failpoints")]
    pub fn with_lock_wait(mut self, wait: std::time::Duration) -> Self {
        self.lock_wait = wait;
        self
    }

    #[cfg(feature = "failpoints")]
    pub async fn confirm_receipt(&self, action: &Action) -> Result<(), sqlx::Error> {
        let receipts = self
            .receipts
            .as_ref()
            .ok_or_else(|| sqlx::Error::Protocol("Disabled".into()))?;
        let mut evidence = receipts.lock().await;
        if let Some(prior) = evidence.iter().find(|item| item.kind == action.kind) {
            if prior.amount != action.amount || prior.merchant_id != action.merchant_id {
                return Err(sqlx::Error::Protocol("Conflicting receipt".into()));
            }
        } else {
            evidence.push(action.clone());
        }
        Ok(())
    }

    async fn has_receipt(&self, action: &Action) -> bool {
        let Some(receipts) = &self.receipts else {
            return false;
        };
        receipts.lock().await.iter().any(|r| {
            r.kind == action.kind
                && r.merchant_id == action.merchant_id
                && r.amount == action.amount
        })
    }

    async fn evidence(&self, db: &mut PgConnection, action: &Action) -> Result<bool, sqlx::Error> {
        let Kind::Collection {
            account,
            transaction_number,
        } = &action.kind
        else {
            return Ok(true);
        };
        if *transaction_number <= 0
            || account.trim().is_empty()
            || account.trim() != account
            || !self.has_receipt(action).await
        {
            return Ok(false);
        }
        sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM merchant_receivable_posting
             WHERE company_account=$1 AND transaction_number=$2)",
        )
        .bind(account)
        .bind(transaction_number)
        .fetch_one(db)
        .await
    }

    fn needed(&self, amount: i64) -> Needed {
        self.tiers.by_amount(amount).max(Needed::SecondPerson)
    }

    pub async fn ask(&self, action: &Action, by: &StaffReason) -> Result<Outcome, sqlx::Error> {
        if self.receipts.is_none() {
            return Ok(Outcome::Disabled);
        }
        if action.request_id.is_nil()
            || action.merchant_id <= 0
            || action.amount <= 0
            || by.staff.trim().is_empty()
            || by.staff.trim() != by.staff
            || by.code.trim().is_empty()
            || by.note.trim().is_empty()
            || by.reference.as_deref().is_none_or(|r| r.trim().is_empty())
        {
            return Ok(Outcome::Held);
        }
        let mut tx = self.pool.begin().await?;
        if let Some(old) = request(&mut tx, action.request_id).await? {
            return Ok(
                if &old.action(action.request_id)? == action
                    && old.requested_by == by.staff
                    && old.reason_code == by.code
                    && old.reason == by.note
                    && Some(&old.reference) == by.reference.as_ref()
                {
                    old.outcome()
                } else {
                    Outcome::Conflict
                },
            );
        }
        let Some(snapshot) = snapshot(&mut tx, action, self.lock_wait).await? else {
            return Ok(Outcome::Held);
        };
        if !self.evidence(&mut tx, action).await? {
            return Ok(Outcome::Held);
        }
        let new = NewApproval {
            action: action.name(),
            subject: action.subject(),
            amount: action.amount,
            needed: self.needed(action.amount),
            why: Why::Amount,
            reason: by.clone(),
            detail: json!({"merchantId":action.merchant_id.to_string(),"requestId":action.request_id.to_string(),
            "receivable":snapshot.receivable,"payable":snapshot.payable,"currency":"KRW"}),
        };
        let Opened::Waiting(approval) = open_in(&mut tx, &new).await? else {
            return Ok(Outcome::Conflict);
        };
        let (account, number) = action.movement();
        sqlx::query(
            "INSERT INTO merchant_receivable_request
             (request_id, approval_id, merchant_id, amount, company_account, transaction_number,
              control_incarnation, control_revision, merchant_lines, receivable, payable)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
        )
        .bind(action.request_id)
        .bind(approval.id)
        .bind(action.merchant_id)
        .bind(action.amount)
        .bind(account)
        .bind(number)
        .bind(snapshot.control.incarnation)
        .bind(snapshot.control.revision)
        .bind(snapshot.lines)
        .bind(snapshot.receivable)
        .bind(snapshot.payable)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Outcome::Waiting(approval.id))
    }

    pub(super) fn enabled(&self) -> bool {
        self.receipts.is_some()
    }

    pub(super) async fn carry(&self, approval: &ApprovalRequest) -> CarriedOut {
        let Some(id) = approval
            .subject
            .strip_prefix("money:receivable:")
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            return CarriedOut::Overtaken("INVALID_RECEIVABLE_SUBJECT".into());
        };
        match self.execute_for(id, Some(approval.id)).await {
            Ok(Outcome::Posted(key)) => CarriedOut::Done(key),
            Ok(Outcome::Disabled) => CarriedOut::NotYet("RECEIVABLES_DISABLED".into()),
            Ok(Outcome::Held | Outcome::Conflict) => {
                CarriedOut::Overtaken("RECEIVABLE_REVIEW_REQUIRED".into())
            }
            Ok(Outcome::Waiting(_)) | Err(_) => CarriedOut::NotYet("RECEIVABLE_NOT_POSTED".into()),
        }
    }

    pub async fn execute(&self, id: Uuid) -> Result<Outcome, sqlx::Error> {
        self.execute_for(id, None).await
    }

    async fn execute_for(&self, id: Uuid, approval: Option<i64>) -> Result<Outcome, sqlx::Error> {
        if self.receipts.is_none() {
            return Ok(Outcome::Disabled);
        }
        let mut tx = self.pool.begin().await?;
        let Some(old) = request(&mut tx, id).await? else {
            return Ok(Outcome::Held);
        };
        if approval.is_some_and(|i| i != old.approval_id) {
            return Ok(Outcome::Conflict);
        }
        if old.status != "APPROVED" || old.entry_key.is_some() {
            return Ok(old.outcome());
        }
        let action = old.action(id)?;
        let reviewers = sqlx::query_as::<_, (String, bool)>(
            "SELECT staff, decision='APPROVED_AS_ADMIN' FROM approval_decision
             WHERE approval_id=$1 AND decision IN ('APPROVED','APPROVED_AS_ADMIN') AND btrim(staff)<>''",
        ).bind(old.approval_id).fetch_all(&mut *tx).await?.into_iter()
        .map(|(staff,as_admin)|Approval{staff,as_admin}).collect::<Vec<_>>();
        let Some(needed) = Needed::parse(&old.needed) else {
            return Ok(Outcome::Held);
        };
        if !satisfied(
            needed.max(self.needed(action.amount)),
            &old.requested_by,
            &reviewers,
        ) {
            return Ok(Outcome::Held);
        }
        let Some(now) = snapshot(&mut tx, &action, self.lock_wait).await? else {
            return Ok(Outcome::Held);
        };
        if old.control_incarnation != now.control.incarnation
            || old.control_revision != now.control.revision
            || old.merchant_lines != now.lines
            || old.receivable != now.receivable
            || old.payable != now.payable
        {
            return Ok(Outcome::Held);
        }
        if !self.evidence(&mut tx, &action).await? {
            if approval.is_some() && !self.has_receipt(&action).await {
                return Ok(Outcome::Waiting(old.approval_id));
            }
            return Ok(Outcome::Held);
        }
        let key = format!("receivable:{id}");
        let entry = Entry::merchant_receivable_action(
            &key,
            &action.merchant_id.to_string(),
            action.amount,
            action.kind == Kind::WriteOff,
        );
        let posting = entry
            .posting()
            .map_err(|_| sqlx::Error::Protocol("Invalid receivable entry".into()))?;
        if !Books::record(&mut *tx, posting)
            .await
            .map_err(|_| sqlx::Error::Protocol("Cannot post receivable".into()))?
        {
            return Ok(Outcome::Conflict);
        }
        let revision = payout_control::advanced_by_a_correction(&mut tx).await?;
        let (account, number) = action.movement();
        let posted = sqlx::query(
            "INSERT INTO merchant_receivable_posting
             (request_id, entry_key, control_revision, company_account, transaction_number)
             VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(&key)
        .bind(revision)
        .bind(account)
        .bind(number)
        .execute(&mut *tx)
        .await?;
        if posted.rows_affected() != 1 || !carried_out_in(&mut tx, old.approval_id, &key).await? {
            return Ok(Outcome::Conflict);
        }
        tx.commit().await?;
        Ok(Outcome::Posted(key))
    }
}
