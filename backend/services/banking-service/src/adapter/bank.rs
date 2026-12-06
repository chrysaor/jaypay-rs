use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use crate::{
    application::{Bank, BankAnswer},
    domain::{BankDecision, BankLookup, BankTransfer, ExternalBankingInfo, Refusal, RefusalCode},
};

pub const REFUSED_ACCOUNT_SUFFIX: &str = "-refused";
pub const PROCESSING_ACCOUNT_SUFFIX: &str = "-processing";
pub const REFUSAL_MESSAGE: &str = "The bank refused the transfer";

#[derive(Default)]
pub struct PretendBank {
    answered: Mutex<HashMap<String, BankAnswer>>,
}

impl PretendBank {
    fn ends_in(transfer: &BankTransfer, suffix: &str) -> bool {
        [
            &transfer.from_bank_account_number,
            &transfer.to_bank_account_number,
        ]
        .into_iter()
        .flatten()
        .any(|number| number.ends_with(suffix))
    }

    fn answer(transfer: &BankTransfer) -> BankAnswer {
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

    fn answered(&self) -> MutexGuard<'_, HashMap<String, BankAnswer>> {
        self.answered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
        self.answered()
            .entry(transfer.request_id.clone())
            .or_insert_with(|| Self::answer(transfer))
            .clone()
    }

    async fn inquire(&self, request_id: &str) -> Option<BankLookup> {
        let decided = |decision, money_moved| BankLookup::Received {
            decision,
            money_moved,
        };
        Some(match self.answered().get(request_id) {
            None => BankLookup::NeverReceived,
            Some(BankAnswer::Accepted) => decided(BankDecision::Accepted, true),
            Some(BankAnswer::NoAnswer) => decided(BankDecision::Accepted, false),
            Some(BankAnswer::Refused(refusal)) => {
                decided(BankDecision::Refused(refusal.clone()), false)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(request_id: &str, account: &str) -> BankTransfer {
        BankTransfer {
            request_id: request_id.to_owned(),
            from_bank_name: Some("jaypay-company".to_owned()),
            from_bank_account_number: Some("123-333-9999".to_owned()),
            to_bank_name: Some("KB".to_owned()),
            to_bank_account_number: Some(account.to_owned()),
            amount: 1000,
        }
    }

    #[tokio::test]
    async fn the_pretend_bank_answers_an_inquiry_with_what_it_did_and_sends_nothing() {
        let bank = PretendBank::default();
        bank.send(&to("landed", "1")).await;
        bank.send(&to("refused", "2-refused")).await;
        bank.send(&to("processing", "3-processing")).await;

        assert_eq!(
            bank.inquire("landed").await.map(|lookup| lookup.name()),
            Some("LANDED")
        );
        assert_eq!(
            bank.inquire("refused").await,
            Some(BankLookup::Received {
                decision: BankDecision::Refused(Refusal {
                    code: RefusalCode::Other,
                    message: REFUSAL_MESSAGE.to_owned(),
                }),
                money_moved: false,
            })
        );
        assert_eq!(
            bank.inquire("processing").await.map(|lookup| lookup.name()),
            Some("STILL_PROCESSING")
        );
        assert_eq!(
            bank.inquire("never-sent").await,
            Some(BankLookup::NeverReceived)
        );
        assert!(!bank.answered().contains_key("never-sent"));
    }
}
