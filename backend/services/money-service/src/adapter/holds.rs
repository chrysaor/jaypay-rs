use jaypay_common::{instant::text, staff::StaffReason};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row, postgres::PgRow};
use time::OffsetDateTime;

use crate::{
    adapter::persistence::take_what_a_hold_reserved,
    application::Books,
    domain::{Account, AccountType, Entry, HoldStatus, Line, NewHold, WalletEvent},
    ledger::{Command, Operation, staff_named},
};

pub const RELEASED_BY_THE_CALLER: &str = "RELEASED_BY_THE_CALLER";
pub const CAPTURED_BY_THE_CALLER: &str = "CAPTURED_BY_THE_CALLER";
pub const EXPIRED_PAST_ITS_TIME: &str = "EXPIRED_PAST_ITS_TIME";
pub const RELEASED_BY_STAFF: &str = "RELEASED_BY_STAFF";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hold {
    pub hold_key: String,
    pub account_type: String,
    pub account_owner: String,
    pub currency: String,
    pub authorized: i64,
    pub captured: i64,
    pub released: i64,
    pub remaining: i64,
    pub status: String,
    pub counter_lines: Value,
    pub expires_at: String,
    pub opened_at: String,
    pub opened_by: String,
    pub ended_at: Option<String>,
    pub ended_by: Option<String>,
    pub ended_reason: Option<String>,
    pub entry_key: Option<String>,
    #[serde(skip)]
    pub past_its_time: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenHold {
    #[serde(flatten)]
    pub hold: Hold,
    pub past_its_time: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenHolds {
    pub holds: Vec<OpenHold>,
    pub more: bool,
}

pub const MOST_OPEN_HOLDS: i64 = 200;

#[derive(Debug)]
pub enum NotOpened {
    KeyReused,
    NoWallet,
    NotEnough,
    Store(sqlx::Error),
}

impl From<sqlx::Error> for NotOpened {
    fn from(failed: sqlx::Error) -> Self {
        Self::Store(failed)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Released {
    Released(Hold),
    NotOpen(Hold),
    NotFound,
}

macro_rules! columns {
    () => {
        "hold_key, account_type, account_owner, currency, authorized, captured, released, \
         status, counter_lines, expires_at, opened_at, opened_by, ended_at, ended_by, ended_reason, \
         entry_key, expires_at <= now() AS past_its_time"
    };
}

fn hold_of(row: &PgRow) -> Hold {
    let (authorized, captured, released): (i64, i64, i64) = (
        row.get("authorized"),
        row.get("captured"),
        row.get("released"),
    );
    Hold {
        hold_key: row.get("hold_key"),
        account_type: row.get("account_type"),
        account_owner: row.get("account_owner"),
        currency: row.get("currency"),
        authorized,
        captured,
        released,
        remaining: authorized - captured - released,
        status: row.get("status"),
        counter_lines: row.get("counter_lines"),
        expires_at: text(row.get::<OffsetDateTime, _>("expires_at")),
        opened_at: text(row.get::<OffsetDateTime, _>("opened_at")),
        opened_by: row.get("opened_by"),
        ended_at: row.get::<Option<OffsetDateTime>, _>("ended_at").map(text),
        ended_by: row.get("ended_by"),
        ended_reason: row.get("ended_reason"),
        entry_key: row.get("entry_key"),
        past_its_time: row.get("past_its_time"),
    }
}

fn store(_: crate::application::StoreFailed) -> sqlx::Error {
    sqlx::Error::Protocol("the ledger did not record the command of a hold".to_owned())
}

pub async fn find(connection: &mut PgConnection, key: &str) -> Result<Option<Hold>, sqlx::Error> {
    Ok(sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM ledger_hold WHERE hold_key = $1"
    ))
    .bind(key)
    .fetch_optional(&mut *connection)
    .await?
    .as_ref()
    .map(hold_of))
}

pub async fn open_holds(
    connection: &mut PgConnection,
    kind: Option<AccountType>,
    owner: Option<&str>,
) -> Result<OpenHolds, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM ledger_hold WHERE status = 'OPEN' AND ($1::text IS NULL OR account_owner = $1) \
         AND ($3::text IS NULL OR account_type = $3) \
         ORDER BY expires_at, hold_key LIMIT $2"
    ))
    .bind(owner)
    .bind(MOST_OPEN_HOLDS + 1)
    .bind(kind.map(AccountType::name))
    .fetch_all(connection)
    .await?;
    Ok(OpenHolds {
        more: rows.len() as i64 > MOST_OPEN_HOLDS,
        holds: rows
            .iter()
            .take(MOST_OPEN_HOLDS as usize)
            .map(hold_of)
            .map(|hold| OpenHold {
                past_its_time: hold.past_its_time,
                hold,
            })
            .collect(),
    })
}

