use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::Duration,
};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use time::OffsetDateTime;

use super::{MembershipId, OrderId, ReasonCode, Refund, RefundStatus};

pub const SIGNATURE_TOLERANCE: Duration = Duration::from_secs(300);
pub const LONGEST_WEBHOOK_URL: usize = 2048;
pub const SIGNING_SECRET_PREFIX: &str = "whsec_";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebhookEventType {
    RefundCreated,
    RefundAwaitingApproval,
    RefundSucceeded,
    RefundRefused,
}

impl WebhookEventType {
    pub const ALL: [WebhookEventType; 4] = [
        WebhookEventType::RefundCreated,
        WebhookEventType::RefundAwaitingApproval,
        WebhookEventType::RefundSucceeded,
        WebhookEventType::RefundRefused,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RefundCreated => "refund.created",
            Self::RefundAwaitingApproval => "refund.awaiting_approval",
            Self::RefundSucceeded => "refund.succeeded",
            Self::RefundRefused => "refund.refused",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointStatus {
    Enabled,
    Disabled,
}

impl EndpointStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enabled => "ENABLED",
            Self::Disabled => "DISABLED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Enabled, Self::Disabled]
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryStatus {
    Pending,
    Succeeded,
    Failed,
}

impl DeliveryStatus {
    pub const ALL: [DeliveryStatus; 3] = [
        DeliveryStatus::Pending,
        DeliveryStatus::Succeeded,
        DeliveryStatus::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointChange {
    Created,
    Disabled,
    SigningSecretRotated,
}

impl EndpointChange {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Disabled => "DISABLED",
            Self::SigningSecretRotated => "SIGNING_SECRET_ROTATED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Created, Self::Disabled, Self::SigningSecretRotated]
            .into_iter()
            .find(|change| change.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    Staff(String),
    Member(String),
}

impl Actor {
    pub fn changed_by(&self) -> &'static str {
        match self {
            Self::Staff(_) => "STAFF",
            Self::Member(_) => "MEMBER",
        }
    }

    pub fn staff(&self) -> Option<&str> {
        match self {
            Self::Staff(name) => Some(name),
            Self::Member(_) => None,
        }
    }

    pub fn member(&self) -> Option<&str> {
        match self {
            Self::Staff(_) => None,
            Self::Member(name) => Some(name),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeReason {
    pub code: ReasonCode,
    pub note: String,
    pub reference: Option<String>,
    pub actor: Actor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebhookEndpoint {
    pub id: i64,
    pub merchant: MembershipId,
    pub url: String,
    pub status: EndpointStatus,
    pub created_at: OffsetDateTime,
    pub disabled_at: Option<OffsetDateTime>,
    pub previous_signing_secret_until: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointChangeRecord {
    pub id: i64,
    pub endpoint_id: i64,
    pub merchant: MembershipId,
    pub change: EndpointChange,
    pub url: String,
    pub reason: ChangeReason,
    pub changed_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebhookDelivery {
    pub id: i64,
    pub event_id: String,
    pub event_type: String,
    pub refund_id: i64,
    pub endpoint_id: i64,
    pub merchant: MembershipId,
    pub url: String,
    pub status: DeliveryStatus,
    pub attempts: i32,
    pub last_status_code: Option<i32>,
    pub last_error: Option<String>,
    pub last_tried_at: Option<OffsetDateTime>,
    pub next_attempt_at: Option<OffsetDateTime>,
    pub delivered_at: Option<OffsetDateTime>,
    pub failed_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebhookPolicy {
    pub attempts: i32,
    pub first_retry: Duration,
    pub longest_retry: Duration,
    pub timeout: Duration,
    pub lease: Duration,
    pub previous_secret_lasts: Duration,
    pub senders: usize,
    pub private_addresses_allowed: bool,
}

impl Default for WebhookPolicy {
    fn default() -> Self {
        Self {
            attempts: 12,
            first_retry: Duration::from_secs(30),
            longest_retry: Duration::from_secs(3600),
            timeout: Duration::from_secs(10),
            lease: Duration::from_secs(60),
            previous_secret_lasts: Duration::from_secs(24 * 3600),
            senders: 8,
            private_addresses_allowed: false,
        }
    }
}

impl WebhookPolicy {
    pub fn retry_in(&self, attempt: i32) -> Duration {
        let doublings = u32::try_from(attempt.saturating_sub(1).clamp(0, 30)).unwrap_or(0);
        self.first_retry
            .saturating_mul(2u32.saturating_pow(doublings))
            .min(self.longest_retry)
    }

    pub fn gives_up_after(&self, attempt: i32) -> bool {
        attempt >= self.attempts
    }
}

pub const LONGEST_STATEMENT: Duration = Duration::from_secs(31 * 24 * 3600);
pub const MOST_STATEMENT_LINES: i64 = 10_000;
pub const MOST_WEBHOOK_ENDPOINTS: i64 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatementLineKind {
    Sale,
    Refund,
}

impl StatementLineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sale => "SALE",
            Self::Refund => "REFUND",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Sale, Self::Refund]
            .into_iter()
            .find(|kind| kind.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementLine {
    pub kind: StatementLineKind,
    pub payment_id: i64,
    pub refund_id: Option<i64>,
    pub at: OffsetDateTime,
    pub amount: i64,
    pub fee: i64,
    pub order_id: Option<OrderId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Statement {
    pub lines: Vec<StatementLine>,
    pub sales: i64,
    pub fees: i64,
    pub refunds: i64,
    pub fees_back: i64,
}

impl Statement {
    pub fn of(lines: Vec<StatementLine>) -> Self {
        let mut statement = Self::default();
        for line in &lines {
            match line.kind {
                StatementLineKind::Sale => {
                    statement.sales += line.amount;
                    statement.fees += line.fee;
                }
                StatementLineKind::Refund => {
                    statement.refunds += line.amount;
                    statement.fees_back += line.fee;
                }
            }
        }
        statement.lines = lines;
        statement
    }

    pub fn net(&self) -> i64 {
        self.sales - self.fees - self.refunds + self.fees_back
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn signature(signing_secret: &str, timestamp: i64, body: &str) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(signing_secret.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body.as_bytes());
    hex(&mac.finalize().into_bytes())
}

pub fn signature_header(timestamp: i64, signing_secrets: &[&str], body: &str) -> String {
    let mut header = format!("t={timestamp}");
    for signing_secret in signing_secrets {
        header.push_str(",v1=");
        header.push_str(&signature(signing_secret, timestamp, body));
    }
    header
}

pub fn new_signing_secret(random: [u8; 32]) -> String {
    format!("{SIGNING_SECRET_PREFIX}{}", hex(&random))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlRefused {
    Unreadable,
    NotHttps,
    HasCredentials,
    NotPublic,
}

impl UrlRefused {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unreadable => "INVALID_WEBHOOK_URL",
            Self::NotHttps => "WEBHOOK_URL_NOT_HTTPS",
            Self::HasCredentials => "INVALID_WEBHOOK_URL",
            Self::NotPublic => "WEBHOOK_URL_NOT_PUBLIC",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebhookUrl {
    pub text: String,
    pub scheme: String,
    pub host: String,
    pub has_credentials: bool,
}

impl WebhookUrl {
    pub fn check(&self, private_addresses_allowed: bool) -> Result<(), UrlRefused> {
        if self.text.is_empty() || self.text.chars().count() > LONGEST_WEBHOOK_URL {
            return Err(UrlRefused::Unreadable);
        }
        match self.scheme.as_str() {
            "https" => {}
            "http" if private_addresses_allowed => {}
            "http" => return Err(UrlRefused::NotHttps),
            _ => return Err(UrlRefused::Unreadable),
        }
        if self.has_credentials {
            return Err(UrlRefused::HasCredentials);
        }
        if self.host.is_empty() {
            return Err(UrlRefused::Unreadable);
        }
        if private_addresses_allowed || is_public_host(&self.host) {
            Ok(())
        } else {
            Err(UrlRefused::NotPublic)
        }
    }
}

pub fn is_public_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(address) = bare.parse::<IpAddr>() {
        return is_public(address);
    }
    let lower = bare.to_ascii_lowercase();
    !(lower == "localhost" || lower.ends_with(".localhost") || !lower.contains('.'))
}

pub fn event_of(before: Option<RefundStatus>, after: &Refund) -> Option<WebhookEventType> {
    match (before, after.status) {
        (_, RefundStatus::AwaitingApproval) => Some(WebhookEventType::RefundAwaitingApproval),
        (None | Some(RefundStatus::AwaitingApproval), RefundStatus::Requested) => {
            Some(WebhookEventType::RefundCreated)
        }
        (_, RefundStatus::Succeeded) => Some(WebhookEventType::RefundSucceeded),
        (_, RefundStatus::Refused) => Some(WebhookEventType::RefundRefused),
        _ => None,
    }
}

pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [first, second, third, _] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_unspecified()
        || address.is_broadcast()
        || address.is_documentation()
        || address.is_multicast()
        || first == 0
        || first >= 240
        || (first == 100 && (64..128).contains(&second))
        || (first == 192 && second == 0 && third == 0)
        || (first == 198 && (18..20).contains(&second)))
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    if let Some(mapped) = address.to_ipv4_mapped() {
        return is_public_v4(mapped);
    }
    let segments = address.segments();
    !(address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        || (segments[0] & 0xfe00) == 0xfc00
        || (segments[0] & 0xffc0) == 0xfe80
        || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        || (segments[0] == 0x0064 && segments[1] == 0xff9b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generated() -> String {
        new_signing_secret([7; 32])
    }

    #[test]
    fn a_signature_is_the_hmac_of_the_time_a_dot_and_the_body_and_a_rotation_carries_both() {
        let current = generated();
        let previous = new_signing_secret([9; 32]);
        let body = r#"{"type":"refund.succeeded"}"#;

        let one = signature(&current, 1_796_000_000, body);
        let header = signature_header(1_796_000_000, &[&current, &previous], body);

        assert_eq!(one.len(), 64);
        assert_ne!(one, signature(&current, 1_796_000_001, body));
        assert_ne!(one, signature(&current, 1_796_000_000, "{}"));
        assert_eq!(
            header,
            format!(
                "t=1796000000,v1={one},v1={}",
                signature(&previous, 1_796_000_000, body)
            )
        );
        assert!(current.starts_with(SIGNING_SECRET_PREFIX));
        assert_eq!(current.len(), SIGNING_SECRET_PREFIX.len() + 64);
    }

    fn url(text: &str, scheme: &str, host: &str) -> WebhookUrl {
        WebhookUrl {
            text: text.to_owned(),
            scheme: scheme.to_owned(),
            host: host.to_owned(),
            has_credentials: false,
        }
    }

    #[test]
    fn a_webhook_url_is_https_to_a_public_host_unless_private_addresses_are_allowed() {
        let public = url(
            "https://shop.example.com/hooks",
            "https",
            "shop.example.com",
        );
        assert_eq!(public.check(false), Ok(()));
        assert_eq!(
            url("http://shop.example.com/hooks", "http", "shop.example.com").check(false),
            Err(UrlRefused::NotHttps)
        );
        for host in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "[::1]",
            "[fd00::1]",
            "[fe80::1]",
            "[::ffff:10.0.0.1]",
            "localhost",
            "payment-service",
        ] {
            assert_eq!(
                url("https://x/", "https", host).check(false),
                Err(UrlRefused::NotPublic),
                "{host}"
            );
        }
        assert_eq!(
            WebhookUrl {
                has_credentials: true,
                ..public.clone()
            }
            .check(false),
            Err(UrlRefused::HasCredentials)
        );
        assert_eq!(
            url("ftp://shop.example.com/", "ftp", "shop.example.com").check(false),
            Err(UrlRefused::Unreadable)
        );
        assert_eq!(
            url("http://127.0.0.1:8080/hooks", "http", "127.0.0.1").check(true),
            Ok(())
        );
        assert!(is_public("93.184.216.34".parse().unwrap()));
        assert!(is_public("2606:4700::1".parse().unwrap()));
    }

    #[test]
    fn a_statement_adds_the_sales_and_their_fees_and_takes_off_the_refunds_and_gives_back_their_fees()
     {
        let at = OffsetDateTime::UNIX_EPOCH;
        let line = |kind, amount, fee| StatementLine {
            kind,
            payment_id: 1,
            refund_id: None,
            at,
            amount,
            fee,
            order_id: None,
        };
        let statement = Statement::of(vec![
            line(StatementLineKind::Sale, 10_000, 250),
            line(StatementLineKind::Sale, 4_000, 100),
            line(StatementLineKind::Refund, 4_000, 100),
        ]);

        assert_eq!(
            (
                statement.sales,
                statement.fees,
                statement.refunds,
                statement.fees_back,
                statement.net()
            ),
            (14_000, 350, 4_000, 100, 9_750)
        );
    }

    #[test]
    fn a_retry_waits_twice_as_long_each_time_up_to_the_longest_and_gives_up_after_the_last_attempt()
    {
        let policy = WebhookPolicy::default();

        assert_eq!(policy.retry_in(1), Duration::from_secs(30));
        assert_eq!(policy.retry_in(2), Duration::from_secs(60));
        assert_eq!(policy.retry_in(8), Duration::from_secs(3600));
        assert_eq!(policy.retry_in(40), Duration::from_secs(3600));
        assert!(!policy.gives_up_after(11));
        assert!(policy.gives_up_after(12));
    }
}
