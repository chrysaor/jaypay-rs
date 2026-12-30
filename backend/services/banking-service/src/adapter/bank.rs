use jaypay_business_zone::BusinessZone;
use jaypay_common::database::Database;
use sqlx::{FromRow, Postgres, Transaction};
use tracing::error;

use time::{Date, OffsetDateTime};

use super::old_payout_sender;
use crate::{
    application::{Bank, BankAnswer, StatementAnswer, Statements},
    domain::{
        AccountCheck, AccountRefusal, BANK, BankDecision, BankLookup, BankTransfer, BusinessNumber,
        CURRENCY, HoldCause, Refusal, RefusalCode, Statement, StatementControls, StatementIssue,
        StatementLine, statement_digest,
    },
};

pub const REFUSED_ACCOUNT_SUFFIX: &str = "-refused";
pub const PROCESSING_ACCOUNT_SUFFIX: &str = "-processing";
pub const UNCANCELLABLE_ACCOUNT_SUFFIX: &str = "-uncancellable";
pub const REFUSED_BUT_MOVED_ACCOUNT_SUFFIX: &str = "-refused-moved";
pub const PAYS_LATE_ACCOUNT_SUFFIX: &str = "-pays-late";
pub const SUSPENDED_LATER_ACCOUNT_SUFFIX: &str = "-suspended-later";
pub const UNANSWERED_CHECK_ACCOUNT_SUFFIX: &str = "-check-unanswered";
pub const HELD_BY: &str = "-held-by-";
pub const REFUSAL_MESSAGE: &str = "The bank refused the transfer";
pub const CANCELLED_MESSAGE: &str = "The bank cancelled the transfer before it moved any money";

