mod support;

use reqwest::Method;
use serde_json::{Value, json};
use support::{Banking, Members, Postgres, Reply, registration, replacement, transfer_body};

const WRITTEN: &str = include_str!("fixtures/answers.json");
const TIMES: [&str; 1] = ["timestamp"];
const A_TIME: &str = "{time}";
const MADE_BY_THE_SERVICE: [&str; 1] = ["aggregateIdentifier"];
const SITE_1: &[(&str, &str)] = &[
    ("x-jaypay-customer-site", "true"),
    ("x-jaypay-member-id", "1"),
];
const SITE: &[(&str, &str)] = &[("x-jaypay-customer-site", "true")];
const POSTS: [&str; 3] = [
    "/banking/firmbanking/request",
    "/banking/account/register",
    "/banking/info",
];

struct Ask {
    method: Method,
    path: String,
    content_type: &'static str,
    headers: &'static [(&'static str, &'static str)],
    body: Option<String>,
}

impl Ask {
    fn name(&self) -> String {
        let sender = self
            .headers
            .iter()
            .map(|(name, value)| format!(" {name}={value}"))
            .collect::<String>();
        match &self.body {
            Some(body) => format!(
                "{} {}{sender} {} {body}",
                self.method, self.path, self.content_type
            ),
            None => format!("{} {}{sender}", self.method, self.path),
        }
    }

    async fn answer(&self, service: &Banking) -> Value {
        let mut request = service.client().request(
            self.method.clone(),
            format!("{}{}", service.service, self.path),
        );
        for (name, value) in self.headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = &self.body {
            request = request
                .header("content-type", self.content_type)
                .body(body.clone());
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        let mut body = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
        without_what_changes(&mut body);
        json!({ "ask": self.name(), "status": status, "body": body })
    }
}

fn without_what_changes(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for name in TIMES {
                if let Some(time) = fields.get_mut(name).filter(|time| time.is_string()) {
                    *time = Value::String(A_TIME.into());
                }
            }
            for name in MADE_BY_THE_SERVICE {
                if let Some(made) = fields.get_mut(name).filter(|made| made.is_string()) {
                    *made = Value::String(format!("{{{name}}}"));
                }
            }
            fields.values_mut().for_each(without_what_changes);
        }
        Value::Array(items) => items.iter_mut().for_each(without_what_changes),
        _ => {}
    }
}

fn get(path: &str, headers: &'static [(&'static str, &'static str)]) -> Ask {
    Ask {
        method: Method::GET,
        path: path.to_owned(),
        content_type: "application/json",
        headers,
        body: None,
    }
}

fn post(path: &str, body: impl Into<String>) -> Ask {
    Ask {
        method: Method::POST,
        path: path.to_owned(),
        content_type: "application/json",
        headers: &[],
        body: Some(body.into()),
    }
}

