mod support;

use reqwest::Method;
use serde_json::{Value, json};
use support::{Payment, Postgres, id, payment};

const WRITTEN: &str = include_str!("fixtures/answers.json");
const TIMES: [&str; 8] = [
    "admittedAt",
    "approvedAt",
    "evidenceReadAt",
    "openedAt",
    "requestedAt",
    "stoppedAt",
    "suspendedAt",
    "timestamp",
];
const A_TIME: &str = "{time}";
const IDS: [(&str, &str); 2] = [
    ("incarnation", "{incarnation}"),
    ("publicId", "{public id}"),
];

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

    async fn answer(&self, service: &Payment) -> Value {
        let mut request = service.client().request(
            self.method.clone(),
            format!("{}{}", service.service, self.path),
        );
        if self.path.starts_with("/settlement/") {
            request = request.header("x-jaypay-service", support::TEST_SERVICE);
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
            for (name, written) in IDS {
                if let Some(id) = fields.get_mut(name).filter(|id| id.is_string()) {
                    *id = Value::String(written.into());
                }
            }
            fields.values_mut().for_each(without_what_changes);
        }
        Value::Array(items) => items.iter_mut().for_each(without_what_changes),
        _ => {}
    }
}

fn get(path: impl Into<String>) -> Ask {
    Ask {
        method: Method::GET,
        path: path.into(),
        content_type: "application/json",
        body: None,
    }
}

fn sent(method: Method, path: impl Into<String>, body: impl Into<String>) -> Ask {
    Ask {
        method,
        path: path.into(),
        content_type: "application/json",
        body: Some(body.into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_every_read_and_every_refused_request_as_written() {
    let service = Payment::start_on(Postgres::start().await).await;
    let payer = service.jaypay.member_with_balance(10000);
    let poor = service.jaypay.member_with_balance(0);
    let merchant = service.merchant_with_account("jaybank", "100-1").await;
    let suspended = service.merchant().await;
    let paid_out = service.merchant_with_account("otherbank", "200-2").await;
    let settled = id(&service
        .pay(&payment("answers-settled", &payer, &paid_out, "3000"))
        .await);
    service.settle().await;
    assert_eq!(service.status_of(settled).await, "SETTLED");
    service
        .pay(&payment("answers-paid", &payer, &merchant, "1000"))
        .await;
    let failed = id(&service
        .pay(&payment("answers-failed", &poor, &merchant, "1000"))
        .await);
    service
        .change_merchant(
            &format!("/merchants/{suspended}"),
            r#"{"feeRateBasisPoints":120,"merchantStatus":"SUSPENDED"}"#,
        )
        .await;
    service.jaypay.reconciliation_answers(
        200,
        r#"{"difference":0,"unbalancedEntries":0,"mismatchedWalletCount":3}"#,
    );
    service.settle().await;

    let mut asks = vec![
        get(format!("/payment/history/{payer}")),
        get(format!("/payment/history/{poor}")),
        get("/payment/history/12345"),
        get("/payment/history/not-a-number"),
        get("/payment/normal-status"),
        get("/merchants/12345"),
        get("/merchants/not-a-number"),
        get("/settlement/payout-stop"),
        get(format!("/merchants/{merchant}")),
        get(format!("/merchants/{suspended}")),
    ];
    asks.extend(
        refused_posts(&payer, &merchant, failed)
            .into_iter()
            .map(|(path, body)| sent(Method::POST, path, body)),
    );
    asks.extend(
        refused_merchant_changes()
            .into_iter()
            .map(|body| sent(Method::PUT, format!("/merchants/{merchant}"), body)),
    );
    asks.push(Ask {
        content_type: "text/plain",
        ..sent(Method::POST, "/payment/request", "{}")
    });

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

fn refused_posts(payer: &str, merchant: &str, failed: i64) -> Vec<(&'static str, String)> {
    let request = |fields: &str| ("/payment/request", format!("{{{fields}}}"));
    let priced = |price: &str| {
        request(&format!(
            r#""requestId":"refused-1","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":{price}"#
        ))
    };
    let finish = |body: &str| ("/payment/finish-settlement", body.to_owned());
    vec![
        ("/payment/request", String::new()),
        ("/payment/request", "null".into()),
        ("/payment/request", "[]".into()),
        ("/payment/request", "\"text\"".into()),
        ("/payment/request", "{".into()),
        request(""),
        priced("-1000"),
        priced("0"),
        priced("10000001"),
        priced("1.5"),
        priced("\"ten\""),
        priced("null"),
        priced("9223372036854775808"),
        priced("true"),
        priced("{}"),
        request(&format!(
            r#""requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#
        )),
        request(&format!(
            r#""requestId":"has spaces","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#
        )),
        request(&format!(
            r#""requestId":"{}","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#,
            "r".repeat(65)
        )),
        request(&format!(
            r#""requestId":["r"],"requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#
        )),
        finish(""),
        finish("{}"),
        finish(r#"{"paymentId":"one"}"#),
        finish(r#"{"paymentId":null}"#),
        finish(r#"{"paymentId":"-1"}"#),
        finish(r#"{"paymentId":"9999999999999999999"}"#),
        finish(r#"{"paymentId":"999999999"}"#),
        finish(&format!(r#"{{"paymentId":"{failed}"}}"#)),
    ]
}

fn refused_merchant_changes() -> Vec<String> {
    [
        r#"{"feeRateBasisPoints":-1,"merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":10001,"merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":1.5,"merchantStatus":"ACTIVE"}"#,
        r#"{"merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":250,"merchantStatus":"CLOSED"}"#,
        r#"{"feeRateBasisPoints":250}"#,
        r#"{"feeRateBasisPoints":"ten","merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":250,"merchantStatus":"active"}"#,
        "",
        "{",
        "[]",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}
