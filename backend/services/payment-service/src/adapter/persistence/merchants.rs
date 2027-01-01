use sqlx::{Row, postgres::PgRow};
use time::OffsetDateTime;

use super::{PgStore, failed, fee_rate, member, unreadable};
use crate::{
    application::{Admitted, ApiKeys, Merchants, StoreFailed},
    domain::{
        Admission, AdmissionRequest, BusinessNumber, ChangedBy, ENROLLED, ENROLLED_REASON, FeeRate,
        FirstPayoutAccount, IssuedKey, KeyAction, KeyChange, KeyDigest, KeyHolder, KeyScope,
        MembershipId, Merchant, MerchantStanding, MerchantStatus, NewPayoutAccountNeeded,
        PayoutAccountId, Reason, RecordedChange, RepresentativeName, Term, TermChange,
    },
};

macro_rules! change_columns {
    () => {
        "change_id, term, value_before, value_after, reason_code, reason, reference, staff, changed_at"
    };
}

macro_rules! key_columns {
    () => {
        "key_id, merchant_id, key_prefix, created_at, revoked_at, scopes"
    };
}

fn merchant(row: &PgRow) -> Result<Merchant, StoreFailed> {
    Ok(Merchant {
        id: member(row, "merchant_id")?,
        fee_rate: fee_rate(row)?,
        status: MerchantStatus::parse(
            &row.try_get::<String, _>("merchant_status")
                .map_err(failed)?,
        )
        .ok_or_else(|| unreadable("merchant_status"))?,
    })
}

const BUSINESS_NUMBER_OF_ONE_MERCHANT: &str = "merchant_admission_business_number_of_one_merchant";

fn admission(row: &PgRow) -> Result<Admission, StoreFailed> {
    let business_number: String = row.try_get("business_number").map_err(failed)?;
    let representative_name: String = row.try_get("representative_name").map_err(failed)?;
    Ok(Admission {
        business_number: BusinessNumber::parse(&business_number)
            .ok_or_else(|| unreadable("business_number"))?,
        representative_name: RepresentativeName::parse(&representative_name)
            .ok_or_else(|| unreadable("representative_name"))?,
        account_registration: row.try_get("account_registration").map_err(failed)?,
        terms_accepted_at: row.try_get("terms_accepted_at").map_err(failed)?,
        admitted_by: row.try_get("admitted_by").map_err(failed)?,
        admitted_at: row.try_get("admitted_at").map_err(failed)?,
    })
}

fn recorded_change(row: &PgRow) -> Result<RecordedChange, StoreFailed> {
    let term: String = row.try_get("term").map_err(failed)?;
    Ok(RecordedChange {
        id: row.try_get("change_id").map_err(failed)?,
        change: TermChange {
            term: Term::parse(&term).ok_or_else(|| unreadable("term"))?,
            before: row.try_get("value_before").map_err(failed)?,
            after: row.try_get("value_after").map_err(failed)?,
        },
        reason_code: row.try_get("reason_code").map_err(failed)?,
        reason: row.try_get("reason").map_err(failed)?,
        reference: row.try_get("reference").map_err(failed)?,
        staff: row.try_get("staff").map_err(failed)?,
        changed_at: row.try_get("changed_at").map_err(failed)?,
    })
}

struct Columns {
    terms: Vec<&'static str>,
    before: Vec<Option<String>>,
    after: Vec<String>,
}

fn columns_of(changes: Vec<TermChange>) -> Columns {
    let mut columns = Columns {
        terms: Vec::new(),
        before: Vec::new(),
        after: Vec::new(),
    };
    for change in changes {
        columns.terms.push(change.term.as_str());
        columns.before.push(change.before);
        columns.after.push(change.after);
    }
    columns
}

