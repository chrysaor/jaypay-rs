use jaypay_common::consumer::{Handler, Refused};
use jaypay_common::event;
use jaypay_common::instant::parse;
use serde::Deserialize;
use std::sync::Arc;
use tracing::warn;
use uuid::Uuid;

use crate::{
    application::{RegionTotalUseCases, StoreFailed},
    domain::Recharge,
};

pub const TOPIC: &str = "jaypay.wallet.recharged";
pub const KIND: &str = "wallet.recharged";
pub const NEWEST_VERSION: u32 = 1;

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
            recharged_at: parse(self.recharged_at.as_deref()?)?,
        })
    }
}

pub const NOT_A_RECHARGE: &str =
    "The record has no message id, recharge id, member, amount or time that can be read";
pub const REFUSED_BY_THE_DATABASE: &str = "PostgreSQL refuses a value of the record";

pub fn recharge(value: Option<&[u8]>) -> Result<Recharge, String> {
    let read = event::read(value, KIND, NEWEST_VERSION).and_then(|event| {
        let id = event.id.clone();
        let mut record: WalletRechargedRecord = event.payload()?;
        if id.is_some() {
            record.message_id = id;
        }
        Ok(record)
    });
    let record = match read {
        Ok(record) => record,
        Err(failure) => {
            warn!(error = %failure, "A wallet recharged record cannot be read");
            return Err(failure);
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
            "A wallet recharged record has no message id, recharge id, member, amount or time"
        );
    }
    recharge.ok_or_else(|| NOT_A_RECHARGE.to_owned())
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
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Refused> {
        let recharge = recharge(value).map_err(Refused::Never)?;
        match self.totals.count(&recharge).await {
            Ok(()) => Ok(()),
            Err(StoreFailed::Invalid) => Err(Refused::Never(REFUSED_BY_THE_DATABASE.to_owned())),
            Err(StoreFailed::Unavailable) => Err(Refused::Later),
        }
    }
}
