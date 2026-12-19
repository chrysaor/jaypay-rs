use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::http_client::Url;
use serde_json::{Value, json};

use super::{serve, url};

#[derive(Clone, Default)]
pub struct PretendBanking {
    answers: Arc<Mutex<HashMap<String, Value>>>,
    silent: Arc<Mutex<bool>>,
}

impl PretendBanking {
    pub fn answer(&self, after: &str, answer: Value) {
        self.answers
            .lock()
            .unwrap()
            .insert(after.to_owned(), answer);
    }

    pub fn silent(&self, silent: bool) {
        *self.silent.lock().unwrap() = silent;
    }

    pub fn forget(&self) {
        self.answers.lock().unwrap().clear();
    }

    pub async fn start(&self) -> Url {
        let router = Router::new()
            .route(
                "/banking/statement-reconciliation/balance",
                get(balance_of_the_pretend_bank),
            )
            .with_state(self.clone());
        url(serve(router).await)
    }
}

async fn balance_of_the_pretend_bank(
    State(banking): State<PretendBanking>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if *banking.silent.lock().unwrap() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let after = pairs
        .iter()
        .find(|(key, _)| key == "after")
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    let answer = banking
        .answers
        .lock()
        .unwrap()
        .get(&after)
        .cloned()
        .unwrap_or_else(|| json!({ "state": "NOT_DUE_YET", "day": null }));
    Json(answer).into_response()
}

pub fn reconciled(day: &str, closing_balance: i64, moved: [i64; 3], explained: [i64; 2]) -> Value {
    json!({
        "state": "RECONCILED",
        "day": day,
        "outcome": null,
        "revision": 2,
        "cutOff": format!("{day}T15:00:00Z"),
        "closingBalance": closing_balance,
        "statementDifferences": explained[0],
        "bookedAfterTheCutOff": explained[1],
        "beforeTheFirstStatement": 0,
        "movedRemittances": moved[0],
        "movedPayouts": moved[1],
        "movedOther": moved[2],
    })
}
