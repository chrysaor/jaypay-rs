use std::fmt;

use jaypay_common::http_client::{HttpClient, Method, Url};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    application::{JayPay, NewSession, NotAnswered},
    domain::{Session, SessionId, SessionStatus},
};

pub struct ApiKey(String);

impl ApiKey {
    pub fn parse(value: &str) -> Option<Self> {
        let sendable = !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic());
        sendable.then(|| Self(value.to_owned()))
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(hidden)")
    }
}

pub struct JayPayApi {
    client: HttpClient,
    base: Url,
    key: Option<ApiKey>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Opened<'a> {
    order_id: &'a str,
    amount: i64,
    order_name: &'a str,
    return_url: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answered {
    session_id: String,
    order_id: String,
    amount: i64,
    status: String,
}

#[derive(Deserialize)]
struct Refused {
    error: String,
}

impl Answered {
    fn session(self) -> Option<Session> {
        let status = match self.status.as_str() {
            "OPEN" => SessionStatus::Open,
            "PAID" => SessionStatus::Paid,
            "FAILED" => SessionStatus::Failed,
            "EXPIRED" => SessionStatus::Expired,
            _ => return None,
        };
        Some(Session {
            id: SessionId::parse(&self.session_id)?,
            order_id: self.order_id,
            amount: self.amount,
            status,
        })
    }
}

fn code_of(body: &[u8]) -> String {
    serde_json::from_slice::<Refused>(body)
        .map(|refused| refused.error)
        .ok()
        .filter(|code| {
            code.len() <= 64
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
        })
        .unwrap_or_default()
}

impl JayPayApi {
    pub fn new(client: HttpClient, base: Url, key: Option<ApiKey>) -> Self {
        Self { client, base, key }
    }

    async fn ask(
        &self,
        method: Method,
        route: &'static str,
        variables: &[&str],
        body: Option<&Opened<'_>>,
    ) -> Result<Session, NotAnswered> {
        let Some(key) = &self.key else {
            warn!(route, "the shop holds no API key");
            return Err(NotAnswered);
        };
        let reply = self
            .client
            .exchange(method, &self.base, route, variables, |request| {
                let request = request.bearer_auth(&key.0);
                match body {
                    Some(body) => request.json(body),
                    None => request,
                }
            })
            .await
            .map_err(|unanswered| {
                warn!(error = %unanswered, route, "JayPay did not answer");
                NotAnswered
            })?;
        if !reply.status.is_success() {
            warn!(
                status = reply.status.as_u16(),
                code = code_of(&reply.body),
                route,
                "JayPay refused the request"
            );
            return Err(NotAnswered);
        }
        serde_json::from_slice::<Answered>(&reply.body)
            .ok()
            .and_then(Answered::session)
            .ok_or_else(|| {
                warn!(
                    route,
                    "JayPay answered something that is not a checkout session"
                );
                NotAnswered
            })
    }
}

impl JayPay for JayPayApi {
    async fn open(&self, session: &NewSession<'_>) -> Result<Session, NotAnswered> {
        let body = Opened {
            order_id: session.order_id,
            amount: session.amount,
            order_name: session.order_name,
            return_url: session.return_url,
        };
        self.ask(Method::POST, "/checkout/sessions", &[], Some(&body))
            .await
    }

    async fn find(&self, id: &SessionId) -> Result<Session, NotAnswered> {
        self.ask(
            Method::GET,
            "/checkout/sessions/{sessionId}",
            &[id.as_str()],
            None,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_not_empty_and_fits_in_a_header() {
        assert!(ApiKey::parse("").is_none());
        assert!(ApiKey::parse(" ").is_none());
        assert!(ApiKey::parse("line\nbreak").is_none());
        assert!(ApiKey::parse("printable-1").is_some());
    }

    #[test]
    fn a_key_does_not_print_itself() {
        let value = format!("value-{}", std::process::id());

        assert_eq!(
            format!("{:?}", ApiKey::parse(&value).unwrap()),
            "ApiKey(hidden)"
        );
    }

    #[test]
    fn only_a_code_of_capitals_is_logged() {
        assert_eq!(
            code_of(br#"{"error":"INVALID_API_KEY","message":"x"}"#),
            "INVALID_API_KEY"
        );
        assert_eq!(code_of(br#"{"error":"Bearer abc"}"#), "");
        assert_eq!(code_of(b"<html>"), "");
    }
}
