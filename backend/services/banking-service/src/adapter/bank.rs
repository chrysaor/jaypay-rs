use jaypay_common::database::Database;
use sqlx::FromRow;
use tracing::error;

use crate::{
    application::{Bank, BankAnswer},
    domain::{BankDecision, BankLookup, BankTransfer, ExternalBankingInfo, Refusal, RefusalCode},
};

pub const REFUSED_ACCOUNT_SUFFIX: &str = "-refused";
pub const PROCESSING_ACCOUNT_SUFFIX: &str = "-processing";
pub const REFUSAL_MESSAGE: &str = "The bank refused the transfer";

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
}

impl Received {
    fn of(answer: &BankAnswer) -> Self {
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
        }
    }

    fn lookup(self) -> BankLookup {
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

    fn ends_in(transfer: &BankTransfer, suffix: &str) -> bool {
        [
            &transfer.from_bank_account_number,
            &transfer.to_bank_account_number,
        ]
        .into_iter()
        .flatten()
        .any(|number| number.ends_with(suffix))
    }

    pub fn decides(transfer: &BankTransfer) -> BankAnswer {
        if Self::ends_in(transfer, REFUSED_ACCOUNT_SUFFIX) {
            BankAnswer::Refused(Refusal {
                code: RefusalCode::Other,
                message: REFUSAL_MESSAGE.to_owned(),
            })
        } else if Self::ends_in(transfer, PROCESSING_ACCOUNT_SUFFIX) {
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
        let decided = Received::of(&Self::decides(transfer));
        let received = sqlx::query_as::<_, Received>(
            "INSERT INTO pretend_bank_received_transfer \
             (request_id, bank_decision, money_moved, refusal_code, refusal_message) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (request_id) DO UPDATE SET request_id = EXCLUDED.request_id \
             RETURNING bank_decision, money_moved, refusal_code, refusal_message",
        )
        .bind(&transfer.request_id)
        .bind(&decided.bank_decision)
        .bind(decided.money_moved)
        .bind(&decided.refusal_code)
        .bind(&decided.refusal_message)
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
        let received = sqlx::query_as::<_, Received>(
            "SELECT bank_decision, money_moved, refusal_code, refusal_message \
             FROM pretend_bank_received_transfer WHERE request_id = $1",
        )
        .bind(request_id)
        .fetch_optional(self.database.pool())
        .await;
        match received {
            Ok(Some(received)) => Some(received.lookup()),
            Ok(None) => Some(BankLookup::NeverReceived),
            Err(failure) => {
                error!(request_id, error = %failure, "The pretend bank did not read what it received");
                None
            }
        }
    }
}