fn issued_key(row: &PgRow) -> Result<IssuedKey, StoreFailed> {
    Ok(IssuedKey {
        id: row.try_get("key_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        prefix: row.try_get("key_prefix").map_err(failed)?,
        scopes: scopes(row)?,
        created_at: row.try_get("created_at").map_err(failed)?,
        revoked_at: row.try_get("revoked_at").map_err(failed)?,
    })
}

fn scopes(row: &PgRow) -> Result<Vec<KeyScope>, StoreFailed> {
    row.try_get::<Vec<String>, _>("scopes")
        .map_err(failed)?
        .iter()
        .map(|scope| KeyScope::parse(scope).ok_or_else(|| unreadable("scopes")))
        .collect()
}

async fn record_key_change(
    connection: &mut sqlx::PgConnection,
    key: &IssuedKey,
    action: KeyAction,
    by: &ChangedBy,
) -> Result<(), StoreFailed> {
    let reason = by.reason();
    sqlx::query(
        "INSERT INTO merchant_api_key_change \
         (merchant_id, key_id, action, changed_by, staff, reason_code, reason, reference) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(key.merchant.number())
    .bind(key.id)
    .bind(action.as_str())
    .bind(by.kind())
    .bind(reason.map(|reason| reason.staff.as_str()))
    .bind(reason.map(|reason| reason.code.as_str()))
    .bind(reason.map(|reason| reason.note.as_str()))
    .bind(reason.and_then(|reason| reason.reference.as_deref()))
    .execute(connection)
    .await
    .map_err(failed)?;
    Ok(())
}

fn key_change(row: &PgRow) -> Result<KeyChange, StoreFailed> {
    let action: String = row.try_get("action").map_err(failed)?;
    Ok(KeyChange {
        id: row.try_get("change_id").map_err(failed)?,
        key_id: row.try_get("key_id").map_err(failed)?,
        prefix: row.try_get("key_prefix").map_err(failed)?,
        action: KeyAction::parse(&action).ok_or_else(|| unreadable("action"))?,
        changed_by: row.try_get("changed_by").map_err(failed)?,
        staff: row.try_get("staff").map_err(failed)?,
        reason_code: row.try_get("reason_code").map_err(failed)?,
        reason: row.try_get("reason").map_err(failed)?,
        reference: row.try_get("reference").map_err(failed)?,
        service: row.try_get("service").map_err(failed)?,
        changed_at: row.try_get("changed_at").map_err(failed)?,
    })
}

impl ApiKeys for PgStore {
    async fn issue(
        &self,
        merchant: &MembershipId,
        prefix: &str,
        digest: &KeyDigest,
        scopes: &[KeyScope],
        by: &ChangedBy,
    ) -> Result<IssuedKey, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let row = sqlx::query(concat!(
            "INSERT INTO merchant_api_key (merchant_id, key_prefix, key_hash, created_at, scopes) \
             VALUES ($1, $2, $3, now(), $4) RETURNING ",
            key_columns!()
        ))
        .bind(merchant.number())
        .bind(prefix)
        .bind(digest.as_bytes())
        .bind(
            scopes
                .iter()
                .map(|scope| scope.as_str())
                .collect::<Vec<_>>(),
        )
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let issued = issued_key(&row)?;
        record_key_change(&mut transaction, &issued, KeyAction::Issued, by).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(issued)
    }

    async fn key_changes_of(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<KeyChange>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT change.change_id, change.key_id, key.key_prefix, change.action, change.changed_by, \
                 change.staff, change.reason_code, change.reason, change.reference, change.service, change.changed_at \
                 FROM merchant_api_key_change change \
                 JOIN merchant_api_key key ON key.key_id = change.key_id \
                 WHERE change.merchant_id = $1 AND ($2::bigint IS NULL OR change.change_id < $2) \
                 ORDER BY change.change_id DESC LIMIT $3",
            )
            .bind(merchant.number())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(key_change)
        .collect()
    }

    async fn keys_before(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<IssuedKey>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                key_columns!(),
                " FROM merchant_api_key WHERE merchant_id = $1 \
                 AND ($2::bigint IS NULL OR key_id < $2) ORDER BY key_id DESC LIMIT $3"
            ))
            .bind(merchant.number())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(issued_key)
        .collect()
    }

    async fn revoke(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> Result<Option<IssuedKey>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(concat!(
            "SELECT ",
            key_columns!(),
            " FROM merchant_api_key WHERE key_id = $1 AND merchant_id = $2 FOR UPDATE"
        ))
        .bind(key_id)
        .bind(merchant.number())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let found = issued_key(&row)?;
        if found.revoked_at.is_some() {
            return Ok(Some(found));
        }
        let row = sqlx::query(concat!(
            "UPDATE merchant_api_key SET revoked_at = now() WHERE key_id = $1 RETURNING ",
            key_columns!()
        ))
        .bind(key_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let revoked = issued_key(&row)?;
        record_key_change(&mut transaction, &revoked, KeyAction::Revoked, by).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(revoked))
    }

    async fn holder(&self, digest: &KeyDigest) -> Result<Option<KeyHolder>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant_id, scopes FROM merchant_api_key \
                 WHERE key_hash = $1 AND revoked_at IS NULL",
            )
            .bind(digest.as_bytes()),
        )
        .await?
        .as_ref()
        .map(|row| {
            Ok(KeyHolder {
                merchant: member(row, "merchant_id")?,
                scopes: scopes(row)?,
            })
        })
        .transpose()
    }
}

