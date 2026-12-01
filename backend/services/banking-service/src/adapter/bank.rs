use std::{collections::HashMap, sync::Mutex};

use crate::{
    application::{Bank, BankAnswer},
    domain::{BankTransfer, ExternalBankingInfo},
};

pub const REFUSED_ACCOUNT_SUFFIX: &str = "-refused";

#[derive(Default)]
pub struct PretendBank {
    answered: Mutex<HashMap<String, BankAnswer>>,
}

impl PretendBank {
    fn refuses(bank_account_number: Option<&str>) -> bool {
        bank_account_number.is_some_and(|number| number.ends_with(REFUSED_ACCOUNT_SUFFIX))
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
        let mut answered = self
            .answered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *answered
            .entry(transfer.request_id.clone())
            .or_insert_with(|| {
                if Self::refuses(transfer.from_bank_account_number.as_deref())
                    || Self::refuses(transfer.to_bank_account_number.as_deref())
                {
                    BankAnswer::Refused
                } else {
                    BankAnswer::Accepted
                }
            })
    }
}
