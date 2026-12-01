use std::sync::Arc;

use chrono::{DateTime, Utc};
use jaypay_common::consumer::{Handler, Retry};
use serde::Deserialize;
use tracing::warn;
use uuid::Uuid;

use crate::{
    application::{RegionTotalUseCases, StoreFailed},
    domain::Recharge,
};

pub const TOPIC: &str = "jaypay.wallet.recharged";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WalletRechargedRecord {
    message_id: Option<String>,
    recharging_request_id: Option<String>,
    membership_id: Option<String>,
    amount: Option<i64>,
    recharged_at: Option<String>,
}

impl WalletRechargedRecord {
    fn recharge(self) -> Option<Recharge> {
        Some(Recharge {
            message_id: Uuid::parse_str(self.message_id.as_deref()?).ok()?,
            recharging_request_id: self.recharging_request_id?,
            membership_id: self.membership_id?,
            amount: self.amount?,
            recharged_at: DateTime::parse_from_rfc3339(self.recharged_at.as_deref()?)
                .ok()?
                .with_timezone(&Utc),
        })
    }
}

pub fn recharge(value: Option<&[u8]>) -> Option<Recharge> {
    let record = match serde_json::from_slice::<WalletRechargedRecord>(value.unwrap_or_default()) {
        Ok(record) => record,
        Err(failure) => {
            warn!(error = %failure, "Skipped a wallet recharged record that is not JSON of a recharge");
            return None;
        }
    };
    let (message_id, recharging_request_id) = (
        record.message_id.clone(),
        record.recharging_request_id.clone(),
    );
    let recharge = record.recharge();
    if recharge.is_none() {
        warn!(
            message_id,
            recharging_request_id,
            "Skipped a wallet recharged record without a message id, a recharge id, a member, an amount or a time"
        );
    }
    recharge
}

pub struct WalletRechargedRecords<S> {
    totals: Arc<S>,
}

impl<S> WalletRechargedRecords<S> {
    pub fn new(totals: Arc<S>) -> Self {
        Self { totals }
    }
}

impl<S: RegionTotalUseCases> Handler for WalletRechargedRecords<S> {
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Retry> {
        let Some(recharge) = recharge(value) else {
            return Ok(());
        };
        match self.totals.count(&recharge).await {
            Ok(()) | Err(StoreFailed::Invalid) => Ok(()),
            Err(StoreFailed::Unavailable) => Err(Retry),
        }
    }
}
