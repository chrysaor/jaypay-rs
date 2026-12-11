mod support;

use reqwest::Method;
use serde_json::{Value, json};
use support::{Membership, generated};

const WRITTEN: &str = include_str!("fixtures/answers.json");
const TIMES: [&str; 1] = ["timestamp"];
const A_TIME: &str = "{time}";
const GENERATED: &str = "{generated}";
const SITE: &[(&str, &str)] = &[
    ("x-jaypay-customer-site", "true"),
    ("x-jaypay-member-id", "1"),
];
const STAFF: &[(&str, &str)] = &[("x-jaypay-staff", support::STAFF)];

struct Ask {
    method: Method,
    path: String,
    content_type: &'static str,
    headers: &'static [(&'static str, &'static str)],
    body: Option<String>,
}

impl Ask {
    fn name(&self, generated: &str) -> String {
        let sender = self
            .headers
            .iter()
            .map(|(name, value)| format!(" {name}={value}"))
            .collect::<String>();
        match &self.body {
            Some(body) => format!(
                "{} {}{sender} {} {}",
                self.method,
                self.path,
                self.content_type,
                body.replace(generated, GENERATED)
            ),
            None => format!("{} {}{sender}", self.method, self.path),
        }
    }

    async fn answer(&self, service: &Membership, generated: &str) -> Value {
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
        json!({ "ask": self.name(generated), "status": status, "body": body })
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

fn put(path: &str, body: impl Into<String>) -> Ask {
    Ask {
        method: Method::PUT,
        path: path.to_owned(),
        content_type: "application/json",
        headers: STAFF,
        body: Some(body.into()),
    }
}

fn sign_up(generated: &str, name: &str, email: &str, address: &str, corp: bool) -> String {
    json!({ "name": name, "email": email, "password": generated, "address": address, "corp": corp })
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_every_read_and_every_refused_request_as_written() {
    let service = Membership::start().await;
    let generated = generated(12);
    let mut asks = vec![
        post(
            "/memberships",
            sign_up(&generated, "Kim", "kim@example.com", "Seoul", true),
        ),
        post(
            "/memberships",
            sign_up(&generated, "Lee_1", "lee@example.com", "Seoul", false),
        ),
        post(
            "/memberships",
            sign_up(&generated, "Park", "park@example.com", "Busan", true),
        ),
        post(
            "/memberships",
            sign_up(&generated, "Choi", "choi@example.com", "Busan", false),
        ),
    ];
    for path in [
        "/memberships/1",
        "/memberships/+1",
        "/memberships/2",
        "/memberships/3",
        "/memberships/4",
        "/memberships/7",
        "/memberships/x",
        "/memberships/1/name",
        "/memberships/4/name",
        "/memberships/7/name",
        "/memberships/x/name",
        "/memberships/merchants",
        "/memberships/address/Seoul",
        "/memberships/address/Busan",
        "/memberships/address/Jeju",
        "/memberships",
        "/memberships?search=l&size=1",
        "/memberships?search=_",
        "/memberships?search=%20KIM%20",
        "/memberships?search=4",
        "/memberships?search=4&page=1",
        "/memberships?search=99999999999999999999",
        "/memberships?page=-1&size=0",
        "/memberships?page=&size=1000",
        "/memberships?page=0x1&size=%201",
        "/memberships?search=a&search=b",
        "/memberships?page=1&page=x",
        "/memberships?page=one",
        "/memberships?size=1.5",
        "/memberships/1/name/x",
        "/memberships/",
    ] {
        asks.push(get(path, &[]));
    }
    for path in [
        "/memberships/1",
        "/memberships/2",
        "/memberships",
        "/memberships/2/name",
    ] {
        asks.push(get(path, SITE));
    }
    for body in refused_bodies(&generated) {
        asks.push(post("/memberships", body.clone()));
        asks.push(put("/memberships/1", body));
    }
    for (path, named) in [
        ("/memberships/999", json!("999")),
        ("/memberships/x1", json!("x1")),
        ("/memberships/1", json!("x1")),
        ("/memberships/2", json!("1")),
        ("/memberships/merchants", json!("x1")),
        ("/memberships/merchants", Value::Null),
    ] {
        asks.push(put(
            path,
            json!({
                "membershipId": named, "name": "Kim", "email": "kim@example.com", "address": "Seoul",
                "valid": true, "reasonCode": "CUSTOMER_REQUEST", "reason": "The member asked for it",
            })
            .to_string(),
        ));
    }
    for body in taken_bodies(&generated) {
        asks.push(post("/memberships", body));
    }
    asks.push(Ask {
        content_type: "text/plain",
        ..post("/memberships", "{}")
    });
    asks.push(post("/memberships/login", "{}"));
    asks.push(get("/memberships", &[]));

    let mut answers = Vec::new();
    for ask in &asks {
        answers.push(ask.answer(&service, &generated).await);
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

fn refused_bodies(generated: &str) -> Vec<String> {
    let long = "x".repeat(256);
    let blank = " ";
    let emoji = "\u{1F600}".repeat(128);
    [
        json!({}),
        json!({ "membershipId": " ", "name": "Kim" }),
        json!({ "membershipId": "1", "name": "\u{2003}\t", "valid": true }),
        json!({ "membershipId": "1", "name": long, "valid": true }),
        json!({ "membershipId": "1", "name": emoji, "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example", "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim @example.com", "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@exa.mple..com", "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": blank, "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": generated, "address": "\u{a0}", "valid": false }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": generated, "address": long, "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": generated, "address": " ", "valid": false }),
    ]
    .into_iter()
    .map(|body| body.to_string())
    .chain(
        [
            "", "not json", "[]", "\"Kim\"", "null", "{\"name\":{\"first\":\"Kim\"}}", "{\"name\":[\"Kim\"]}",
            "{\"corp\":\"maybe\"}", "{\"corp\":1.5}", "{\"corp\":[true]}", "{\"valid\":{}}", "{\"name\":\"Kim\",}",
        ]
        .map(str::to_owned),
    )
    .collect()
}

fn taken_bodies(generated: &str) -> Vec<String> {
    [
        format!(r#"{{"name":"Kim","email":"kim@example.com","password":"{generated}","address":"Seoul","corp":true,"isCorp":false,"unknown":[1]}}"#),
        taken(generated, r#""corp":false,"valid":false"#),
        taken(generated, r#""corp":null"#),
        taken(generated, r#""corp":true"#),
    ]
    .to_vec()
}

fn taken(generated: &str, rest: &str) -> String {
    format!(
        r#"{{"name":"Kim","email":"kim@example.com","password":{},"address":"Seoul",{rest}}}"#,
        json!(generated)
    )
}
