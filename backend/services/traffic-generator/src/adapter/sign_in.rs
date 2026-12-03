use std::fmt;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{
    Client, StatusCode, Url,
    header::{COOKIE, LOCATION, SET_COOKIE},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const FORM: &str = "id=\"kc-form-login\"";
const ACTION: &str = "action=\"";

#[derive(Clone, Debug)]
pub struct Realm {
    pub inside: Url,
    pub outside: Url,
    pub name: &'static str,
    pub client_id: &'static str,
}

impl Realm {
    fn inside(&self, path: &str) -> String {
        format!("{}{path}", origin(&self.inside))
    }

    fn endpoint(&self, name: &str) -> String {
        self.inside(&format!(
            "/realms/{}/protocol/openid-connect/{name}",
            self.name
        ))
    }

    fn form(&self, action: &str) -> Option<String> {
        let path = action.strip_prefix(origin(&self.outside))?;
        path.starts_with(&format!("/realms/{}/", self.name))
            .then(|| self.inside(path))
    }

    fn callback(&self) -> String {
        format!("{}/callback", origin(&self.outside))
    }
}

fn origin(url: &Url) -> &str {
    url.as_str().trim_end_matches('/')
}

#[derive(Debug, PartialEq, Eq)]
pub enum SignInFailed {
    Unanswered(String),
    Refused,
}

impl fmt::Display for SignInFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unanswered(what) => f.write_str(what),
            Self::Refused => f.write_str("the sign-in page refused the account"),
        }
    }
}

impl From<reqwest::Error> for SignInFailed {
    fn from(error: reqwest::Error) -> Self {
        Self::Unanswered(error.without_url().to_string())
    }
}

fn unanswered(what: impl Into<String>) -> SignInFailed {
    SignInFailed::Unanswered(what.into())
}

pub async fn sign_in(
    client: &Client,
    realm: &Realm,
    username: &str,
    credential: &str,
) -> Result<String, SignInFailed> {
    let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let state = Uuid::new_v4().simple().to_string();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let callback = realm.callback();

    let page = client
        .get(realm.endpoint("auth"))
        .query(&[
            ("client_id", realm.client_id),
            ("response_type", "code"),
            ("scope", "openid"),
            ("redirect_uri", &callback),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ])
        .send()
        .await?;
    if page.status() != StatusCode::OK {
        return Err(unanswered(format!(
            "the authorization endpoint answered {}",
            page.status()
        )));
    }
    let cookies = page
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|cookie| cookie.to_str().ok())
        .filter_map(|cookie| cookie.split(';').next())
        .collect::<Vec<_>>()
        .join("; ");
    let action = form_action(&page.text().await?)
        .ok_or_else(|| unanswered("the authorization endpoint showed no sign-in form"))?;
    let action = realm
        .form(&action)
        .ok_or_else(|| unanswered("the sign-in form posts to an address outside the realm"))?;

    let answer = client
        .post(action)
        .header(COOKIE, cookies)
        .form(&[("username", username), ("password", credential)])
        .send()
        .await?;
    if answer.status() == StatusCode::OK {
        return Err(SignInFailed::Refused);
    }
    let location = answer
        .headers()
        .get(LOCATION)
        .and_then(|location| location.to_str().ok())
        .filter(|location| location.starts_with(&callback))
        .and_then(|location| Url::parse(location).ok())
        .ok_or_else(|| {
            unanswered(format!(
                "the sign-in page answered {} without a redirect to the callback",
                answer.status()
            ))
        })?;
    let parameter = |name: &str| {
        location
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if parameter("state").as_deref() != Some(&state) {
        return Err(unanswered("the callback carried another state"));
    }
    let code = parameter("code").ok_or_else(|| unanswered("the callback carried no code"))?;

    let tokens = client
        .post(realm.endpoint("token"))
        .form(&[
            ("client_id", realm.client_id),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &callback),
            ("code_verifier", &verifier),
        ])
        .send()
        .await?;
    if tokens.status() != StatusCode::OK {
        return Err(unanswered(format!(
            "the token endpoint answered {}",
            tokens.status()
        )));
    }
    tokens
        .json::<Value>()
        .await?
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| unanswered("the token endpoint gave no access token"))
}

pub fn form_action(page: &str) -> Option<String> {
    let form = page.find(FORM)?;
    let start = page[..form].rfind('<')?;
    let end = form + page[form..].find('>')?;
    let tag = &page[start..end];
    let action = tag.find(ACTION)? + ACTION.len();
    let length = tag[action..].find('"')?;
    Some(tag[action..action + length].replace("&amp;", "&"))
}

pub fn claim(access_token: &str, name: &str) -> Option<String> {
    let payload = access_token.split('.').nth(1)?;
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    match claims.get(name)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_action_of_the_sign_in_form_whatever_the_order_of_its_attributes() {
        let before = r#"<a href="/x">x</a><form id="kc-form-login" onsubmit="go()" action="http://localhost:8090/realms/customer/login-actions/authenticate?session_code=a&amp;tab_id=b" method="post">"#;
        let after = r#"<form action="/realms/customer/go?a=1&amp;b=2" id="kc-form-login">"#;

        assert_eq!(
            form_action(before).as_deref(),
            Some(
                "http://localhost:8090/realms/customer/login-actions/authenticate?session_code=a&tab_id=b"
            )
        );
        assert_eq!(
            form_action(after).as_deref(),
            Some("/realms/customer/go?a=1&b=2")
        );
        assert_eq!(form_action("<form id=\"other\" action=\"/x\">"), None);
    }

    #[test]
    fn a_form_is_posted_inside_only_when_it_names_the_realm_at_the_address_outside() {
        let realm = Realm {
            inside: Url::parse("http://gateway:8090").unwrap(),
            outside: Url::parse("http://localhost:8090").unwrap(),
            name: "customer",
            client_id: "site",
        };

        assert_eq!(
            realm
                .form("http://localhost:8090/realms/customer/login-actions/authenticate?a=1")
                .as_deref(),
            Some("http://gateway:8090/realms/customer/login-actions/authenticate?a=1")
        );
        for elsewhere in [
            "http://localhost:8090.example.org/realms/customer/login-actions/authenticate",
            "http://localhost:8090@example.org/realms/customer/login-actions/authenticate",
            "http://example.org/realms/customer/login-actions/authenticate",
            "http://localhost:8090/realms/staff/login-actions/authenticate",
            "http://localhost:8090/api/membership/memberships",
            "/realms/customer/login-actions/authenticate",
        ] {
            assert_eq!(realm.form(elsewhere), None, "{elsewhere}");
        }
    }

    #[test]
    fn reads_a_claim_that_is_a_number_or_a_text() {
        let token = |claims: &str| format!("h.{}.s", URL_SAFE_NO_PAD.encode(claims));

        assert_eq!(
            claim(&token(r#"{"membership_id":42}"#), "membership_id").as_deref(),
            Some("42")
        );
        assert_eq!(
            claim(&token(r#"{"membership_id":"7"}"#), "membership_id").as_deref(),
            Some("7")
        );
        assert_eq!(claim(&token(r#"{"sub":"a"}"#), "membership_id"), None);
        assert_eq!(claim("not a token", "membership_id"), None);
    }
}
