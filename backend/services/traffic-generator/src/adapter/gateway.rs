use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use jaypay_common::staff::SERVICE_HEADER;
use reqwest::{
    Client, Method, StatusCode, Url,
    header::{HeaderMap, HeaderValue},
    redirect::Policy,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    NAME,
    adapter::sign_in::{Realm, SignInFailed, claim, sign_in},
    application::{Outcome, Site, Unanswered},
    domain::{Customer, business_number_of},
};

const TOKEN_USED_FOR: Duration = Duration::from_secs(40);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const BANK: &str = "Jay Bank";
const ADDRESS: &str = "Traffic";
const MEMBER_CLAIM: &str = "membership_id";
const REPRESENTATIVE: &str = "Traffic Representative";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Member {
    Customer(Customer),
    Merchant,
}

impl Member {
    const ALL: [Self; 3] = [
        Self::Customer(Customer::First),
        Self::Customer(Customer::Second),
        Self::Merchant,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Customer(Customer::First) => "first",
            Self::Customer(Customer::Second) => "second",
            Self::Merchant => "shop",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Customer(Customer::First) => "Traffic First",
            Self::Customer(Customer::Second) => "Traffic Second",
            Self::Merchant => "Traffic Shop",
        }
    }

    fn email(self) -> String {
        format!("traffic-{}@example.com", self.key())
    }

    fn bank_account(self) -> String {
        format!("TRAFFIC-{}", self.key())
    }
}

#[derive(Clone)]
struct Session {
    token: String,
    member_id: String,
    since: Instant,
}

pub struct Staff {
    pub realm: Realm,
    pub username: String,
    pub credential: String,
}

pub struct Gateway {
    client: Client,
    customers: Realm,
    credential: String,
    staff: Staff,
    sessions: Mutex<HashMap<Member, Session>>,
}

struct Reply {
    status: StatusCode,
    body: Value,
}

impl Reply {
    fn text(&self, field: &str) -> Option<&str> {
        self.body.get(field).and_then(Value::as_str)
    }

    fn unexpected(&self, what: &str) -> Unanswered {
        let body: String = self.body.to_string().chars().take(200).collect();
        Unanswered(format!("{what} answered {}: {body}", self.status))
    }

    fn outcome(&self, what: &str, done: bool) -> Result<Outcome, Unanswered> {
        match self.status {
            StatusCode::OK if done => Ok(Outcome::Done),
            StatusCode::OK
            | StatusCode::BAD_REQUEST
            | StatusCode::CONFLICT
            | StatusCode::UNPROCESSABLE_ENTITY => Ok(Outcome::Refused),
            _ => Err(self.unexpected(what)),
        }
    }
}

pub fn client() -> Result<Client, reqwest::Error> {
    let mut named = HeaderMap::new();
    named.insert(SERVICE_HEADER, HeaderValue::from_static(NAME));
    Client::builder()
        .redirect(Policy::none())
        .timeout(REQUEST_TIMEOUT)
        .default_headers(named)
        .build()
}

