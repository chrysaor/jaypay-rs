use jaypay_common::http_client::{HttpClient, Url};

pub struct BankingService {
    client: HttpClient,
    base: Url,
}

impl BankingService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    pub(super) fn client(&self) -> &HttpClient {
        &self.client
    }

    pub(super) fn base(&self) -> &Url {
        &self.base
    }
}
