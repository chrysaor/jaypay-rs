use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant, Version};

use crate::{
    application::{Remittances, StoreFailed},
    company_account,
    domain::BankTransfer,
};

pub struct RemittanceService {
    client: HttpClient,
    base: Url,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    remittance_id: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Proof {
    remittance_id: String,
    request_id: String,
    destination_bank: String,
    destination_account: String,
    amount: i64,
}

impl RemittanceService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Remittances for RemittanceService {
    async fn prove(&self, transfer: &BankTransfer) -> Result<Uuid, StoreFailed> {
        let remittance_id = transfer
            .request_id
            .strip_prefix("remittance-")
            .and_then(|id| id.strip_suffix("-transfer"))
            .ok_or(StoreFailed)?;
        let id = Uuid::try_parse(remittance_id).map_err(|_| StoreFailed)?;
        if id.to_string() != remittance_id
            || id.get_variant() != Variant::RFC4122
            || !matches!(id.get_version(), Some(Version::Random | Version::SortRand))
        {
            return Err(StoreFailed);
        }
        let reply = self
            .client
            .exchange(
                Method::POST,
                &self.base,
                "/remittance/transfer-proof",
                &[],
                |request| request.json(&Request { remittance_id }),
            )
            .await
            .map_err(|_| StoreFailed)?;
        if reply.status != StatusCode::OK || !reply.body.trim_ascii_start().starts_with(b"{") {
            return Err(StoreFailed);
        }
        let proof: Proof = serde_json::from_slice(&reply.body).map_err(|_| StoreFailed)?;
        let proven = company_account().send(
            &proof.request_id,
            Some(proof.destination_bank),
            Some(proof.destination_account),
            proof.amount,
        );
        if proof.remittance_id != remittance_id || proven != *transfer {
            return Err(StoreFailed);
        }
        Ok(id)
    }
}
