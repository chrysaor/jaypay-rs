use jaypay_common::database::Database;
use sqlx::FromRow;
use tracing::error;

use crate::{
    application::{Bank, BankAnswer},
    domain::{BankDecision, BankLookup, BankTransfer, ExternalBankingInfo, Refusal, RefusalCode},
};

pub const REFUSED_ACCOUNT_SUFFIX: &str = "-refused";
pub const PROCESSING_ACCOUNT_SUFFIX: &str = "-processing";
pub const UNCANCELLABLE_ACCOUNT_SUFFIX: &str = "-uncancellable";
pub const REFUSED_BUT_MOVED_ACCOUNT_SUFFIX: &str = "-refused-moved";
pub const PAYS_LATE_ACCOUNT_SUFFIX: &str = "-pays-late";
pub const REFUSAL_MESSAGE: &str = "The bank refused the transfer";
pub const CANCELLED_MESSAGE: &str = "The bank cancelled the transfer before it moved any money";

pub fn refused_as_account_suffix(code: RefusalCode) -> String {
    format!("-refused-{}", code.name().to_lowercase().replace('_', "-"))
}

const ACCEPTED: &str = "ACCEPTED";
const REFUSED: &str = "REFUSED";

pub struct PretendBank {
    database: Database,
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
    pub fn new(database: Database) -> Self {
        Self { database }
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

    fn ends_in(transfer: &BankTransfer, suffix: &str) -> bool {
        [
            &transfer.from_bank_account_number,
            &transfer.to_bank_account_number,
        ]
        .into_iter()
        .flatten()
        .any(|number| number.ends_with(suffix))
    }

    fn refusal_named(transfer: &BankTransfer) -> Option<RefusalCode> {
        RefusalCode::ALL
            .into_iter()
            .find(|code| Self::ends_in(transfer, &refused_as_account_suffix(*code)))
    }

    fn received_for(transfer: &BankTransfer) -> Received {
        let pays_late = Self::ends_in(transfer, PAYS_LATE_ACCOUNT_SUFFIX);
        let mut received = Received::of(
            &Self::decides(transfer),
            !Self::ends_in(transfer, UNCANCELLABLE_ACCOUNT_SUFFIX) && !pays_late,
        );
        received.pays_late = pays_late;
        if Self::ends_in(transfer, REFUSED_BUT_MOVED_ACCOUNT_SUFFIX) {
            received.bank_decision = REFUSED.to_owned();
            received.money_moved = true;
            received.refusal_code = Some(RefusalCode::Other.name().to_owned());
            received.refusal_message = Some(REFUSAL_MESSAGE.to_owned());
        }
        received
    }

    pub fn decides(transfer: &BankTransfer) -> BankAnswer {
        if let Some(code) = Self::refusal_named(transfer) {
            BankAnswer::Refused(Refusal {
                code,
                message: REFUSAL_MESSAGE.to_owned(),
            })
        } else if Self::ends_in(transfer, REFUSED_BUT_MOVED_ACCOUNT_SUFFIX)
            || Self::ends_in(transfer, PAYS_LATE_ACCOUNT_SUFFIX)
        {
            BankAnswer::NoAnswer
        } else if Self::ends_in(transfer, REFUSED_ACCOUNT_SUFFIX) {
            BankAnswer::Refused(Refusal {
                code: RefusalCode::Other,
                message: REFUSAL_MESSAGE.to_owned(),
            })
        } else if Self::ends_in(transfer, PROCESSING_ACCOUNT_SUFFIX)
            || Self::ends_in(transfer, UNCANCELLABLE_ACCOUNT_SUFFIX)
        {
            BankAnswer::NoAnswer
        } else {
            BankAnswer::Accepted
        }
    }
}

impl Bank for PretendBank {
    fn account_info(
        &self,
        bank_name: Option<String>,
        bank_account_number: Option<String>,
    ) -> ExternalBankingInfo {
        ExternalBankingInfo {
            bank_name,
            bank_account_number,
            valid: true,
        }
    }

    async fn send(&self, transfer: &BankTransfer) -> BankAnswer {
        let decided = Self::received_for(transfer);
        let received = sqlx::query_as::<_, Received>(concat!(
            "INSERT INTO pretend_bank_received_transfer \
             (request_id, bank_decision, money_moved, refusal_code, refusal_message, answers_cancel, pays_late) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (request_id) DO UPDATE SET request_id = EXCLUDED.request_id \
             RETURNING ",
            received!()
        ))
        .bind(&transfer.request_id)
        .bind(&decided.bank_decision)
        .bind(decided.money_moved)
        .bind(&decided.refusal_code)
        .bind(&decided.refusal_message)
        .bind(decided.answers_cancel)
        .bind(decided.pays_late)
        .fetch_one(self.database.pool())
        .await;
        match received {
            Ok(received) => received.answer(),
            Err(failure) => {
                error!(request_id = transfer.request_id, error = %failure, "The pretend bank did not keep a transfer");
                BankAnswer::NoAnswer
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
        let cancelled = sqlx::query(
            "INSERT INTO pretend_bank_received_transfer AS received \
             (request_id, bank_decision, money_moved, cancelled) VALUES ($1, $2, false, true) \
             ON CONFLICT (request_id) DO UPDATE SET cancelled = true \
             WHERE received.bank_decision = $2 AND NOT received.money_moved \
               AND received.answers_cancel",
        )
        .bind(request_id)
        .bind(ACCEPTED)
        .execute(self.database.pool())
        .await;
        if let Err(failure) = cancelled {
            error!(request_id, error = %failure, "The pretend bank did not cancel a transfer");
            return None;
        }
        let paid = sqlx::query(
            "UPDATE pretend_bank_received_transfer SET money_moved = true \
             WHERE request_id = $1 AND pays_late AND bank_decision = $2 AND NOT cancelled",
        )
        .bind(request_id)
        .bind(ACCEPTED)
        .execute(self.database.pool())
        .await;
        if let Err(failure) = paid {
            error!(request_id, error = %failure, "The pretend bank did not pay a transfer late");
            return None;
        }
        match self.received(request_id).await {
            Ok(Some(received)) if received.pays_late || received.ignores_a_cancel() => None,
            Ok(Some(received)) => Some(received.lookup()),
            Ok(None) => None,
            Err(failure) => {
                error!(request_id, error = %failure, "The pretend bank did not read what it received");
                None
            }
        }
    }
}