impl Gateway {
    pub fn new(customers: Realm, credential: String, staff: Staff) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: client()?,
            customers,
            credential,
            staff,
            sessions: Mutex::new(HashMap::new()),
        })
    }

    async fn call(
        &self,
        base: &Url,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Result<Reply, Unanswered> {
        let url = format!("{}{path}", base.as_str().trim_end_matches('/'));
        let mut request = self.client.request(method, url);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let answer = request
            .send()
            .await
            .map_err(|error| Unanswered(format!("{path}: {}", error.without_url())))?;
        let status = answer.status();
        let text = answer
            .text()
            .await
            .map_err(|error| Unanswered(format!("{path}: {}", error.without_url())))?;
        Ok(Reply {
            status,
            body: serde_json::from_str(&text).unwrap_or(Value::String(text)),
        })
    }

    async fn site(
        &self,
        member: Member,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Reply, Unanswered> {
        let session = self.session(member).await?;
        self.call(
            &self.customers.inside,
            method,
            path,
            Some(&session.token),
            body,
        )
        .await
    }

    async fn session(&self, member: Member) -> Result<Session, Unanswered> {
        let mut sessions = self.sessions.lock().await;
        if let Some(session) = sessions.get(&member)
            && session.since.elapsed() < TOKEN_USED_FOR
        {
            return Ok(session.clone());
        }
        sessions.remove(&member);
        let email = member.email();
        let token = sign_in(&self.client, &self.customers, &email, &self.credential)
            .await
            .map_err(|failure| refused(&email, failure))?;
        let member_id = claim(&token, MEMBER_CLAIM)
            .ok_or_else(|| Unanswered(format!("the token of {email} names no member")))?;
        let session = Session {
            token,
            member_id,
            since: Instant::now(),
        };
        sessions.insert(member, session.clone());
        Ok(session)
    }

    async fn member_id(&self, member: Member) -> Result<String, Unanswered> {
        Ok(self.session(member).await?.member_id)
    }

    async fn join(&self, member: Member) -> Result<(), Unanswered> {
        let reply = self
            .call(
                &self.customers.inside,
                Method::POST,
                "/api/membership/memberships",
                None,
                Some(json!({
                    "name": member.name(),
                    "email": member.email(),
                    "password": self.credential,
                    "address": ADDRESS,
                    "corp": false,
                })),
            )
            .await?;
        let taken =
            reply.status == StatusCode::CONFLICT && reply.text("error") == Some("EMAIL_TAKEN");
        if reply.status == StatusCode::OK || taken {
            Ok(())
        } else {
            Err(reply.unexpected("the sign-up"))
        }
    }

    async fn link_bank_account(&self, member: Member) -> Result<(), Unanswered> {
        let member_id = self.member_id(member).await?;
        let linked = self
            .site(
                member,
                Method::GET,
                &format!("/api/banking/banking/account/{member_id}"),
                None,
            )
            .await?;
        match linked.status {
            StatusCode::OK => return Ok(()),
            StatusCode::NOT_FOUND => {}
            _ => return Err(linked.unexpected("the bank account")),
        }
        let registered = self
            .site(
                member,
                Method::POST,
                "/api/banking/banking/account/register",
                Some(json!({
                    "membershipId": member_id,
                    "bankName": BANK,
                    "bankAccountNumber": member.bank_account(),
                })),
            )
            .await?;
        if registered.status == StatusCode::OK {
            Ok(())
        } else {
            Err(registered.unexpected("the registration of the bank account"))
        }
    }

    async fn make_corporate(&self, member: Member) -> Result<(), Unanswered> {
        let member_id = self.member_id(member).await?;
        let staff = &self.staff;
        let token = sign_in(
            &self.client,
            &staff.realm,
            &staff.username,
            &staff.credential,
        )
        .await
        .map_err(|failure| refused(&staff.username, failure))?;
        let path = format!("/api/membership/memberships/{member_id}");
        let found = self
            .call(&staff.realm.inside, Method::GET, &path, Some(&token), None)
            .await?;
        if found.status != StatusCode::OK {
            return Err(found.unexpected("the staff lookup of the merchant"));
        }
        if found.body.get("corp") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        let mut changed = found.body;
        changed["corp"] = Value::Bool(true);
        changed["reasonCode"] = Value::from("CUSTOMER_REQUEST");
        changed["reason"] = Value::from("The traffic generator makes a shop corporate");
        let saved = self
            .call(
                &staff.realm.inside,
                Method::PUT,
                &path,
                Some(&token),
                Some(changed),
            )
            .await?;
        if saved.status == StatusCode::OK {
            Ok(())
        } else {
            Err(saved.unexpected("making the merchant corporate"))
        }
    }

    async fn admit(&self, member: Member) -> Result<(), Unanswered> {
        let member_id = self.member_id(member).await?;
        let business_number = member_id
            .parse()
            .ok()
            .and_then(business_number_of)
            .ok_or_else(|| {
                Unanswered(format!(
                    "member {member_id} gets no business number that no company holds"
                ))
            })?;
        let admitted = self
            .site(
                member,
                Method::PUT,
                &format!("/api/payment/merchants/{member_id}/admission"),
                Some(json!({
                    "businessNumber": business_number,
                    "representativeName": REPRESENTATIVE,
                    "termsAccepted": true,
                })),
            )
            .await?;
        if admitted.status == StatusCode::OK {
            Ok(())
        } else {
            Err(admitted.unexpected("the admission of the shop"))
        }
    }
}

fn refused(account: &str, failure: SignInFailed) -> Unanswered {
    Unanswered(format!("the sign-in of {account}: {failure}"))
}

fn request_id() -> String {
    Uuid::new_v4().to_string()
}

impl Site for Gateway {
    async fn prepare(&self) -> Result<(), Unanswered> {
        for member in Member::ALL {
            self.join(member).await?;
        }
        for member in Member::ALL {
            self.link_bank_account(member).await?;
        }
        self.make_corporate(Member::Merchant).await?;
        self.admit(Member::Merchant).await
    }

    async fn balance(&self, customer: Customer) -> Result<i64, Unanswered> {
        let member = Member::Customer(customer);
        let member_id = self.member_id(member).await?;
        let reply = self
            .site(
                member,
                Method::POST,
                "/api/money/money/member-money",
                Some(json!({ "targetMembershipIds": [member_id] })),
            )
            .await?;
        match (reply.status, reply.body.as_array()) {
            (StatusCode::OK, Some(wallets)) => Ok(wallets
                .first()
                .and_then(|wallet| wallet.get("balance"))
                .and_then(Value::as_i64)
                .unwrap_or(0)),
            _ => Err(reply.unexpected("the balance")),
        }
    }

    async fn top_up(&self, customer: Customer, amount: i64) -> Result<Outcome, Unanswered> {
        let member = Member::Customer(customer);
        let member_id = self.member_id(member).await?;
        let reply = self
            .site(
                member,
                Method::POST,
                "/api/money/money/increase-eda",
                Some(json!({
                    "requestId": request_id(),
                    "targetMembershipId": member_id,
                    "amount": amount,
                })),
            )
            .await?;
        let accepted = matches!(
            reply
                .body
                .get("moneyChangingResultStatus")
                .and_then(Value::as_i64),
            Some(0 | 1)
        );
        reply.outcome("the top-up", accepted)
    }

    async fn send(&self, from: Customer, amount: i64) -> Result<Outcome, Unanswered> {
        let member = Member::Customer(from);
        let from_id = self.member_id(member).await?;
        let to_id = self.member_id(Member::Customer(from.other())).await?;
        let reply = self
            .site(
                member,
                Method::POST,
                "/api/remittance/remittance/request",
                Some(json!({
                    "requestId": request_id(),
                    "fromMembershipId": from_id,
                    "toMembershipId": to_id,
                    "remittanceType": 0,
                    "amount": amount,
                })),
            )
            .await?;
        reply.outcome(
            "the remittance",
            reply.text("remittanceStatus") == Some("COMPLETED"),
        )
    }

    async fn pay(&self, payer: Customer, price: i64) -> Result<Outcome, Unanswered> {
        let member = Member::Customer(payer);
        let payer_id = self.member_id(member).await?;
        let merchant_id = self.member_id(Member::Merchant).await?;
        let reply = self
            .site(
                member,
                Method::POST,
                "/api/payment/payment/request",
                Some(json!({
                    "requestId": request_id(),
                    "requestMembershipId": payer_id,
                    "franchiseId": merchant_id,
                    "requestPrice": price,
                })),
            )
            .await?;
        reply.outcome(
            "the payment",
            matches!(reply.text("paymentStatus"), Some("PAID" | "SETTLED")),
        )
    }
}