pub fn refused_as_account_suffix(code: RefusalCode) -> String {
    format!("-refused-{}", code.name().to_lowercase().replace('_', "-"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pretends {
    Refuses(RefusalCode),
    SuspendsLater,
    RefusesButMoves,
    PaysLate,
    Processes,
    IgnoresACancel,
    LeavesTheCheckUnanswered,
    Nothing,
}

impl Pretends {
    const NAMED: [(&'static str, Self); 7] = [
        (REFUSED_BUT_MOVED_ACCOUNT_SUFFIX, Self::RefusesButMoves),
        (REFUSED_ACCOUNT_SUFFIX, Self::Refuses(RefusalCode::Other)),
        (SUSPENDED_LATER_ACCOUNT_SUFFIX, Self::SuspendsLater),
        (PAYS_LATE_ACCOUNT_SUFFIX, Self::PaysLate),
        (PROCESSING_ACCOUNT_SUFFIX, Self::Processes),
        (UNCANCELLABLE_ACCOUNT_SUFFIX, Self::IgnoresACancel),
        (
            UNANSWERED_CHECK_ACCOUNT_SUFFIX,
            Self::LeavesTheCheckUnanswered,
        ),
    ];

    fn of_the_account(bank_account_number: &str) -> Self {
        RefusalCode::ALL
            .into_iter()
            .find(|code| bank_account_number.ends_with(&refused_as_account_suffix(*code)))
            .map(Self::Refuses)
            .or_else(|| {
                Self::NAMED
                    .into_iter()
                    .find(|(suffix, _)| bank_account_number.ends_with(suffix))
                    .map(|(_, pretends)| pretends)
            })
            .unwrap_or(Self::Nothing)
    }

    fn of_the_transfer(transfer: &BankTransfer) -> Self {
        [
            &transfer.from_bank_account_number,
            &transfer.to_bank_account_number,
        ]
        .into_iter()
        .flatten()
        .map(|number| Self::of_the_account(number))
        .min_by_key(|pretends| pretends.rank())
        .unwrap_or(Self::Nothing)
    }

    fn rank(self) -> u8 {
        match self {
            Self::Refuses(_) => 0,
            Self::SuspendsLater => 1,
            Self::RefusesButMoves => 2,
            Self::PaysLate => 3,
            Self::Processes => 4,
            Self::IgnoresACancel => 5,
            Self::LeavesTheCheckUnanswered | Self::Nothing => 6,
        }
    }

    fn checked(self) -> AccountCheck {
        match self {
            Self::Refuses(code) => AccountRefusal::of_a_transfer(code)
                .map_or(AccountCheck::Confirmed, AccountCheck::Refused),
            Self::LeavesTheCheckUnanswered => AccountCheck::NoAnswer,
            Self::SuspendsLater
            | Self::RefusesButMoves
            | Self::PaysLate
            | Self::Processes
            | Self::IgnoresACancel
            | Self::Nothing => AccountCheck::Confirmed,
        }
    }

    fn sent(self) -> BankAnswer {
        let refused = |code| {
            BankAnswer::Refused(Refusal {
                code,
                message: REFUSAL_MESSAGE.to_owned(),
            })
        };
        match self {
            Self::Refuses(code) => refused(code),
            Self::SuspendsLater => refused(RefusalCode::AccountSuspended),
            Self::RefusesButMoves | Self::PaysLate | Self::Processes | Self::IgnoresACancel => {
                BankAnswer::NoAnswer
            }
            Self::LeavesTheCheckUnanswered | Self::Nothing => BankAnswer::Accepted,
        }
    }
}

const ACCEPTED: &str = "ACCEPTED";
const REFUSED: &str = "REFUSED";

pub struct PretendBank {
    database: Database,
    zone: BusinessZone,
}

#[derive(FromRow)]
struct Received {
    bank_decision: String,
    money_moved: bool,
    refusal_code: Option<String>,
    refusal_message: Option<String>,
    cancelled: bool,
    answers_cancel: bool,
    pays_late: bool,
}

macro_rules! received {
    () => {
        "bank_decision, money_moved, refusal_code, refusal_message, cancelled, answers_cancel, pays_late"
    };
}

macro_rules! book {
    ($transfer:ident, $decided:ident, $conflict:literal) => {
        sqlx::query_as::<_, Received>(concat!(
            "INSERT INTO pretend_bank_received_transfer \
             (request_id, bank_decision, money_moved, refusal_code, refusal_message, answers_cancel, pays_late, \
              amount, from_account, to_account) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT (request_id) ", $conflict, " \
             RETURNING ",
            received!()
        ))
        .bind(&$transfer.request_id)
        .bind(&$decided.bank_decision)
        .bind($decided.money_moved)
        .bind(&$decided.refusal_code)
        .bind(&$decided.refusal_message)
        .bind($decided.answers_cancel)
        .bind($decided.pays_late)
        .bind($transfer.amount)
        .bind(&$transfer.from_bank_account_number)
        .bind(&$transfer.to_bank_account_number)
    };
}

#[derive(FromRow)]
struct PayoutReceipt {
    #[sqlx(flatten)]
    received: Received,
    matches: bool,
}

impl Received {
    fn of(answer: &BankAnswer, answers_cancel: bool) -> Self {
        let (bank_decision, money_moved, refusal) = match answer {
            BankAnswer::Accepted => (ACCEPTED, true, None),
            BankAnswer::NoAnswer => (ACCEPTED, false, None),
            BankAnswer::Refused(refusal) => (REFUSED, false, Some(refusal)),
        };
        Self {
            bank_decision: bank_decision.to_owned(),
            money_moved,
            refusal_code: refusal.map(|refusal| refusal.code.name().to_owned()),
            refusal_message: refusal.map(|refusal| refusal.message.clone()),
            cancelled: false,
            answers_cancel,
            pays_late: false,
        }
    }

    fn ignores_a_cancel(&self) -> bool {
        !self.answers_cancel
            && !self.cancelled
            && !self.money_moved
            && self.bank_decision == ACCEPTED
    }

    fn lookup(self) -> BankLookup {
        if self.cancelled {
            return BankLookup::Cancelled;
        }
        let decision = if self.bank_decision == REFUSED {
            BankDecision::Refused(Refusal {
                code: self
                    .refusal_code
                    .as_deref()
                    .and_then(RefusalCode::named)
                    .unwrap_or(RefusalCode::Other),
                message: self.refusal_message.unwrap_or_default(),
            })
        } else {
            BankDecision::Accepted
        };
        BankLookup::Received {
            decision,
            money_moved: self.money_moved,
        }
    }

    fn answer(self) -> BankAnswer {
        match self.lookup() {
            BankLookup::Cancelled => BankAnswer::Refused(Refusal {
                code: RefusalCode::Other,
                message: CANCELLED_MESSAGE.to_owned(),
            }),
            BankLookup::Received {
                decision: BankDecision::Refused(_),
                money_moved: true,
            } => BankAnswer::NoAnswer,
            BankLookup::Received {
                decision: BankDecision::Refused(refusal),
                ..
            } => BankAnswer::Refused(refusal),
            BankLookup::Received {
                money_moved: true, ..
            } => BankAnswer::Accepted,
            _ => BankAnswer::NoAnswer,
        }
    }
}

impl PretendBank {
    pub fn new(database: Database, zone: BusinessZone) -> Self {
        Self { database, zone }
    }

    async fn received(&self, request_id: &str) -> Result<Option<Received>, sqlx::Error> {
        sqlx::query_as::<_, Received>(concat!(
            "SELECT ",
            received!(),
            " FROM pretend_bank_received_transfer WHERE request_id = $1"
        ))
        .bind(request_id)
        .fetch_optional(self.database.pool())
        .await
    }

    fn received_for(transfer: &BankTransfer) -> Received {
        let pretends = Pretends::of_the_transfer(transfer);
        let pays_late = pretends == Pretends::PaysLate;
        let mut received = Received::of(
            &pretends.sent(),
            pretends != Pretends::IgnoresACancel && !pays_late,
        );
        received.pays_late = pays_late;
        if pretends == Pretends::RefusesButMoves {
            received.bank_decision = REFUSED.to_owned();
            received.money_moved = true;
            received.refusal_code = Some(RefusalCode::Other.name().to_owned());
            received.refusal_message = Some(REFUSAL_MESSAGE.to_owned());
        }
        received
    }

    async fn booked(&self, transfer: &BankTransfer) -> Result<Option<BankAnswer>, sqlx::Error> {
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        if old_payout_sender::closed_to(&mut tx, transfer).await? {
            old_payout_sender::refused(&mut tx, &transfer.request_id).await?;
            tx.commit().await?;
            return Ok(None);
        }
        let decided = Self::received_for(transfer);
        let received = book!(
            transfer,
            decided,
            "DO UPDATE SET request_id = EXCLUDED.request_id"
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(received.answer()))
    }

    pub(super) async fn book_payout(
        db: &mut sqlx::PgConnection,
        transfer: &BankTransfer,
    ) -> Result<Option<BankAnswer>, sqlx::Error> {
        let decided = Self::received_for(transfer);
        let received = book!(transfer, decided, "DO NOTHING")
            .fetch_optional(db)
            .await?;
        Ok(received.map(Received::answer))
    }

    pub(super) async fn inquire_payout(
        db: &mut sqlx::PgConnection,
        transfer: &BankTransfer,
    ) -> Result<Option<BankLookup>, sqlx::Error> {
        let receipt = sqlx::query_as::<_, PayoutReceipt>(concat!(
            "SELECT ",
            received!(),
            ", (amount = $2 AND from_account = $3 AND to_account = $4
              AND transaction_number > 0 AND bank_decision IN ('ACCEPTED', 'REFUSED')
              AND NOT (cancelled AND money_moved)) IS TRUE AS matches
             FROM pretend_bank_received_transfer WHERE request_id = $1 FOR UPDATE"
        ))
        .bind(&transfer.request_id)
        .bind(transfer.amount)
        .bind(&transfer.from_bank_account_number)
        .bind(&transfer.to_bank_account_number)
        .fetch_optional(db)
        .await?;
        Ok(match receipt {
            None => Some(BankLookup::NeverReceived),
            Some(row) if row.matches => Some(row.received.lookup()),
            Some(_) => None,
        })
    }

    pub(super) async fn cancel_payout(
        db: &mut sqlx::PgConnection,
        request_id: &str,
    ) -> Result<Option<BankLookup>, sqlx::Error> {
        sqlx::query(
            "INSERT INTO pretend_bank_received_transfer AS received \
             (request_id, bank_decision, money_moved, cancelled) VALUES ($1, $2, false, true) \
             ON CONFLICT (request_id) DO UPDATE SET cancelled = true \
             WHERE received.bank_decision = $2 AND NOT received.money_moved \
               AND received.answers_cancel",
        )
        .bind(request_id)
        .bind(ACCEPTED)
        .execute(&mut *db)
        .await?;
        sqlx::query(
            "UPDATE pretend_bank_received_transfer SET money_moved = true \
             WHERE request_id = $1 AND pays_late AND bank_decision = $2 AND NOT cancelled",
        )
        .bind(request_id)
        .bind(ACCEPTED)
        .execute(&mut *db)
        .await?;
        let received = sqlx::query_as::<_, Received>(concat!(
            "SELECT ",
            received!(),
            " FROM pretend_bank_received_transfer WHERE request_id = $1"
        ))
        .bind(request_id)
        .fetch_optional(db)
        .await?;
        Ok(received
            .filter(|received| !received.pays_late && !received.ignores_a_cancel())
            .map(Received::lookup))
    }

    pub fn decides(transfer: &BankTransfer) -> BankAnswer {
        Pretends::of_the_transfer(transfer).sent()
    }

    pub fn checks(bank_account_number: &str, holder: Option<&BusinessNumber>) -> AccountCheck {
        let checked = Pretends::of_the_account(bank_account_number).checked();
        let held_by_another = bank_account_number
            .rsplit_once(HELD_BY)
            .zip(holder)
            .is_some_and(|((_, holds), asked)| holds != asked.as_str());
        if checked == AccountCheck::Confirmed && held_by_another {
            AccountCheck::Refused(AccountRefusal::HolderMismatch)
        } else {
            checked
        }
    }
}

impl Bank for PretendBank {
    fn check_account(
        &self,
        _bank_name: &str,
        bank_account_number: &str,
        holder: Option<&BusinessNumber>,
    ) -> AccountCheck {
        Self::checks(bank_account_number, holder)
    }

    async fn send(&self, transfer: &BankTransfer) -> BankAnswer {
        self.send_while_the_old_sender_is_open(transfer)
            .await
            .unwrap_or(BankAnswer::NoAnswer)
    }

    async fn send_while_the_old_sender_is_open(
        &self,
        transfer: &BankTransfer,
    ) -> Option<BankAnswer> {
        match self.booked(transfer).await {
            Ok(answer) => answer,
            Err(failure) => {
                error!(request_id = transfer.request_id, error = %failure, "The pretend bank did not keep a transfer");
                Some(BankAnswer::NoAnswer)
            }
        }
    }

    async fn inquire(&self, request_id: &str) -> Option<BankLookup> {
        let received = self.received(request_id).await;
        match received {
            Ok(Some(received)) => Some(received.lookup()),
            Ok(None) => Some(BankLookup::NeverReceived),
            Err(failure) => {
                error!(request_id, error = %failure, "The pretend bank did not read what it received");
                None
            }
        }
    }

    async fn cancel(&self, request_id: &str) -> Option<BankLookup> {
        let cancelled = async {
            let mut tx = self.database.begin().await?;
            let answer = Self::cancel_payout(&mut tx, request_id).await?;
            tx.commit().await?;
            Ok::<_, sqlx::Error>(answer)
        };
        match cancelled.await {
            Ok(answer) => answer,
            Err(failure) => {
                error!(request_id, error = %failure, "The pretend bank did not cancel a transfer");
                None
            }
        }
    }
}

#[derive(FromRow)]
struct StatementTotals {
    opening_balance: i64,
    closing_balance: i64,
    line_count: i64,
    credits: String,
    debits: String,
}

#[derive(FromRow)]
struct Booked {
    transaction_number: i64,
    request_id: String,
    amount: i64,
    booked_at: OffsetDateTime,
}

macro_rules! of_the_account {
    () => {
        "FROM (SELECT received.transaction_number, received.request_id, received.received_at, \
                 received.to_account, received.from_account, \
                 CASE WHEN correction.transaction_number IS NULL THEN received.amount \
                      ELSE correction.amount END AS amount \
               FROM pretend_bank_received_transfer received \
               LEFT JOIN pretend_bank_booking_correction correction \
                 ON correction.transaction_number = received.transaction_number \
               WHERE received.money_moved AND NOT received.cancelled) booked \
         WHERE amount IS NOT NULL AND (to_account = $1 OR from_account = $1)"
    };
}

macro_rules! signed {
    () => {
        "CASE WHEN to_account = $1 THEN amount ELSE -amount END"
    };
}

impl PretendBank {
    pub async fn correct_booking(&self, request_id: &str, amount: Option<i64>) {
        if let Err(failure) = self.record_correction(request_id, amount).await {
            error!(request_id, error = %failure, "The pretend bank did not correct its booking");
        }
    }

    async fn record_correction(
        &self,
        request_id: &str,
        amount: Option<i64>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "SELECT attempt_key FROM payout_batch_attempt WHERE attempt_key = $1 FOR UPDATE",
        )
        .bind(request_id)
        .execute(&mut *tx)
        .await?;
        let corrected = sqlx::query(
            "INSERT INTO pretend_bank_booking_correction (transaction_number, amount)
             SELECT transaction_number, $2 FROM pretend_bank_received_transfer WHERE request_id = $1
             ON CONFLICT (transaction_number) DO UPDATE SET amount = EXCLUDED.amount, corrected_at = now()",
        )
        .bind(request_id)
        .bind(amount)
        .execute(&mut *tx)
        .await?;
        if corrected.rows_affected() == 1 {
            super::bank_evidence::hold(
                &mut tx,
                request_id,
                HoldCause::BookingCorrected,
                &self.zone,
            )
            .await?;
            let original: Option<String> = sqlx::query_scalar(
                "SELECT original.request_id FROM pretend_bank_received_transfer corrected
                 JOIN pretend_bank_return link ON link.return_number = corrected.transaction_number
                 JOIN pretend_bank_received_transfer original
                   ON original.transaction_number = link.original_number
                 WHERE corrected.request_id = $1",
            )
            .bind(request_id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(key) = original {
                super::bank_evidence::hold(&mut tx, &key, HoldCause::BookingCorrected, &self.zone)
                    .await?;
            }
        }
        tx.commit().await
    }
}

impl PretendBank {
    async fn issued(&self, account: &str, day: Date) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT now() >= (($2::date + 1)::timestamp AT TIME ZONE $3) \
             AND NOT EXISTS (SELECT 1 FROM pretend_bank_statement_hold \
                 WHERE account = $1 AND day = $2 AND (until IS NULL OR until > now()))",
        )
        .bind(account)
        .bind(day)
        .bind(self.zone.name())
        .fetch_one(self.database.pool())
        .await
    }

    async fn issue(&self, account: &str, day: Date) -> Result<StatementAnswer, sqlx::Error> {
        let mut transaction = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("LOCK TABLE pretend_bank_statement_issue IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *transaction)
            .await?;
        let totals = sqlx::query_as::<_, StatementTotals>(concat!(
            "SELECT coalesce(sum(movement) FILTER (WHERE NOT on_day), 0)::bigint AS opening_balance, \
                    coalesce(sum(movement), 0)::bigint AS closing_balance, \
                    count(*) FILTER (WHERE on_day) AS line_count, \
                    coalesce(sum(movement) FILTER (WHERE on_day AND movement > 0), 0)::text AS credits, \
                    coalesce(-sum(movement) FILTER (WHERE on_day AND movement < 0), 0)::text AS debits \
             FROM (SELECT received_at >= ($2::date::timestamp AT TIME ZONE $3) AS on_day, ",
            signed!(),
            " AS movement ",
            of_the_account!(),
            " AND received_at < (($2::date + 1)::timestamp AT TIME ZONE $3)) movements"
        ))
        .bind(account)
        .bind(day)
        .bind(self.zone.name())
        .fetch_one(&mut *transaction)
        .await?;
        let booked = sqlx::query_as::<_, Booked>(concat!(
            "SELECT transaction_number, request_id, ",
            signed!(),
            " AS amount, received_at AS booked_at ",
            of_the_account!(),
            " AND received_at >= ($2::date::timestamp AT TIME ZONE $3) \
              AND received_at < (($2::date + 1)::timestamp AT TIME ZONE $3) \
             ORDER BY received_at, transaction_number"
        ))
        .bind(account)
        .bind(day)
        .bind(self.zone.name())
        .fetch_all(&mut *transaction)
        .await?;
        let lines: Vec<StatementLine> = booked
            .into_iter()
            .map(|line| StatementLine {
                transaction_number: line.transaction_number,
                request_id: line.request_id,
                amount: line.amount,
                booked_at: line.booked_at,
            })
            .collect();
        let statement = Statement {
            opening_balance: totals.opening_balance,
            closing_balance: totals.closing_balance,
            lines,
        };
        let mut controls = StatementControls {
            account: account.to_owned(),
            day,
            document: String::new(),
            sequence: 0,
            line_count: totals.line_count,
            credits: totals
                .credits
                .parse::<i128>()
                .map_err(|error| sqlx::Error::Decode(error.into()))?,
            debits: totals
                .debits
                .parse::<i128>()
                .map_err(|error| sqlx::Error::Decode(error.into()))?,
        };
        Self::number(&mut transaction, &mut controls, &statement).await?;
        transaction.commit().await?;
        Ok(StatementAnswer::Issued(statement, controls))
    }
}

impl PretendBank {
    async fn number(
        transaction: &mut Transaction<'_, Postgres>,
        controls: &mut StatementControls,
        statement: &Statement,
    ) -> Result<(), sqlx::Error> {
        let last: Option<(i32, String, Vec<u8>)> = sqlx::query_as(
            "SELECT sequence, document, digest FROM pretend_bank_statement_issue \
             WHERE account = $1 AND day = $2 ORDER BY sequence DESC LIMIT 1",
        )
        .bind(&controls.account)
        .bind(controls.day)
        .fetch_optional(&mut **transaction)
        .await?;
        if let Some((sequence, document, digest)) = last {
            controls.sequence = sequence;
            controls.document = document;
            if digest == statement_digest(BANK, CURRENCY, controls, statement) {
                return Ok(());
            }
        }
        controls.sequence = controls.sequence.checked_add(1).ok_or_else(|| {
            sqlx::Error::Protocol("the sequence of the statement is out of range".to_owned())
        })?;
        controls.document = format!(
            "{BANK}/{}/{}/{}",
            controls.account, controls.day, controls.sequence
        );
        sqlx::query(
            "INSERT INTO pretend_bank_statement_issue \
             (account, day, sequence, document, digest, closing_balance) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&controls.account)
        .bind(controls.day)
        .bind(controls.sequence)
        .bind(&controls.document)
        .bind(statement_digest(BANK, CURRENCY, controls, statement).as_slice())
        .bind(statement.closing_balance)
        .execute(&mut **transaction)
        .await
        .map(|_| ())
    }

    async fn issue_list(
        &self,
        account: &str,
        from: Date,
        to: Date,
    ) -> Result<Vec<StatementIssue>, sqlx::Error> {
        let days = std::iter::successors(Some(from), |day| day.next_day());
        for day in days.take_while(|day| *day <= to) {
            if self.issued(account, day).await? {
                self.issue(account, day).await?;
            }
        }
        sqlx::query_as::<_, IssueOfTheBank>(
            "SELECT DISTINCT ON (day) day, sequence, document, digest, closing_balance \
             FROM pretend_bank_statement_issue WHERE account = $1 AND day BETWEEN $2 AND $3 \
             ORDER BY day, sequence DESC",
        )
        .bind(account)
        .bind(from)
        .bind(to)
        .fetch_all(self.database.pool())
        .await?
        .into_iter()
        .map(StatementIssue::try_from)
        .collect()
    }
}

#[derive(FromRow)]
struct IssueOfTheBank {
    day: Date,
    sequence: i32,
    document: String,
    digest: Vec<u8>,
    closing_balance: i64,
}

impl TryFrom<IssueOfTheBank> for StatementIssue {
    type Error = sqlx::Error;

    fn try_from(row: IssueOfTheBank) -> Result<Self, sqlx::Error> {
        Ok(Self {
            day: row.day,
            sequence: row.sequence,
            digest: row
                .digest
                .try_into()
                .map_err(|_| sqlx::Error::Protocol("the digest is not 32 bytes".to_owned()))?,
            document: row.document,
            closing_balance: row.closing_balance,
        })
    }
}

impl Statements for PretendBank {
    async fn statement(&self, account: &str, day: Date) -> StatementAnswer {
        let answer = match self.issued(account, day).await {
            Ok(true) => self.issue(account, day).await,
            Ok(false) => Ok(StatementAnswer::NotIssued),
            Err(failure) => Err(failure),
        };
        answer.unwrap_or_else(|failure| {
            error!(day = %day, error = %failure, "The pretend bank did not read its statement");
            StatementAnswer::NoAnswer
        })
    }

    async fn issues(&self, account: &str, from: Date, to: Date) -> Option<Vec<StatementIssue>> {
        self.issue_list(account, from, to)
            .await
            .inspect_err(|failure| {
                error!(%from, %to, error = %failure, "The pretend bank did not list the statements it issued");
            })
            .ok()
    }
}