async fn locked(connection: &mut PgConnection, key: &str) -> Result<Option<Hold>, sqlx::Error> {
    Ok(sqlx::query(concat!(
        "SELECT ",
        columns!(),
        " FROM ledger_hold WHERE hold_key = $1 FOR UPDATE"
    ))
    .bind(key)
    .fetch_optional(&mut *connection)
    .await?
    .as_ref()
    .map(hold_of))
}

async fn reserve(connection: &mut PgConnection, hold: &NewHold) -> Result<(), NotOpened> {
    if hold.account.kind != AccountType::Wallet {
        let reserved = sqlx::query(
            "UPDATE account_balance SET reserved = reserved + $3, changed_at = now() \
             WHERE account_type = $1 AND account_owner = $2 AND currency = 'KRW' \
               AND booked - reserved >= $3",
        )
        .bind(hold.account.kind.name())
        .bind(&hold.account.owner)
        .bind(hold.amount)
        .execute(&mut *connection)
        .await?
        .rows_affected();
        return if reserved == 1 {
            Ok(())
        } else {
            Err(NotOpened::NotEnough)
        };
    }
    let member: i64 =
        hold.account.owner.parse().map_err(|_| {
            sqlx::Error::Protocol("the owner of a wallet is not a number".to_owned())
        })?;
    let reserved = sqlx::query(
        "UPDATE wallet SET reserved = reserved + $2 \
         WHERE membership_id = $1 AND balance - reserved >= $2",
    )
    .bind(member)
    .bind(hold.amount)
    .execute(&mut *connection)
    .await?
    .rows_affected();
    if reserved == 1 {
        return Ok(());
    }
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM wallet WHERE membership_id = $1)")
            .bind(member)
            .fetch_one(&mut *connection)
            .await?;
    Err(if known {
        NotOpened::NotEnough
    } else {
        NotOpened::NoWallet
    })
}

pub async fn open(
    connection: &mut PgConnection,
    caller: &str,
    hold: &NewHold,
) -> Result<Hold, NotOpened> {
    let command = Command::hold_open(caller, hold);
    let lines: Vec<Value> = hold
        .counter_lines
        .iter()
        .map(|line| {
            json!({
                "accountType": line.account.kind.name(),
                "accountOwner": line.account.owner,
                "amount": line.amount,
            })
        })
        .collect();
    let opened = sqlx::query(concat!(
        "INSERT INTO ledger_hold \
         (hold_key, account_type, account_owner, authorized, counter_lines, expires_at, opened_by) \
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6), $7) \
         ON CONFLICT (hold_key) DO NOTHING RETURNING ",
        columns!()
    ))
    .bind(&hold.key)
    .bind(hold.account.kind.name())
    .bind(&hold.account.owner)
    .bind(hold.amount)
    .bind(Value::Array(lines))
    .bind(f64::from(hold.expires_in_seconds))
    .bind(caller)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(opened) = opened else {
        let recorded = Books::command(&mut *connection, Operation::HoldOpen.scope(), &hold.key)
            .await
            .map_err(store)?;
        let same = recorded.is_some_and(|recorded| command.is(&recorded) == Some(true));
        return match find(connection, &hold.key).await? {
            Some(first) if same => Ok(first),
            _ => Err(NotOpened::KeyReused),
        };
    };
    reserve(connection, hold).await?;
    Books::record_command(&mut *connection, &command, HoldStatus::Open.name(), &[])
        .await
        .map_err(store)?;
    Ok(hold_of(&opened))
}