impl Merchants for PgStore {
    async fn admit(
        &self,
        request: &AdmissionRequest,
        account_registration: i64,
        fee_rate: FeeRate,
    ) -> Result<Admitted, StoreFailed> {
        let enrolled = Merchant {
            id: request.merchant.clone(),
            fee_rate,
            status: MerchantStatus::Active,
        };
        let columns = columns_of(enrolled.changes_from(None));
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query(
            "WITH enrolled AS ( \
                 INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
                 VALUES ($1, $2, $3) ON CONFLICT (merchant_id) DO NOTHING \
                 RETURNING merchant_id) \
             INSERT INTO merchant_term_change \
                 (merchant_id, term, value_before, value_after, reason_code, reason) \
             SELECT enrolled.merchant_id, change.term, NULL, change.value_after, $6, $7 \
             FROM enrolled, unnest($4::text[], $5::text[]) WITH ORDINALITY \
                 AS change(term, value_after, position) \
             ORDER BY change.position",
        )
        .bind(request.merchant.number())
        .bind(fee_rate.basis_points())
        .bind(MerchantStatus::Active.as_str())
        .bind(&columns.terms)
        .bind(&columns.after)
        .bind(ENROLLED)
        .bind(ENROLLED_REASON)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let stored = sqlx::query(
            "INSERT INTO merchant_admission \
                 (merchant_id, business_number, representative_name, account_registration, \
                  terms_accepted_at, admitted_by) \
             VALUES ($1, $2, $3, $4, now(), $5) \
             ON CONFLICT (merchant_id) DO NOTHING",
        )
        .bind(request.merchant.number())
        .bind(request.business_number.as_str())
        .bind(request.representative_name.as_str())
        .bind(account_registration)
        .bind(request.by.name())
        .execute(&mut *transaction)
        .await;
        let stored = match stored {
            Ok(stored) => stored.rows_affected() > 0,
            Err(sqlx::Error::Database(refused))
                if refused.constraint() == Some(BUSINESS_NUMBER_OF_ONE_MERCHANT) =>
            {
                return Ok(Admitted::BusinessNumberTaken);
            }
            Err(failure) => return Err(failed(failure)),
        };
        if stored {
            sqlx::query(
                "INSERT INTO first_payout_account (merchant_id, account_registration, source) \
                 VALUES ($1, $2, 'ADMISSION')",
            )
            .bind(request.merchant.number())
            .bind(account_registration)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        transaction.commit().await.map_err(failed)?;
        Ok(if stored {
            Admitted::Stored
        } else {
            Admitted::AdmittedBefore
        })
    }