fn members() -> Members {
    let members = Members::new();
    let member = |id: &str, valid: bool| {
        Reply::with(
            200,
            json!({ "membershipId": id, "valid": valid }).to_string(),
        )
    };
    for id in ["1", "2", "12"] {
        members.answer(id, member(id, true));
    }
    members.answer("3", member("3", false));
    members.answer("5", Reply::with(500, ""));
    members.answer("7", Reply::with(200, ""));
    members
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_every_read_and_every_refused_request_as_written() {
    let members = members();
    let membership = members.start().await;
    let service = Banking::start_with(Postgres::start().await, members, membership).await;
    let sent = transfer_body(&transfer_id(1), "222", "5000");
    let refused = transfer_body(&transfer_id(2), "x-refused", "5000");
    let mut asks = vec![
        post("/banking/account/register", registration("1", "100-1")),
        post("/banking/account/register", registration("2", "100-2")),
        post("/banking/firmbanking/request", sent.clone()),
        post("/banking/firmbanking/request", refused.clone()),
        post(
            "/banking/account/register",
            replacement("1", "100-3", &json!(1)),
        ),
        post(
            "/banking/account/register",
            replacement("2", "100-4", &json!(2)),
        ),
    ];
    for path in [
        "/banking/account/1",
        "/banking/account/2",
        "/banking/account/9",
        "/banking/account/x",
        "/banking/account/%20",
        "/banking/account/",
        "/banking/account/1/x",
        "/banking/info",
        "/banking/nowhere",
    ] {
        asks.push(get(path, &[]));
    }
    for (path, headers) in [
        ("/banking/account/1", SITE_1),
        ("/banking/account/2", SITE_1),
        ("/banking/account/1", SITE),
    ] {
        asks.push(get(path, headers));
    }
    for body in [
        sent,
        refused,
        transfer_body(&transfer_id(1), "222", "5001"),
        transfer_body(&transfer_id(1), "223", "5000"),
    ] {
        asks.push(post("/banking/firmbanking/request", body));
    }
    for (number, body) in transfer_bodies().into_iter().enumerate() {
        asks.push(post(
            "/banking/firmbanking/request",
            body.replace("{id}", &transfer_id(100 + number)),
        ));
    }
    for body in unreadable_bodies() {
        for path in POSTS {
            asks.push(post(path, body));
        }
    }
    for body in registration_bodies() {
        asks.push(post("/banking/account/register", body.clone()));
        asks.push(post("/banking/info", body));
    }
    for body in [
        registration("1", "100-5"),
        registration("2", "100-5"),
        r#"{"bankName":"KB"}"#.to_owned(),
    ] {
        asks.push(Ask {
            headers: SITE_1,
            ..post("/banking/account/register", body)
        });
    }
    for path in POSTS {
        asks.push(Ask {
            content_type: "text/plain",
            ..post(path, "{}")
        });
    }
    asks.push(post(
        "/banking/account/register",
        replacement("12", "100-12", &json!(7)),
    ));
    asks.push(get("/banking/account/1", &[]));
    asks.push(get("/banking/account/12", &[]));

    let mut answers = Vec::new();
    for ask in &asks {
        answers.push(ask.answer(&service).await);
    }
    let answers = Value::Array(answers);

    if let Ok(path) = std::env::var("WRITE_ANSWERS") {
        std::fs::write(path, serde_json::to_string_pretty(&answers).unwrap() + "\n").unwrap();
        return;
    }
    let written: Value = serde_json::from_str(WRITTEN).unwrap();
    for (answer, written) in answers
        .as_array()
        .unwrap()
        .iter()
        .zip(written.as_array().unwrap())
    {
        assert_eq!(answer, written);
    }
    assert_eq!(
        answers.as_array().unwrap().len(),
        written.as_array().unwrap().len()
    );
}

fn transfer_id(number: usize) -> String {
    format!("remittance-00000000-0000-4000-8000-{number:012}-transfer")
}

fn transfer_bodies() -> Vec<String> {
    let body = |amount: &str| {
        format!(
            r#"{{"requestId":"{{id}}","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":{amount}}}"#
        )
    };
    [
        "100", "10000000", "null", "0", "-1", "10000001", "1.5", "1e30", "true", "[1]", "{}", "\"0x10\"", "\"NaN\"",
        "\"1e99999999999\"",
    ]
    .iter()
    .map(|amount| body(amount))
    .chain(
        [
            r#"{"requestId":"{id}","toBankName":" ","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"requestId":"{id}","toBankName":"KB","moneyAmount":1}"#,
            r#"{"requestId":"{id}","toBankName":"KB","toBankAccountNumber":"x-refused","moneyAmount":1}"#,
            r#"{"requestId":"{id}","fromBankName":"jaypay","fromBankAccountNumber":"7","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":2}"#,
            r#"{"requestId":"has space","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"requestId":"","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"toBankName":"KB","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"requestId":"{id}","toBankName":{},"toBankAccountNumber":"1","moneyAmount":1}"#,
        ]
        .map(str::to_owned),
    )
    .collect()
}

fn unreadable_bodies() -> [&'static str; 6] {
    [
        "",
        "not json",
        "null",
        "[]",
        "\"x\"",
        "{\"bankName\":\"KB\",}",
    ]
}

fn registration_bodies() -> Vec<String> {
    [
        replacement("1", "100-6", &json!(3)),
        registration("3", "100-6"),
        registration("404", "100-6"),
        registration("5", "100-6"),
        registration("7", "100-6"),
        r#"{"membershipId":"12","bankName":"KB","bankAccountNumber":"1","valid":true,"unknown":[1]}"#.to_owned(),
        r#"{"membershipId":"1","bankName":"KB","bankAccountNumber":"1","isValid":true,"expectedChangeId":5}"#.to_owned(),
        r#"{"membershipId":"1","bankName":"KB","bankAccountNumber":"1","valid":"maybe"}"#.to_owned(),
        r#"{"membershipId":"1","bankName":{"x":1}}"#.to_owned(),
        r#"{"bankName":"KB","bankAccountNumber":"1"}"#.to_owned(),
        "{}".to_owned(),
        registration("1", "100-7-refused-no-such-account"),
        registration("1", "100-7-refused-account-suspended"),
        registration("1", "100-7-refused-holder-mismatch"),
        registration("1", "100-7-check-unanswered"),
        registration("1", "123-333-9999"),
    ]
    .to_vec()
}