async fn free(connection: &mut PgConnection, hold: &Hold, amount: i64) -> Result<(), sqlx::Error> {
    if hold.account_type != AccountType::Wallet.name() {
        let freed = sqlx::query(
            "UPDATE account_balance SET reserved = reserved - $3, changed_at = now() \
             WHERE account_type = $1 AND account_owner = $2 AND currency = 'KRW' \
               AND reserved >= $3",
        )
        .bind(&hold.account_type)
        .bind(&hold.account_owner)
        .bind(amount)
        .execute(&mut *connection)
        .await?
        .rows_affected();
        return if freed == 1 {
            Ok(())
        } else {
            Err(sqlx::Error::Protocol(
                "an account reserves less than its hold frees".to_owned(),
            ))
        };
    }
    let member: i64 = hold
        .account_owner
        .parse()
        .map_err(|_| sqlx::Error::Protocol("the owner of a wallet is not a number".to_owned()))?;
    let freed = sqlx::query(
        "UPDATE wallet SET reserved = reserved - $2 WHERE membership_id = $1 AND reserved >= $2",
    )
    .bind(member)
    .bind(amount)
    .execute(&mut *connection)
    .await?
    .rows_affected();
    if freed == 1 {
        Ok(())
    } else {
        Err(sqlx::Error::Protocol(
            "a wallet reserves less than its hold frees".to_owned(),
        ))
    }
}

pub async fn release(
    connection: &mut PgConnection,
    caller: &str,
    key: &str,
) -> Result<Released, sqlx::Error> {
    match locked(connection, key).await? {
        None => return Ok(Released::NotFound),
        Some(hold) if hold.status == HoldStatus::Released.name() => {
            return Ok(Released::Released(hold));
        }
        Some(hold) if hold.status != HoldStatus::Open.name() => {
            return Ok(Released::NotOpen(hold));
        }
        Some(_) => {}
    }
    let ended = sqlx::query(concat!(
        "UPDATE ledger_hold SET status = $2, released = authorized - captured, \
         ended_at = now(), ended_by = $3, ended_reason = $4 \
         WHERE hold_key = $1 AND status = 'OPEN' RETURNING ",
        columns!()
    ))
    .bind(key)
    .bind(HoldStatus::Released.name())
    .bind(caller)
    .bind(RELEASED_BY_THE_CALLER)
    .fetch_one(&mut *connection)
    .await?;
    let hold = hold_of(&ended);
    free(connection, &hold, hold.released).await?;
    Books::record_command(
        &mut *connection,
        &Command::hold_release(caller, key),
        HoldStatus::Released.name(),
        &[],
    )
    .await
    .map_err(store)?;
    Ok(Released::Released(hold))
}

#[derive(Clone, Debug)]
pub struct PastItsTime {
    pub hold_key: String,
    expires_at: OffsetDateTime,
}

