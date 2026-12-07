use jaypay_common::http_client::{HttpClient, Method, RawReply, RequestBuilder, Unanswered, Url};
use serde_json::{Value, json};
use tracing::{error, warn};

use crate::{
    application::{AccountMade, AccountsFailed, CustomerAccounts},
    domain::SignUp,
};

const TOKEN: &str = "/realms/{realm}/protocol/openid-connect/token";
const USERS: &str = "/admin/realms/{realm}/users";
const USER: &str = "/admin/realms/{realm}/users/{id}";
const PASSWORD: &str = "/admin/realms/{realm}/users/{id}/reset-password";
const EMAIL_TAKEN_ON_CREATE: &str = "An account with this email address exists. Sign in with it.";
const EMAIL_TAKEN_ON_CHANGE: &str = "Another account has this email address, so nothing changed.";

#[derive(Clone, Debug)]
pub struct AccountSettings {
    pub url: Url,
    pub realm: String,
    pub client_id: String,
    pub client_secret: String,
}

pub struct Keycloak {
    client: HttpClient,
    settings: AccountSettings,
}

impl Keycloak {
    pub fn new(client: HttpClient, settings: AccountSettings) -> Self {
        Self { client, settings }
    }

    async fn send(
        &self,
        method: Method,
        route: &'static str,
        id: Option<&str>,
        prepare: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<RawReply, Unanswered> {
        let realm = self.settings.realm.as_str();
        let variables: &[&str] = match id {
            Some(id) => &[realm, id],
            None => &[realm],
        };
        self.client
            .exchange(method, &self.settings.url, route, variables, prepare)
            .await
    }

    async fn service_token(&self) -> Result<String, AccountsFailed> {
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", self.settings.client_id.as_str()),
            ("client_secret", self.settings.client_secret.as_str()),
        ];
        let reply = self
            .send(Method::POST, TOKEN, None, |request| request.form(&form))
            .await
            .map_err(|unanswered| not_available("the service token", &unanswered))?;
        if !reply.status.is_success() {
            return Err(failure(reply.status.as_u16(), &[400, 401, 403]));
        }
        serde_json::from_slice::<Value>(&reply.body)
            .ok()
            .and_then(|answer| answer["access_token"].as_str().map(str::to_owned))
            .ok_or_else(|| {
                warn!(
                    status = reply.status.as_u16(),
                    "Keycloak gave no service token"
                );
                AccountsFailed::NotAvailable
            })
    }

    async fn find_account(
        &self,
        token: &str,
        membership_id: &str,
    ) -> Result<Option<Value>, AccountsFailed> {
        let query = [
            ("briefRepresentation", "false".to_owned()),
            ("q", format!("membership_id:{membership_id}")),
        ];
        let reply = self
            .send(Method::GET, USERS, None, |request| {
                request.bearer_auth(token).query(&query)
            })
            .await
            .map_err(|unanswered| not_available("the accounts", &unanswered))?;
        if !reply.status.is_success() {
            return Err(failure(reply.status.as_u16(), &[401, 403]));
        }
        let users: Value = if reply.body.trim_ascii().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&reply.body).map_err(|_| {
                warn!("Keycloak answered an unreadable list of users");
                AccountsFailed::NotAvailable
            })?
        };
        Ok(elements(&users)
            .into_iter()
            .find(|user| {
                elements(&user["attributes"]["membership_id"])
                    .into_iter()
                    .any(|named| text_of(named) == membership_id)
            })
            .cloned())
    }
}

impl Keycloak {
    async fn rename(
        &self,
        token: &str,
        mut account: Value,
        email: &str,
        name: &str,
    ) -> Result<String, AccountsFailed> {
        account["username"] = json!(email);
        account["email"] = json!(email);
        account["firstName"] = json!(name);
        let id = text_of(&account["id"]);
        let reply = self
            .send(Method::PUT, USER, Some(&id), |request| {
                request.bearer_auth(token).json(&account)
            })
            .await
            .map_err(unanswered)?;
        accepted(&reply, EMAIL_TAKEN_ON_CHANGE)?;
        Ok(id)
    }

