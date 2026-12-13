mod support;

use remittance_service::SWEEP;
use reqwest::Method;
use serde_json::{Value, json};
use support::{Postgres, Remittance, to_bank, to_member};

const WRITTEN: &str = include_str!("fixtures/answers.json");
const LEFT_OUT: [&str; 3] = ["timestamp", "requestedAt", "updatedAt"];
const MADE_BY_THE_SERVICE: [&str; 1] = ["remittanceId"];

struct Ask {
    method: Method,
    path: String,
    content_type: &'static str,
    body: Option<String>,
}

impl Ask {
    fn name(&self) -> String {
        match &self.body {
            Some(body) => format!("{} {} {} {body}", self.method, self.path, self.content_type),
            None => format!("{} {}", self.method, self.path),
        }
    }

    async fn answer(&self, remittance: &Remittance) -> Value {
        let mut request = remittance.client().request(
            self.method.clone(),
            format!("{}{}", remittance.service, self.path),
        );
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
            for name in LEFT_OUT {
                fields.remove(name);
            }
            for name in MADE_BY_THE_SERVICE {
                if let Some(made) = fields.get_mut(name) {
                    assert!(made.as_str().is_some_and(|made| !made.is_empty()), "{name}");
                    *made = Value::String(format!("{{{name}}}"));
                }
            }
            fields.values_mut().for_each(without_what_changes);
        }
        Value::Array(items) => items.iter_mut().for_each(without_what_changes),
        _ => {}
    }
}

fn history_of(member: &str) -> Ask {
    Ask {
        method: Method::GET,
        path: format!("/remittance/{member}"),
        content_type: "application/json",
        body: None,
    }
}

fn request(content_type: &'static str, body: impl Into<String>) -> Ask {
    Ask {
        method: Method::POST,
        path: "/remittance/request".into(),
        content_type,
        body: Some(body.into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_every_read_and_every_refused_request_as_written() {
    let remittance = Remittance::start_on(Postgres::start().await, SWEEP).await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let account = format!("1002-{sender}");
    let mut asks = vec![
        request(
            "application/json",
            to_member("answers-member", &sender, &receiver, "1000"),
        ),
        request(
            "application/json",
            to_bank("answers-bank", &sender, "Jay Bank", &account, "2000"),
        ),
        request(
            "application/json",
            to_member("answers-member", &sender, &receiver, "1000"),
        ),
        history_of(&sender),
        history_of(&receiver),
        history_of("not-a-number"),
    ];
    asks.extend(
        refused_bodies(&sender, &receiver)
            .into_iter()
            .map(|body| request("application/json", body)),
    );
    asks.push(request("text/plain", "{}"));
    asks.push(history_of(&sender));

    let mut answers = Vec::new();
    for ask in &asks {
        answers.push(ask.answer(&remittance).await);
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

fn refused_bodies(sender: &str, receiver: &str) -> Vec<String> {
    let with = |fields: &str| format!(r#"{{"requestId":"refused-1",{fields}}}"#);
    let member = |amount: &str| {
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":{amount}"#
        ))
    };
    let typed = |remittance_type: &str| {
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":{remittance_type},"amount":1000"#
        ))
    };
    vec![
        String::new(),
        "null".into(),
        "[]".into(),
        "\"text\"".into(),
        "{".into(),
        "{}".into(),
        member("-1000"),
        member("0"),
        member("10000001"),
        member("1.5"),
        member("\"ten\""),
        member("null"),
        member("9223372036854775808"),
        member("true"),
        member("{}"),
        typed("2"),
        typed("-1"),
        typed("null"),
        typed("\"bank\""),
        typed("4294967296"),
        typed("true"),
        typed("[0]"),
        format!(
            r#"{{"fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":1000}}"#
        ),
        format!(
            r#"{{"requestId":"has spaces","fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":1000}}"#
        ),
        format!(
            r#"{{"requestId":["r"],"fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":1000}}"#
        ),
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{sender}","remittanceType":0,"amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":"-1","toMembershipId":"{receiver}","remittanceType":0,"amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"not-a-number","remittanceType":0,"amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":"{sender}","remittanceType":1,"toBankName":" ","toBankAccountNumber":"1002","amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":"{sender}","remittanceType":1,"toBankName":"Jay Bank","toBankAccountNumber":"{}","amount":1000"#,
            "1".repeat(65)
        )),
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":0,"unknown":1"#
        )),
    ]
}