    async fn merchant(&self, id: &MembershipId) -> Result<Option<Merchant>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant.merchant_id, merchant.fee_rate_basis_points, merchant.merchant_status \
                 FROM merchant JOIN merchant_admission USING (merchant_id) \
                 WHERE merchant.merchant_id = $1",
            )
            .bind(id.number()),
        )
        .await?
        .as_ref()
        .map(merchant)
        .transpose()
    }

    async fn save_merchant(
        &self,
        saved: &Merchant,
        reason: &Reason,
    ) -> Result<Option<Merchant>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(
            "SELECT merchant.merchant_id, merchant.fee_rate_basis_points, merchant.merchant_status \
             FROM merchant JOIN merchant_admission USING (merchant_id) \
             WHERE merchant.merchant_id = $1 FOR UPDATE OF merchant",
        )
        .bind(saved.id.number())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let changes = saved.changes_from(Some(&merchant(&row)?));
        if changes.is_empty() {
            return Ok(Some(saved.clone()));
        }
        sqlx::query(
            "UPDATE merchant SET fee_rate_basis_points = $2, merchant_status = $3 \
             WHERE merchant_id = $1",
        )
        .bind(saved.id.number())
        .bind(saved.fee_rate.basis_points())
        .bind(saved.status.as_str())
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let columns = columns_of(changes);
        sqlx::query(
            "INSERT INTO merchant_term_change \
                 (merchant_id, term, value_before, value_after, reason_code, reason, reference, staff) \
             SELECT $1, change.term, change.value_before, change.value_after, $5, $6, $7, $8 \
             FROM unnest($2::text[], $3::text[], $4::text[]) WITH ORDINALITY \
                 AS change(term, value_before, value_after, position) \
             ORDER BY change.position",
        )
        .bind(saved.id.number())
        .bind(&columns.terms)
        .bind(&columns.before)
        .bind(&columns.after)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(saved.clone()))
    }

    async fn standing(&self, id: &MembershipId) -> Result<Option<MerchantStanding>, StoreFailed> {
        let Some(row) = self
            .row(
                sqlx::query(concat!(
                    "SELECT merchant.merchant_id, merchant.fee_rate_basis_points, merchant.merchant_status, \
                     merchant_admission.business_number, merchant_admission.representative_name, \
                     merchant_admission.account_registration, merchant_admission.terms_accepted_at, \
                     merchant_admission.admitted_by, merchant_admission.admitted_at, \
                     noted.merchant_id IS NOT NULL AS payout_account_noted, \
                     noted.outcome AS payout_account_outcome, \
                     noted.last_answer AS payout_account_answer, \
                     refused.account_id AS new_account_needed_for, \
                     refused.since AS new_account_needed_since, \
                     suspension.* FROM merchant \
                     JOIN merchant_admission USING (merchant_id) \
                     LEFT JOIN first_payout_account noted USING (merchant_id) \
                     LEFT JOIN payout_batch_wait refused \
                       ON refused.merchant_id = merchant.merchant_id \
                         AND refused.reason = 'NEW_ACCOUNT_NEEDED' AND refused.account_id IS NOT NULL \
                     LEFT JOIN LATERAL (SELECT ",
                    change_columns!(),
                    " FROM merchant_term_change \
                       WHERE merchant_term_change.merchant_id = merchant.merchant_id \
                         AND term = 'STATUS' AND value_after = 'SUSPENDED' \
                       ORDER BY change_id DESC LIMIT 1) suspension \
                     ON merchant.merchant_status = 'SUSPENDED' \
                     WHERE merchant.merchant_id = $1"
                ))
                .bind(id.number()),
            )
            .await?
        else {
            return Ok(None);
        };
        let suspended: Option<i64> = row.try_get("change_id").map_err(failed)?;
        let noted: bool = row.try_get("payout_account_noted").map_err(failed)?;
        let first_payout_account = if noted {
            let outcome: Option<String> = row.try_get("payout_account_outcome").map_err(failed)?;
            let answer: Option<String> = row.try_get("payout_account_answer").map_err(failed)?;
            Some(
                FirstPayoutAccount::noted(outcome.as_deref(), answer)
                    .ok_or_else(|| unreadable("outcome"))?,
            )
        } else {
            None
        };
        let refused_for: Option<i64> = row.try_get("new_account_needed_for").map_err(failed)?;
        let refused_since: Option<OffsetDateTime> =
            row.try_get("new_account_needed_since").map_err(failed)?;
        Ok(Some(MerchantStanding {
            new_payout_account_needed: refused_for.zip(refused_since).map(|(account, since)| {
                NewPayoutAccountNeeded {
                    account: PayoutAccountId(account),
                    since,
                }
            }),
            first_payout_account,
            merchant: merchant(&row)?,
            suspension: suspended.map(|_| recorded_change(&row)).transpose()?,
            admission: admission(&row)?,
        }))
    }

    async fn changes_of(
        &self,
        id: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<RecordedChange>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                change_columns!(),
                " FROM merchant_term_change WHERE merchant_id = $1 \
                   AND ($2::bigint IS NULL OR change_id < $2) \
                 ORDER BY change_id DESC LIMIT $3"
            ))
            .bind(id.number())
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(recorded_change)
        .collect()
    }
}