    async fn take_over(
        &self,
        token: &str,
        membership_id: &str,
        sign_up: &SignUp,
    ) -> Result<AccountMade, AccountsFailed> {
        let found = self
            .find_account(token, membership_id)
            .await
            .map_err(|_| AccountsFailed::OutcomeUnknown)?;
        let Some(account) = found else {
            return Err(AccountsFailed::Refused {
                error: "EMAIL_TAKEN",
                message: EMAIL_TAKEN_ON_CREATE.to_owned(),
            });
        };
        let id = self
            .rename(token, account, &sign_up.email, &sign_up.name)
            .await?;
        let credential =
            json!({ "type": "password", "value": sign_up.password, "temporary": false });
        let reply = self
            .send(Method::PUT, PASSWORD, Some(&id), |request| {
                request.bearer_auth(token).json(&credential)
            })
            .await
            .map_err(unanswered)?;
        accepted(&reply, EMAIL_TAKEN_ON_CHANGE)?;
        Ok(AccountMade::Existing)
    }
}

impl CustomerAccounts for Keycloak {
    async fn create(
        &self,
        membership_id: &str,
        sign_up: &SignUp,
    ) -> Result<AccountMade, AccountsFailed> {
        let token = self.service_token().await?;
        let user = json!({
            "username": sign_up.email,
            "email": sign_up.email,
            "firstName": sign_up.name,
            "emailVerified": false,
            "enabled": true,
            "attributes": { "membership_id": [membership_id] },
            "credentials": [{ "type": "password", "value": sign_up.password, "temporary": false }],
        });
        let reply = self
            .send(Method::POST, USERS, None, |request| {
                request.bearer_auth(&token).json(&user)
            })
            .await
            .map_err(unanswered)?;
        if reply.status.as_u16() == 409 {
            return self.take_over(&token, membership_id, sign_up).await;
        }
        accepted(&reply, EMAIL_TAKEN_ON_CREATE).map(|()| AccountMade::New)
    }

    async fn has_account(&self, membership_id: &str) -> Result<bool, AccountsFailed> {
        let token = self.service_token().await?;
        Ok(self.find_account(&token, membership_id).await?.is_some())
    }

    async fn change(
        &self,
        membership_id: &str,
        email: &str,
        name: &str,
    ) -> Result<(), AccountsFailed> {
        let token = self.service_token().await?;
        let Some(account) = self.find_account(&token, membership_id).await? else {
            return Ok(());
        };
        self.rename(&token, account, email, name).await.map(|_| ())
    }
}

fn elements(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(fields) => fields.values().collect(),
        _ => Vec::new(),
    }
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => "null".to_owned(),
        Value::Array(_) | Value::Object(_) => String::new(),
    }
}

fn accepted(reply: &RawReply, email_taken: &str) -> Result<(), AccountsFailed> {
    match reply.status.as_u16() {
        _ if reply.status.is_success() => Ok(()),
        409 => Err(AccountsFailed::Refused {
            error: "EMAIL_TAKEN",
            message: email_taken.to_owned(),
        }),
        400 => Err(refusal(&reply.body)),
        status => Err(failure(status, &[401, 403])),
    }
}

fn refusal(body: &[u8]) -> AccountsFailed {
    let answer: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    if text_of(&answer["error"]).starts_with("invalidPassword") {
        return AccountsFailed::Refused {
            error: "PASSWORD_REFUSED",
            message: missing_is_empty(&answer["error_description"]),
        };
    }
    AccountsFailed::Refused {
        error: "ACCOUNT_REFUSED",
        message: "The account was refused. Check the email address.".to_owned(),
    }
}

fn missing_is_empty(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        present => text_of(present),
    }
}

fn failure(status: u16, refusals_of_the_service: &[u16]) -> AccountsFailed {
    if refusals_of_the_service.contains(&status) {
        error!(
            status,
            "Keycloak refused membership-service, so its client has to be fixed"
        );
        return AccountsFailed::RefuseTheService;
    }
    warn!(status, "Keycloak did not take the request");
    AccountsFailed::NotAvailable
}

fn not_available(asked: &str, unanswered: &Unanswered) -> AccountsFailed {
    warn!(error = %unanswered, "Keycloak did not answer about {asked}");
    AccountsFailed::NotAvailable
}

fn unanswered(unanswered: Unanswered) -> AccountsFailed {
    match &unanswered {
        Unanswered::Transport(failure) if failure.is_connect() => {
            not_available("an account", &unanswered)
        }
        _ => {
            warn!(error = %unanswered, "Keycloak did not answer in time about an account");
            AccountsFailed::OutcomeUnknown
        }
    }
}