pub async fn next_past_its_time(
    connection: &mut PgConnection,
    after: Option<&PastItsTime>,
) -> Result<Option<PastItsTime>, sqlx::Error> {
    let next = sqlx::query(
        "SELECT hold_key, expires_at FROM ledger_hold \
         WHERE status = 'OPEN' AND expires_at <= now() \
         AND ($1::timestamptz IS NULL OR (expires_at, hold_key) > ($1, $2)) \
         ORDER BY expires_at, hold_key LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .bind(after.map(|hold| hold.expires_at))
    .bind(after.map(|hold| hold.hold_key.as_str()))
    .fetch_optional(&mut *connection)
    .await?;
    next.map(|row| {
        Ok(PastItsTime {
            hold_key: row.try_get("hold_key")?,
            expires_at: row.try_get("expires_at")?,
        })
    })
    .transpose()
}

pub async fn expire(
    connection: &mut PgConnection,
    by: &str,
    key: &str,
) -> Result<Hold, sqlx::Error> {
    let ended = sqlx::query(concat!(
        "UPDATE ledger_hold SET status = $2, released = authorized - captured, \
         ended_at = now(), ended_by = $3, ended_reason = $4 \
         WHERE hold_key = $1 AND status = 'OPEN' RETURNING ",
        columns!()
    ))
    .bind(key)
    .bind(HoldStatus::Expired.name())
    .bind(by)
    .bind(EXPIRED_PAST_ITS_TIME)
    .fetch_one(&mut *connection)
    .await?;
    let hold = hold_of(&ended);
    free(connection, &hold, hold.released).await?;
    Books::record_command(
        &mut *connection,
        &Command::hold_expire(by, key),
        HoldStatus::Expired.name(),
        &[],
    )
    .await
    .map_err(store)?;
    Ok(hold)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReleasedByStaff {
    Released(Hold),
    NotOpen(Hold),
    NotPastItsTime(Hold),
    ReservesLess { reserved: i64, hold: Hold },
    NotFound,
}

pub async fn release_by_staff(
    connection: &mut PgConnection,
    key: &str,
    by: &StaffReason,
) -> Result<ReleasedByStaff, sqlx::Error> {
    let open = match locked(connection, key).await? {
        None => return Ok(ReleasedByStaff::NotFound),
        Some(hold) if hold.status != HoldStatus::Open.name() => {
            return Ok(ReleasedByStaff::NotOpen(hold));
        }
        Some(hold) if !hold.past_its_time => return Ok(ReleasedByStaff::NotPastItsTime(hold)),
        Some(hold) => hold,
    };
    if open.account_type == AccountType::Wallet.name()
        && let Ok(member) = open.account_owner.parse::<i64>()
    {
        let reserved: Option<i64> =
            sqlx::query_scalar("SELECT reserved FROM wallet WHERE membership_id = $1 FOR UPDATE")
                .bind(member)
                .fetch_optional(&mut *connection)
                .await?;
        if let Some(reserved) = reserved
            && reserved < open.remaining
        {
            return Ok(ReleasedByStaff::ReservesLess {
                reserved,
                hold: open,
            });
        }
    }
    if open.account_type != AccountType::Wallet.name() {
        let reserved: Option<i64> = sqlx::query_scalar(
            "SELECT reserved FROM account_balance \
             WHERE account_type = $1 AND account_owner = $2 AND currency = 'KRW' FOR UPDATE",
        )
        .bind(&open.account_type)
        .bind(&open.account_owner)
        .fetch_optional(&mut *connection)
        .await?;
        let reserved = reserved.unwrap_or(0);
        if reserved < open.remaining {
            return Ok(ReleasedByStaff::ReservesLess {
                reserved,
                hold: open,
            });
        }
    }
    let staff = staff_named(&by.staff);
    let ended = sqlx::query(concat!(
        "UPDATE ledger_hold SET status = $2, released = authorized - captured, \
         ended_at = now(), ended_by = $3, ended_reason = $4, \
         ended_staff_reason_code = $5, ended_staff_reason = $6, ended_reference = $7 \
         WHERE hold_key = $1 AND status = 'OPEN' RETURNING ",
        columns!()
    ))
    .bind(key)
    .bind(HoldStatus::Released.name())
    .bind(&staff)
    .bind(RELEASED_BY_STAFF)
    .bind(by.code)
    .bind(&by.note)
    .bind(&by.reference)
    .fetch_one(&mut *connection)
    .await?;
    let hold = hold_of(&ended);
    free(connection, &hold, hold.released).await?;
    Books::record_command(
        &mut *connection,
        &Command::hold_release(&staff, key),
        HoldStatus::Released.name(),
        &[],
    )
    .await
    .map_err(store)?;
    Ok(ReleasedByStaff::Released(hold))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReservedRecounted {
    pub recount_id: i64,
    pub membership_id: String,
    pub reserved_before: i64,
    pub reserved_after: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recount {
    Recounted(ReservedRecounted),
    NotDifferent,
    NoWallet,
}

pub async fn recount_reserved(
    connection: &mut PgConnection,
    member: i64,
    by: &StaffReason,
) -> Result<Recount, sqlx::Error> {
    let reserved: Option<i64> =
        sqlx::query_scalar("SELECT reserved FROM wallet WHERE membership_id = $1 FOR UPDATE")
            .bind(member)
            .fetch_optional(&mut *connection)
            .await?;
    let Some(reserved) = reserved else {
        return Ok(Recount::NoWallet);
    };
    let open: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(authorized - captured - released), 0)::bigint FROM ledger_hold \
         WHERE status = 'OPEN' AND account_type = $1 AND account_owner = $2",
    )
    .bind(AccountType::Wallet.name())
    .bind(member.to_string())
    .fetch_one(&mut *connection)
    .await?;
    if reserved == open {
        return Ok(Recount::NotDifferent);
    }
    sqlx::query("UPDATE wallet SET reserved = $2 WHERE membership_id = $1")
        .bind(member)
        .bind(open)
        .execute(&mut *connection)
        .await?;
    let recount_id: i64 = sqlx::query_scalar(
        "INSERT INTO wallet_reserved_recount \
         (membership_id, reserved_before, reserved_after, staff, reason_code, reason, reference) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING recount_id",
    )
    .bind(member)
    .bind(reserved)
    .bind(open)
    .bind(&by.staff)
    .bind(by.code)
    .bind(&by.note)
    .bind(&by.reference)
    .fetch_one(&mut *connection)
    .await?;
    Ok(Recount::Recounted(ReservedRecounted {
        recount_id,
        membership_id: member.to_string(),
        reserved_before: reserved,
        reserved_after: open,
    }))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Captured {
    Captured(Hold),
    NotOpen(Hold),
    PastItsTime(Hold),
    NotCapturable(Hold),
    NotFound,
}

fn capture_of(hold: &Hold) -> Option<(Account, Entry)> {
    let held = Account::new(AccountType::named(&hold.account_type)?, &hold.account_owner)?;
    let credited = hold
        .counter_lines
        .as_array()?
        .iter()
        .map(|line| {
            let account = Account::new(
                AccountType::named(line.get("accountType")?.as_str()?)?,
                line.get("accountOwner")?.as_str()?,
            )?;
            Some(Line {
                account,
                amount: line.get("amount")?.as_i64()?,
            })
        })
        .collect::<Option<Vec<Line>>>()?;
    let entry = Entry::capture_of_a_hold(&hold.hold_key, &held, hold.captured, &credited)?;
    Some((held, entry))
}

pub async fn capture(
    connection: &mut PgConnection,
    caller: &str,
    key: &str,
) -> Result<Captured, sqlx::Error> {
    match locked(connection, key).await? {
        None => return Ok(Captured::NotFound),
        Some(hold) if hold.status == HoldStatus::Captured.name() => {
            return Ok(Captured::Captured(hold));
        }
        Some(hold) if hold.status != HoldStatus::Open.name() => {
            return Ok(Captured::NotOpen(hold));
        }
        Some(hold)
            if !NewHold::CAPTURED
                .iter()
                .any(|kind| kind.name() == hold.account_type) =>
        {
            return Ok(Captured::NotCapturable(hold));
        }
        Some(hold) if hold.past_its_time => return Ok(Captured::PastItsTime(hold)),
        Some(_) => {}
    }
    let ended = sqlx::query(concat!(
        "UPDATE ledger_hold SET status = $2, captured = authorized - released, \
         ended_at = now(), ended_by = $3, ended_reason = $4, entry_key = $5 \
         WHERE hold_key = $1 AND status = 'OPEN' RETURNING ",
        columns!()
    ))
    .bind(key)
    .bind(HoldStatus::Captured.name())
    .bind(caller)
    .bind(CAPTURED_BY_THE_CALLER)
    .bind(Entry::key_of_a_capture(key))
    .fetch_one(&mut *connection)
    .await?;
    let hold = hold_of(&ended);
    let (held, entry) = capture_of(&hold).ok_or_else(|| {
        sqlx::Error::Protocol("a hold whose capture is not an entry the ledger records".to_owned())
    })?;
    if held.kind != AccountType::Wallet {
        return Err(sqlx::Error::Protocol(
            "a hold on an account that holds nothing".to_owned(),
        ));
    }
    let event = WalletEvent::HoldCaptured {
        hold_key: hold.hold_key.clone(),
        amount: hold.captured,
    };
    let taken = take_what_a_hold_reserved(&mut *connection, &held.owner, &event)
        .await
        .map_err(store)?;
    if !taken {
        return Err(sqlx::Error::Protocol(
            "a wallet holds less than the hold that is captured".to_owned(),
        ));
    }
    let posting = entry
        .posting()
        .map_err(|_| sqlx::Error::Protocol("the capture of a hold is not postable".to_owned()))?;
    let recorded = Books::record(&mut *connection, posting)
        .await
        .map_err(store)?;
    if !recorded {
        return Err(sqlx::Error::Protocol(
            "the entry of the capture of a hold is already in the journal".to_owned(),
        ));
    }
    Books::record_command(
        &mut *connection,
        &Command::hold_capture(caller, key),
        HoldStatus::Captured.name(),
        &[entry.key()],
    )
    .await
    .map_err(store)?;
    Ok(Captured::Captured(hold))
}
