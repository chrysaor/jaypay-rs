use std::time::Duration;

use time::OffsetDateTime;

use super::{Bank, FlowSteps, Members, PaymentService, Store, StoreFailed, Wallet, random};
use crate::domain::{
    Listed, MembershipId, Page, Period,
    webhook::{
        ChangeReason, DeliveryStatus, EndpointChangeRecord, LONGEST_STATEMENT,
        MOST_STATEMENT_LINES, MOST_WEBHOOK_ENDPOINTS, Statement, UrlRefused, WebhookDelivery,
        WebhookEndpoint, WebhookPolicy, WebhookUrl, new_signing_secret, signature_header,
    },
};

pub trait Encryption {
    fn seal(&self, plain: &str) -> String;

    fn open(&self, sealed: &str) -> Option<String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendOutcome {
    pub status_code: Option<u16>,
    pub error: Option<String>,
}

impl SendOutcome {
    pub fn succeeded(&self) -> bool {
        self.status_code
            .is_some_and(|code| (200..300).contains(&code))
    }
}

pub struct OutgoingWebhook<'a> {
    pub url: &'a str,
    pub event_id: &'a str,
    pub event_type: &'a str,
    pub signature: &'a str,
    pub body: &'a str,
    pub timeout: Duration,
}

pub trait WebhookSender {
    fn send(&self, webhook: &OutgoingWebhook<'_>) -> impl Future<Output = SendOutcome> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimedDelivery {
    pub delivery: WebhookDelivery,
    pub lease: String,
    pub body: String,
    pub sealed_signing_secrets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttemptResult {
    Succeeded(u16),
    Retried {
        status_code: Option<u16>,
        error: String,
        retry_in: Duration,
    },
    Failed {
        status_code: Option<u16>,
        error: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndpointActed {
    Acted(WebhookEndpoint),
    NotFound,
    NotEnabled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResendActed {
    Resent(Box<WebhookDelivery>),
    NotFound,
    StillPending,
    EndpointDisabled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebhookBacklog {
    pub failed: i64,
    pub pending: i64,
    pub oldest_pending_age_seconds: i64,
    pub outbox_messages: i64,
    pub outbox_oldest_age_seconds: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WebhookRefused {
    Url(UrlRefused),
    TooManyEndpoints,
    NotFound,
    NotEnabled,
    StillPending,
    StoreFailed,
}

impl From<StoreFailed> for WebhookRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum StatementRefused {
    PeriodRequired,
    PeriodTooLong,
    TooManyLines,
    StoreFailed,
}

impl From<StoreFailed> for StatementRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub trait WebhookStore {
    fn add_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        url: &str,
        sealed_signing_secret: &str,
        most: i64,
        reason: &ChangeReason,
    ) -> impl Future<Output = Result<Option<WebhookEndpoint>, StoreFailed>> + Send;

    fn webhook_endpoints(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<WebhookEndpoint>, StoreFailed>> + Send;

    fn disable_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        id: i64,
        reason: &ChangeReason,
    ) -> impl Future<Output = Result<EndpointActed, StoreFailed>> + Send;

    fn rotate_signing_secret(
        &self,
        merchant: &MembershipId,
        id: i64,
        sealed_signing_secret: &str,
        previous_lasts: Duration,
        reason: &ChangeReason,
    ) -> impl Future<Output = Result<EndpointActed, StoreFailed>> + Send;

    fn webhook_endpoint_changes(
        &self,
        merchant: &MembershipId,
        id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Option<Vec<EndpointChangeRecord>>, StoreFailed>> + Send;

    fn webhook_deliveries(
        &self,
        merchant: Option<&MembershipId>,
        status: Option<DeliveryStatus>,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<WebhookDelivery>, StoreFailed>> + Send;

    fn resend_webhook_delivery(
        &self,
        merchant: Option<&MembershipId>,
        id: i64,
        reason: &ChangeReason,
    ) -> impl Future<Output = Result<ResendActed, StoreFailed>> + Send;

    fn claim_webhook_deliveries(
        &self,
        limit: i64,
        lease: Duration,
        attempts: i32,
    ) -> impl Future<Output = Result<Vec<ClaimedDelivery>, StoreFailed>> + Send;

    fn record_webhook_attempt(
        &self,
        id: i64,
        lease: &str,
        result: &AttemptResult,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn webhook_backlog(&self) -> impl Future<Output = Result<WebhookBacklog, StoreFailed>> + Send;

    fn statement_lines(
        &self,
        merchant: &MembershipId,
        from: OffsetDateTime,
        to: OffsetDateTime,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<crate::domain::webhook::StatementLine>, StoreFailed>> + Send;
}

pub trait WebhookUseCases: Send + Sync + 'static {
    fn add_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        url: WebhookUrl,
        reason: ChangeReason,
    ) -> impl Future<Output = Result<(WebhookEndpoint, String), WebhookRefused>> + Send;

    fn webhook_endpoints(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<WebhookEndpoint>, StoreFailed>> + Send;

    fn disable_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        id: i64,
        reason: ChangeReason,
    ) -> impl Future<Output = Result<WebhookEndpoint, WebhookRefused>> + Send;

    fn rotate_signing_secret(
        &self,
        merchant: &MembershipId,
        id: i64,
        reason: ChangeReason,
    ) -> impl Future<Output = Result<(WebhookEndpoint, String), WebhookRefused>> + Send;

    fn webhook_endpoint_changes(
        &self,
        merchant: &MembershipId,
        id: i64,
        page: Page,
    ) -> impl Future<Output = Result<Listed<EndpointChangeRecord>, WebhookRefused>> + Send;

    fn webhook_deliveries(
        &self,
        merchant: Option<&MembershipId>,
        status: Option<DeliveryStatus>,
        page: Page,
    ) -> impl Future<Output = Result<Listed<WebhookDelivery>, StoreFailed>> + Send;

    fn resend_webhook_delivery(
        &self,
        merchant: Option<&MembershipId>,
        id: i64,
        reason: ChangeReason,
    ) -> impl Future<Output = Result<WebhookDelivery, WebhookRefused>> + Send;

    fn statement(
        &self,
        merchant: &MembershipId,
        period: Period,
    ) -> impl Future<Output = Result<Statement, StatementRefused>> + Send;
}

impl<S, M, W, B, F, H, E> PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Sync,
    M: Members + Sync,
    W: Wallet + Sync,
    B: Bank + Sync,
    F: FlowSteps + Sync,
    H: WebhookSender + Sync,
    E: Encryption + Sync,
{
    pub fn webhook_policy(&self) -> WebhookPolicy {
        self.webhooks
    }

    pub async fn claim_webhooks(&self, limit: usize) -> Result<Vec<ClaimedDelivery>, StoreFailed> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.store
            .claim_webhook_deliveries(
                i64::try_from(limit).unwrap_or(i64::MAX),
                self.webhooks.lease,
                self.webhooks.attempts,
            )
            .await
    }

    pub async fn send_webhook(&self, claimed: &ClaimedDelivery) -> Result<bool, StoreFailed> {
        let delivery = &claimed.delivery;
        let opened: Option<Vec<String>> = claimed
            .sealed_signing_secrets
            .iter()
            .map(|sealed| self.encryption.open(sealed))
            .collect();
        let outcome = match opened {
            Some(signing_secrets) if !signing_secrets.is_empty() => {
                let names: Vec<&str> = signing_secrets.iter().map(String::as_str).collect();
                let signature = signature_header(
                    OffsetDateTime::now_utc().unix_timestamp(),
                    &names,
                    &claimed.body,
                );
                failpoint!(self, WEBHOOK_BEFORE_SEND);
                let outcome = self
                    .sender
                    .send(&OutgoingWebhook {
                        url: &delivery.url,
                        event_id: &delivery.event_id,
                        event_type: &delivery.event_type,
                        signature: &signature,
                        body: &claimed.body,
                        timeout: self.webhooks.timeout,
                    })
                    .await;
                failpoint!(self, WEBHOOK_AFTER_SEND);
                outcome
            }
            _ => SendOutcome {
                status_code: None,
                error: Some("The signing secret of the endpoint could not be opened".to_owned()),
            },
        };
        let result = if outcome.succeeded() {
            AttemptResult::Succeeded(outcome.status_code.unwrap_or_default())
        } else {
            let error = outcome.error.clone().unwrap_or_else(|| {
                format!(
                    "The endpoint answered {}",
                    outcome.status_code.unwrap_or_default()
                )
            });
            if self.webhooks.gives_up_after(delivery.attempts) {
                AttemptResult::Failed {
                    status_code: outcome.status_code,
                    error,
                }
            } else {
                AttemptResult::Retried {
                    status_code: outcome.status_code,
                    error,
                    retry_in: self.webhooks.retry_in(delivery.attempts),
                }
            }
        };
        self.store
            .record_webhook_attempt(delivery.id, &claimed.lease, &result)
            .await
    }

    pub async fn deliver_webhooks(&self) -> Result<usize, StoreFailed> {
        let claimed = self.claim_webhooks(self.webhooks.senders).await?;
        for one in &claimed {
            self.send_webhook(one).await?;
        }
        Ok(claimed.len())
    }

    pub async fn webhook_backlog(&self) -> Result<WebhookBacklog, StoreFailed> {
        self.store.webhook_backlog().await
    }

    fn new_sealed_signing_secret(&self) -> (String, String) {
        let signing_secret = new_signing_secret(random());
        let sealed = self.encryption.seal(&signing_secret);
        (signing_secret, sealed)
    }
}

impl<S, M, W, B, F, H, E> WebhookUseCases for PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Send + Sync + 'static,
    M: Members + Send + Sync + 'static,
    W: Wallet + Send + Sync + 'static,
    B: Bank + Send + Sync + 'static,
    F: FlowSteps + Send + Sync + 'static,
    H: WebhookSender + Send + Sync + 'static,
    E: Encryption + Send + Sync + 'static,
{
    async fn add_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        url: WebhookUrl,
        reason: ChangeReason,
    ) -> Result<(WebhookEndpoint, String), WebhookRefused> {
        url.check(self.webhooks.private_addresses_allowed)
            .map_err(WebhookRefused::Url)?;
        let (signing_secret, sealed) = self.new_sealed_signing_secret();
        let endpoint = self
            .store
            .add_webhook_endpoint(
                merchant,
                &url.text,
                &sealed,
                MOST_WEBHOOK_ENDPOINTS,
                &reason,
            )
            .await?
            .ok_or(WebhookRefused::TooManyEndpoints)?;
        Ok((endpoint, signing_secret))
    }

    async fn webhook_endpoints(
        &self,
        merchant: &MembershipId,
    ) -> Result<Vec<WebhookEndpoint>, StoreFailed> {
        self.store.webhook_endpoints(merchant).await
    }

    async fn disable_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        id: i64,
        reason: ChangeReason,
    ) -> Result<WebhookEndpoint, WebhookRefused> {
        endpoint_acted(
            self.store
                .disable_webhook_endpoint(merchant, id, &reason)
                .await?,
        )
    }

    async fn rotate_signing_secret(
        &self,
        merchant: &MembershipId,
        id: i64,
        reason: ChangeReason,
    ) -> Result<(WebhookEndpoint, String), WebhookRefused> {
        let (signing_secret, sealed) = self.new_sealed_signing_secret();
        let endpoint = endpoint_acted(
            self.store
                .rotate_signing_secret(
                    merchant,
                    id,
                    &sealed,
                    self.webhooks.previous_secret_lasts,
                    &reason,
                )
                .await?,
        )?;
        Ok((endpoint, signing_secret))
    }

    async fn webhook_endpoint_changes(
        &self,
        merchant: &MembershipId,
        id: i64,
        page: Page,
    ) -> Result<Listed<EndpointChangeRecord>, WebhookRefused> {
        let found = self
            .store
            .webhook_endpoint_changes(merchant, id, page.before, page.one_more())
            .await?
            .ok_or(WebhookRefused::NotFound)?;
        Ok(page.cut(found, |change| change.id))
    }

    async fn webhook_deliveries(
        &self,
        merchant: Option<&MembershipId>,
        status: Option<DeliveryStatus>,
        page: Page,
    ) -> Result<Listed<WebhookDelivery>, StoreFailed> {
        let found = self
            .store
            .webhook_deliveries(merchant, status, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |delivery| delivery.id))
    }

    async fn resend_webhook_delivery(
        &self,
        merchant: Option<&MembershipId>,
        id: i64,
        reason: ChangeReason,
    ) -> Result<WebhookDelivery, WebhookRefused> {
        match self
            .store
            .resend_webhook_delivery(merchant, id, &reason)
            .await?
        {
            ResendActed::Resent(delivery) => Ok(*delivery),
            ResendActed::NotFound => Err(WebhookRefused::NotFound),
            ResendActed::StillPending => Err(WebhookRefused::StillPending),
            ResendActed::EndpointDisabled => Err(WebhookRefused::NotEnabled),
        }
    }

    async fn statement(
        &self,
        merchant: &MembershipId,
        period: Period,
    ) -> Result<Statement, StatementRefused> {
        let (Some(from), Some(to)) = (period.from, period.to) else {
            return Err(StatementRefused::PeriodRequired);
        };
        if to - from > LONGEST_STATEMENT {
            return Err(StatementRefused::PeriodTooLong);
        }
        let lines = self
            .store
            .statement_lines(merchant, from, to, MOST_STATEMENT_LINES + 1)
            .await?;
        if i64::try_from(lines.len()).unwrap_or(i64::MAX) > MOST_STATEMENT_LINES {
            return Err(StatementRefused::TooManyLines);
        }
        Ok(Statement::of(lines))
    }
}

fn endpoint_acted(acted: EndpointActed) -> Result<WebhookEndpoint, WebhookRefused> {
    match acted {
        EndpointActed::Acted(endpoint) => Ok(endpoint),
        EndpointActed::NotFound => Err(WebhookRefused::NotFound),
        EndpointActed::NotEnabled => Err(WebhookRefused::NotEnabled),
    }
}
