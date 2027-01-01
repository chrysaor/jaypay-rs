mod support;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{
    beside::{Beside, FEE, PRICE},
    error,
    faults::LimitFault,
    request_id,
};
use time::OffsetDateTime;

const MANAGER: &str = "manager-kim";
const LIMITS: &str = "/settlement/payout-limits";
const CHANGES: &str = "/settlement/payout-limits/changes";
const DEFAULT: i64 = 5_000;
const ONE_PERSON: i64 = 1_000_000;
const TOTAL: i64 = 100_000_000_000;
const NOBODY: &str = "999999999";
const SIGNED_IN: &str = "x-jaypay-staff-auth-time";
const JUST_NOW: i64 = 10;
const LONG_AGO: i64 = 400;

type Headers<'a> = &'a [(&'a str, &'a str)];

struct Site(Beside);

impl Site {
    async fn start() -> Self {
        let beside = Beside::start().await;
        for statement in [
            "UPDATE payout_total_limit SET largest_by_one_person = 1000000",
            "UPDATE payout_merchant_limit SET maximum = 5000 WHERE merchant_id IS NULL",
        ] {
            sqlx::query(statement)
                .execute(beside.money.pool())
                .await
                .unwrap();
        }
        Self(beside)
    }

    async fn sent(
        &self,
        method: Method,
        path: &str,
        headers: Headers<'_>,
        body: Option<&Value>,
    ) -> (StatusCode, Value) {
        let mut request =
            reqwest::Client::new().request(method, format!("{}{path}", self.0.service.service));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn change(&self, body: &Value) -> (StatusCode, Value) {
        self.change_signed_in(&[&signed_in(JUST_NOW)], body).await
    }

    async fn change_signed_in(&self, told: &[&str], body: &Value) -> (StatusCode, Value) {
        let mut headers = manager().to_vec();
        headers.extend(told.iter().map(|at| (SIGNED_IN, *at)));
        self.sent(Method::POST, LIMITS, &headers, Some(body)).await
    }

    async fn read(&self, path: &str, role: &str) -> (StatusCode, Value) {
        self.sent(Method::GET, path, &staff(role, "finance"), None)
            .await
    }

    async fn limit_of(&self, merchant: &str) -> Value {
        let (status, answer) = self
            .read(
                &format!("{LIMITS}?merchantId={merchant}"),
                "settlement-manager",
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn kept(&self) -> Vec<(String, String, Option<i64>, Option<i64>)> {
        sqlx::query_as(
            "SELECT command_key, staff, own_before, own_after \
             FROM payout_merchant_limit_change ORDER BY change_number",
        )
        .fetch_all(self.0.money.pool())
        .await
        .unwrap()
    }

    fn asked_of_the_ledger(&self) -> Vec<(String, Value)> {
        self.0.faults.limits.called()
    }

    fn changes_sent_to_the_ledger(&self) -> usize {
        self.asked_of_the_ledger()
            .iter()
            .filter(|(route, _)| route.starts_with("POST "))
            .count()
    }
}

fn signed_in(seconds_ago: i64) -> String {
    (OffsetDateTime::now_utc().unix_timestamp() - seconds_ago).to_string()
}

fn staff<'a>(role: &'a str, group: &'a str) -> [(&'a str, &'a str); 3] {
    [
        ("x-jaypay-staff", MANAGER),
        ("x-jaypay-staff-roles", role),
        ("x-jaypay-staff-groups", group),
    ]
}

fn manager() -> [(&'static str, &'static str); 3] {
    staff("settlement-manager", "finance")
}

fn back_to_the_default(merchant: &str, seen: i64) -> Value {
    with(
        without(raise(merchant, 0, Some(seen)), "maximum"),
        "toDefault",
        json!(true),
    )
}

fn raise(merchant: &str, maximum: i64, seen: Option<i64>) -> Value {
    json!({
        "commandKey": request_id(), "merchantId": merchant, "maximum": maximum,
        "expectedMaximum": seen, "reasonCode": "CUSTOMER_REQUEST",
        "reason": "The sales of the merchant grew", "reference": "CASE-7",
    })
}

fn without(mut body: Value, field: &str) -> Value {
    body.as_object_mut().unwrap().remove(field);
    body
}

fn with(mut body: Value, field: &str, value: Value) -> Value {
    body[field] = value;
    body
}

fn kept_by(body: &Value, staff: &str) -> (String, String, Option<i64>, Option<i64>) {
    (
        body["commandKey"].as_str().unwrap().to_owned(),
        staff.to_owned(),
        body["expectedMaximum"].as_i64(),
        body["maximum"].as_i64(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_named_settlement_manager_of_finance_or_risk_changes_a_limit() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let change = raise(&merchant, 20_000, None);

    let refused: [(Headers<'_>, &str); 10] = [
        (&staff("settlement-viewer", "finance"), "VIEW_NOT_OPEN"),
        (&staff("settlement-operator", "risk"), "VIEW_NOT_OPEN"),
        (
            &staff("settlement-manager", "merchant-operations"),
            "VIEW_NOT_OPEN",
        ),
        (&staff("settlement-manager", ""), "VIEW_NOT_OPEN"),
        (&staff("admin", "finance"), "VIEW_NOT_OPEN"),
        (&[], "SERVICE_NOT_NAMED"),
        (
            &[("x-jaypay-service", "remittance-service")],
            "STAFF_NOT_NAMED",
        ),
        (
            &[
                ("x-jaypay-service", "remittance-service"),
                ("x-jaypay-staff-roles", "settlement-manager"),
                ("x-jaypay-staff-groups", "finance"),
            ],
            "STAFF_NOT_NAMED",
        ),
        (
            &[
                ("x-jaypay-staff", "  "),
                ("x-jaypay-staff-roles", "settlement-manager"),
                ("x-jaypay-staff-groups", "finance"),
            ],
            "STAFF_NOT_NAMED",
        ),
        (
            &[
                ("x-jaypay-customer-site", "true"),
                ("x-jaypay-member-id", &merchant),
            ],
            "VIEW_NOT_OPEN",
        ),
    ];
    for (headers, refusal) in refused {
        let (status, answer) = site
            .sent(Method::POST, LIMITS, headers, Some(&change))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}: {answer}");
        assert_eq!(error(&answer), refusal, "{headers:?}");
    }
    assert_eq!(site.asked_of_the_ledger(), []);
    assert_eq!(site.kept().await, []);

    let now = signed_in(JUST_NOW);
    let signed_in_now = |role: &'static str, group: &'static str| {
        let mut headers = staff(role, group).to_vec();
        headers.push((SIGNED_IN, now.as_str()));
        headers
    };
    let (status, answer) = site
        .sent(
            Method::POST,
            LIMITS,
            &signed_in_now("settlement-manager", "risk"),
            Some(&change),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let next = raise(&merchant, 30_000, Some(20_000));
    let (status, answer) = site
        .sent(
            Method::POST,
            LIMITS,
            &signed_in_now("settlement-admin", "finance"),
            Some(&next),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        site.kept().await,
        [kept_by(&change, MANAGER), kept_by(&next, MANAGER)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_kept_under_the_name_of_the_gateway_and_never_under_one_of_the_body() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let change = with(
        raise(&merchant, 20_000, None),
        "staff",
        json!("somebody-else"),
    );

    let (status, answer) = site.change(&change).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(answer["changeNumber"].is_i64(), "{answer}");
    assert!(answer["changedAt"].is_string(), "{answer}");
    assert_eq!(
        without(without(answer, "changeNumber"), "changedAt"),
        json!({
            "by": "ONE_PERSON", "commandKey": change["commandKey"], "merchantId": merchant,
            "currency": "KRW", "ownBefore": null, "ownAfter": 20_000, "defaultThen": DEFAULT,
            "staff": MANAGER, "reasonCode": "CUSTOMER_REQUEST",
            "reason": "The sales of the merchant grew", "reference": "CASE-7",
        })
    );
    assert_eq!(
        site.asked_of_the_ledger(),
        [(
            format!("POST /ledger/payout-limits/merchants/{merchant}"),
            with(
                without(change.clone(), "merchantId"),
                "staff",
                json!(MANAGER)
            )
        )]
    );

    let back = with(
        without(raise(&merchant, 0, Some(20_000)), "maximum"),
        "toDefault",
        json!(true),
    );
    let (status, answer) = site.change(&back).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (&answer["ownBefore"], &answer["ownAfter"]),
        (&json!(20_000), &Value::Null)
    );
    assert_eq!(
        site.kept().await,
        [kept_by(&change, MANAGER), kept_by(&back, MANAGER)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_the_ledger_keeps_its_status_its_code_and_its_meaning() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let first = raise(&merchant, 20_000, None);
    let (status, answer) = site.change(&first).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    for (change, status, refusal) in [
        (
            raise(&merchant, 30_000, None),
            409,
            "PAYOUT_LIMIT_CHANGED_MEANWHILE",
        ),
        (
            raise(&merchant, 20_000, Some(20_000)),
            409,
            "PAYOUT_LIMIT_NOT_CHANGED",
        ),
        (
            raise(&merchant, ONE_PERSON + 1, Some(20_000)),
            409,
            "PAYOUT_LIMIT_ABOVE_ONE_PERSON",
        ),
        (
            with(first.clone(), "maximum", json!(30_000)),
            409,
            "COMMAND_KEY_REUSED",
        ),
        (
            raise(&merchant, TOTAL + 1, Some(20_000)),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            raise(&merchant, 0, Some(20_000)),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
    ] {
        let (answered, answer) = site.change(&change).await;
        assert_eq!(answered.as_u16(), status, "{change}: {answer}");
        assert_eq!(error(&answer), refusal, "{change}");
    }
    sqlx::query("UPDATE payout_total_limit SET round_amount = 25000")
        .execute(site.0.money.pool())
        .await
        .unwrap();
    let (status, answer) = site.change(&raise(&merchant, 25_001, Some(20_000))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYOUT_LIMIT_ABOVE_THE_TOTAL");
    assert_eq!(site.kept().await, [kept_by(&first, MANAGER)]);

    site.asked_of_the_ledger();
    for (status, code) in [
        (StatusCode::BAD_REQUEST, "REVIEW_REASON_REQUIRED"),
        (StatusCode::FORBIDDEN, "STAFF_NOT_NAMED"),
        (StatusCode::CONFLICT, "A_REFUSAL_OF_LATER"),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "PAYOUT_LIMIT_NOT_COMMITTED",
        ),
    ] {
        let told = json!({"error": code, "message": "As the ledger tells it."});
        site.0
            .faults
            .limits
            .the_next(LimitFault::AnswersInstead(status, told.clone()));
        let answer = site.change(&raise(&merchant, 21_000, Some(20_000))).await;
        assert_eq!(answer, (status, told));
    }
    assert_eq!(site.asked_of_the_ledger().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_whose_answer_is_lost_may_be_made_and_the_same_key_tells_it() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let change = raise(&merchant, 20_000, None);
    site.0.faults.limits.the_next(LimitFault::LosesItsAnswer);

    let (status, answer) = site.change(&change).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "PAYOUT_LIMIT_NOT_CONFIRMED");
    let message = answer["message"].as_str().unwrap();
    assert!(message.contains("the same commandKey"), "{message}");
    assert!(!message.contains("othing changed"), "{message}");
    assert_eq!(site.asked_of_the_ledger().len(), 1);
    assert_eq!(site.kept().await, [kept_by(&change, MANAGER)]);

    let (status, answer) = site.change(&change).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["commandKey"], change["commandKey"]);
    assert_eq!(answer["ownAfter"], 20_000);
    assert_eq!(site.kept().await, [kept_by(&change, MANAGER)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_does_not_say_what_became_of_the_change_is_not_confirmed() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let change = raise(&merchant, 20_000, None);
    let told = json!({
        "by": "ONE_PERSON", "changeNumber": 1, "commandKey": change["commandKey"],
        "merchantId": merchant, "currency": "KRW", "ownBefore": null, "ownAfter": 20_000,
        "defaultThen": DEFAULT, "staff": MANAGER, "reasonCode": "CUSTOMER_REQUEST",
        "reason": "The sales of the merchant grew", "reference": "CASE-7",
        "changedAt": "2027-01-05T00:01:00Z",
    });
    let plain = |status: u16, error: &str| json!({"status": status, "error": error, "path": "/"});

    for (status, answer) in [
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            plain(500, "Internal Server Error"),
        ),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "A_CODE", "message": "A text."}),
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            plain(503, "Service Unavailable"),
        ),
        (StatusCode::BAD_GATEWAY, Value::Null),
        (
            StatusCode::TOO_MANY_REQUESTS,
            plain(429, "Too Many Requests"),
        ),
        (StatusCode::NOT_FOUND, plain(404, "Not Found")),
        (StatusCode::FORBIDDEN, plain(403, "Forbidden")),
        (StatusCode::OK, json!({})),
        (
            StatusCode::OK,
            with(told.clone(), "commandKey", json!("another")),
        ),
        (
            StatusCode::OK,
            with(told.clone(), "merchantId", json!(NOBODY)),
        ),
        (
            StatusCode::OK,
            with(told.clone(), "ownAfter", json!(20_001)),
        ),
        (StatusCode::OK, with(told.clone(), "currency", json!("JPY"))),
    ] {
        site.0
            .faults
            .limits
            .the_next(LimitFault::AnswersInstead(status, answer.clone()));
        let (confirmed, shown) = site.change(&change).await;
        assert_eq!(
            (confirmed, error(&shown)),
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "PAYOUT_LIMIT_NOT_CONFIRMED"
            ),
            "{status} {answer}"
        );
    }
    assert_eq!(site.asked_of_the_ledger().len(), 12);
    site.0
        .faults
        .limits
        .the_next(LimitFault::AnswersInstead(StatusCode::OK, told.clone()));
    assert_eq!(site.change(&change).await, (StatusCode::OK, told));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_cannot_be_read_or_names_no_merchant_never_reaches_the_ledger() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let change = raise(&merchant, 20_000, None);

    for (body, status, refusal) in [
        (raise(NOBODY, 20_000, None), 404, "MERCHANT_NOT_FOUND"),
        (raise("m-1", 20_000, None), 400, "INVALID_MERCHANT_ID"),
        (
            without(change.clone(), "merchantId"),
            400,
            "INVALID_MERCHANT_ID",
        ),
        (
            without(change.clone(), "commandKey"),
            400,
            "INVALID_COMMAND_KEY",
        ),
        (
            with(change.clone(), "commandKey", json!("a key")),
            400,
            "INVALID_COMMAND_KEY",
        ),
        (
            without(change.clone(), "maximum"),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with(change.clone(), "toDefault", json!(true)),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with(change.clone(), "maximum", json!("20000")),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with(change.clone(), "maximum", json!(20_000.5)),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with(change.clone(), "expectedMaximum", json!(-1)),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            with(change.clone(), "expectedMaximum", json!("none")),
            400,
            "INVALID_PAYOUT_LIMIT",
        ),
        (
            without(change.clone(), "reason"),
            400,
            "REVIEW_REASON_REQUIRED",
        ),
        (
            with(change.clone(), "reasonCode", json!("BECAUSE")),
            400,
            "REVIEW_REASON_CODE_UNKNOWN",
        ),
    ] {
        let (answered, answer) = site.change(&body).await;
        assert_eq!(answered.as_u16(), status, "{body}: {answer}");
        assert_eq!(error(&answer), refusal, "{body}");
    }
    for (query, status, refusal) in [
        (format!("?merchantId={NOBODY}"), 404, "MERCHANT_NOT_FOUND"),
        ("?merchantId=m-1".to_owned(), 400, "INVALID_MERCHANT_ID"),
        (String::new(), 400, "INVALID_MERCHANT_ID"),
        (
            format!("?merchantId={merchant}&merchantId={merchant}"),
            400,
            "INVALID_MERCHANT_ID",
        ),
    ] {
        let (answered, answer) = site
            .read(&format!("{LIMITS}{query}"), "settlement-viewer")
            .await;
        assert_eq!(answered.as_u16(), status, "{query}: {answer}");
        assert_eq!(error(&answer), refusal, "{query}");
    }
    assert_eq!(site.asked_of_the_ledger(), []);
    assert_eq!(site.kept().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_is_read_with_what_the_payout_of_the_merchant_waits_for_until_it_is_raised() {
    let site = Site::start().await;
    let held = site.0.a_merchant().await;
    let without_sales = site.0.a_merchant().await;
    let owed = PRICE - FEE;
    let payment = site.0.paid_to(&held).await;
    site.0.service.the_next_payout_day_begins().await;
    site.0.service.run_the_batches().await;

    let read = site.limit_of(&held).await;

    let wait = read["wait"].clone();
    assert_eq!(wait["reason"], "OVER_THE_MAXIMUM", "{read}");
    assert_eq!(wait["amount"], owed);
    assert_eq!(wait["stuck"], true);
    assert!(
        wait["since"].is_string() && wait["notedAt"].is_string(),
        "{wait}"
    );
    let limit = |merchant: &str| {
        json!({
            "merchantId": merchant, "currency": "KRW", "applied": DEFAULT, "own": null,
            "default": DEFAULT, "largestByOnePerson": ONE_PERSON, "smallerTotal": TOTAL,
        })
    };
    assert_eq!(without(read, "wait"), limit(&held));
    assert_eq!(
        site.limit_of(&without_sales).await,
        with(limit(&without_sales), "wait", Value::Null)
    );

    let (status, answer) = site.change(&raise(&held, owed, None)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    site.0.service.settle_today().await;
    assert_eq!(site.0.service.status_of(payment).await, "SETTLED");
    let read = site.limit_of(&held).await;
    assert_eq!(
        (&read["applied"], &read["own"], &read["wait"]),
        (&json!(owed), &json!(owed), &Value::Null)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_is_being_made_is_shown_and_is_not_stuck() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    sqlx::query(
        "INSERT INTO payout_batch_wait (merchant_id, reason, since, amount, noted_at) \
         VALUES ($1, 'BATCH_BEING_MADE', '2027-01-05T00:01:00Z', 9700, '2027-01-05T00:06:00Z')",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .execute(site.0.service.database.pool())
    .await
    .unwrap();

    assert_eq!(
        site.limit_of(&merchant).await["wait"],
        json!({
            "reason": "BATCH_BEING_MADE", "amount": 9_700, "stuck": false,
            "since": "2027-01-05T00:01:00Z", "notedAt": "2027-01-05T00:06:00Z",
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_viewer_reads_the_limit_and_the_changes_page_by_page_with_member_ids_masked() {
    let site = Site::start().await;
    site.0
        .service
        .jaypay
        .with(|ledger| ledger.next_member = 1_000_000);
    let merchant = site.0.a_merchant().await;
    let other = site.0.a_merchant().await;
    for change in [
        raise(&merchant, 20_000, None),
        raise(&other, 21_000, None),
        raise(&merchant, 22_000, Some(20_000)),
    ] {
        let (status, answer) = site.change(&change).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
    let masked = format!("{}••••{}", &merchant[..2], &merchant[merchant.len() - 2..]);

    let (status, limit) = site
        .read(
            &format!("{LIMITS}?merchantId={merchant}"),
            "settlement-viewer",
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{limit}");
    assert_eq!(
        (&limit["merchantId"], &limit["own"]),
        (&json!(masked), &json!(22_000))
    );

    site.asked_of_the_ledger();
    let (status, first) = site
        .read(&format!("{CHANGES}?size=2"), "settlement-viewer")
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let shown = |page: &Value| -> Vec<(Value, Value)> {
        page["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|change| (change["ownAfter"].clone(), change["staff"].clone()))
            .collect()
    };
    assert_eq!(
        shown(&first),
        [
            (json!(22_000), json!(MANAGER)),
            (json!(21_000), json!(MANAGER))
        ]
    );
    assert_eq!(first["changes"][0]["merchantId"], masked);
    let next = first["nextBefore"].as_str().unwrap();
    let (_, last) = site
        .read(
            &format!("{CHANGES}?size=2&before={next}"),
            "settlement-viewer",
        )
        .await;
    assert_eq!(shown(&last), [(json!(20_000), json!(MANAGER))]);
    assert_eq!(last["nextBefore"], Value::Null);
    let (_, own) = site
        .read(
            &format!("{CHANGES}?merchantId={merchant}"),
            "settlement-manager",
        )
        .await;
    assert_eq!(shown(&own).len(), 2);
    assert_eq!(own["changes"][0]["merchantId"], merchant);
    let asked: Vec<String> = site
        .asked_of_the_ledger()
        .into_iter()
        .map(|(route, _)| route)
        .collect();
    assert_eq!(
        asked,
        [
            "GET /ledger/payout-limits/changes?size=2".to_owned(),
            format!("GET /ledger/payout-limits/changes?size=2&before={next}"),
            format!("GET /ledger/payout-limits/changes?size=50&merchantId={merchant}"),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_two_logins_is_listed_with_both_names() {
    let site = Site::start().await;
    let page = json!({
        "changes": [{
            "by": "TWO_LOGINS", "requestKey": "raise-1", "version": 3, "merchantId": "1009001",
            "currency": "KRW", "ownBefore": null, "ownAfter": 90_000_000, "requestedBy": "maker",
            "approvedBy": "checker", "reason": "The sales grew", "reference": "CASE-8",
            "changedAt": "2027-01-05T00:01:00Z",
        }],
        "nextBefore": "1799107260000000.t3",
    });
    site.0
        .faults
        .limits
        .the_next(LimitFault::AnswersInstead(StatusCode::OK, page.clone()));

    assert_eq!(
        site.read(CHANGES, "settlement-manager").await,
        (StatusCode::OK, page)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_the_ledger_does_not_answer_says_so_and_a_page_that_is_wrong_is_not_sent() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;

    for path in [
        format!("{LIMITS}?merchantId={merchant}"),
        CHANGES.to_owned(),
    ] {
        for fault in [
            LimitFault::LosesItsAnswer,
            LimitFault::AnswersInstead(StatusCode::INTERNAL_SERVER_ERROR, Value::Null),
            LimitFault::AnswersInstead(StatusCode::NOT_FOUND, Value::Null),
            LimitFault::AnswersInstead(StatusCode::OK, json!({"merchantId": NOBODY})),
        ] {
            site.0.faults.limits.the_next(fault);
            let (status, answer) = site.read(&path, "settlement-viewer").await;
            assert_eq!(
                (status, error(&answer)),
                (StatusCode::SERVICE_UNAVAILABLE, "PAYOUT_LIMITS_NOT_READ"),
                "{path}"
            );
        }
    }
    site.asked_of_the_ledger();
    for (query, refusal) in [
        ("size=0", "INVALID_PAGE"),
        ("before=yesterday", "INVALID_PAGE"),
        ("before=1.p1&before=1.p2", "INVALID_PAGE"),
        ("merchantId=m-1", "INVALID_MERCHANT_ID"),
    ] {
        let (status, answer) = site
            .read(&format!("{CHANGES}?{query}"), "settlement-viewer")
            .await;
        assert_eq!(
            (status, error(&answer)),
            (StatusCode::BAD_REQUEST, refusal),
            "{query}"
        );
    }
    assert_eq!(site.asked_of_the_ledger(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_raise_without_a_sign_in_of_the_last_five_minutes_is_refused_and_never_reaches_the_ledger()
 {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let change = raise(&merchant, 20_000, None);
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let long_ago = signed_in(LONG_AGO);
    let later = signed_in(-3_600);
    let just_now = signed_in(JUST_NOW);
    let with_a_fraction = format!("{now}.0");
    let as_a_power = format!("{}e9", now / 1_000_000_000);
    let signed = format!("+{now}");
    let padded = format!("{now} {now}");
    let told: [&[&str]; 12] = [
        &[],
        &[&long_ago],
        &[&later],
        &[""],
        &["just now"],
        &["-1"],
        &[&with_a_fraction],
        &[&as_a_power],
        &[&signed],
        &[&padded],
        &["99999999999999999999999999"],
        &[&just_now, &just_now],
    ];

    for told in told {
        let (status, answer) = site.change_signed_in(told, &change).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{told:?}: {answer}");
        assert_eq!(error(&answer), "FRESH_SIGN_IN_REQUIRED", "{told:?}");
        let message = answer["message"].as_str().unwrap();
        assert!(message.contains("was not sent to the ledger"), "{message}");
    }
    assert_eq!(site.changes_sent_to_the_ledger(), 0);
    assert_eq!(site.kept().await, []);

    let (status, answer) = site.change_signed_in(&[&just_now], &change).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(site.kept().await, [kept_by(&change, MANAGER)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_lowers_what_applies_is_never_asked_for_a_sign_in() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let long_ago = signed_in(LONG_AGO);
    let first = raise(&merchant, 20_000, None);
    let (status, answer) = site.change(&first).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let lower = raise(&merchant, 10_000, Some(20_000));
    let (status, answer) = site.change_signed_in(&[], &lower).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let to_the_default = back_to_the_default(&merchant, 10_000);
    let (status, answer) = site
        .change_signed_in(&["not a time"], &to_the_default)
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let below_the_default = raise(&merchant, DEFAULT - 1, None);
    let (status, answer) = site
        .change_signed_in(&[&long_ago], &below_the_default)
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let lower_still = raise(&merchant, 1_000, Some(DEFAULT - 1));
    let (status, answer) = site.change_signed_in(&[], &lower_still).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let kept = [
        kept_by(&first, MANAGER),
        kept_by(&lower, MANAGER),
        kept_by(&to_the_default, MANAGER),
        kept_by(&below_the_default, MANAGER),
        kept_by(&lower_still, MANAGER),
    ];
    assert_eq!(site.kept().await, kept);

    site.asked_of_the_ledger();
    let up_to_the_default = back_to_the_default(&merchant, 1_000);
    let a_little_more = raise(&merchant, 1_001, Some(1_000));
    for (told, change) in [
        (&[][..], &up_to_the_default),
        (&[long_ago.as_str()][..], &up_to_the_default),
        (&[][..], &a_little_more),
    ] {
        let (status, answer) = site.change_signed_in(told, change).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{change}: {answer}");
        assert_eq!(error(&answer), "FRESH_SIGN_IN_REQUIRED", "{change}");
    }
    assert_eq!(site.changes_sent_to_the_ledger(), 0);
    assert_eq!(site.kept().await, kept);

    let (status, answer) = site.change(&up_to_the_default).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (&answer["ownBefore"], &answer["ownAfter"]),
        (&json!(1_000), &Value::Null)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_judged_by_what_it_expects_so_an_old_page_never_turns_a_raise_into_a_lowering()
{
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let first = raise(&merchant, 20_000, None);
    let (status, answer) = site.change(&first).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    site.asked_of_the_ledger();

    let lower_than_the_page_saw = raise(&merchant, 30_000, Some(50_000));
    let (status, answer) = site.change_signed_in(&[], &lower_than_the_page_saw).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYOUT_LIMIT_CHANGED_MEANWHILE");
    assert_eq!(site.changes_sent_to_the_ledger(), 1);

    let higher_than_the_page_saw = raise(&merchant, 30_000, None);
    let (status, answer) = site.change_signed_in(&[], &higher_than_the_page_saw).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(error(&answer), "FRESH_SIGN_IN_REQUIRED");
    assert_eq!(site.changes_sent_to_the_ledger(), 0);

    let (status, answer) = site.change(&higher_than_the_page_saw).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYOUT_LIMIT_CHANGED_MEANWHILE");
    assert_eq!(site.kept().await, [kept_by(&first, MANAGER)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_lowering_is_told_again_without_a_sign_in_and_a_kept_raise_after_a_fresh_one() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let long_ago = signed_in(LONG_AGO);
    let raised = raise(&merchant, 20_000, None);
    let (status, kept_raise) = site.change(&raised).await;
    assert_eq!(status, StatusCode::OK, "{kept_raise}");
    site.asked_of_the_ledger();

    let (status, answer) = site.change_signed_in(&[&long_ago], &raised).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(error(&answer), "FRESH_SIGN_IN_REQUIRED");
    assert_eq!(site.changes_sent_to_the_ledger(), 0);
    assert_eq!(
        site.change(&raised).await,
        (StatusCode::OK, kept_raise.clone())
    );

    let lowered = raise(&merchant, 10_000, Some(20_000));
    let (status, kept_lowering) = site.change_signed_in(&[], &lowered).await;
    assert_eq!(status, StatusCode::OK, "{kept_lowering}");
    assert_eq!(
        site.change_signed_in(&[&long_ago], &lowered).await,
        (StatusCode::OK, kept_lowering)
    );
    assert_eq!(
        site.kept().await,
        [kept_by(&raised, MANAGER), kept_by(&lowered, MANAGER)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_whose_default_cannot_be_read_is_not_sent_and_says_that_nothing_changed() {
    let site = Site::start().await;
    let merchant = site.0.a_merchant().await;
    let first = raise(&merchant, 20_000, None);
    let (status, answer) = site.change(&first).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    site.asked_of_the_ledger();
    let lower = raise(&merchant, 10_000, Some(20_000));

    for fault in [
        LimitFault::LosesItsAnswer,
        LimitFault::AnswersInstead(StatusCode::INTERNAL_SERVER_ERROR, Value::Null),
        LimitFault::AnswersInstead(StatusCode::OK, json!({"merchantId": NOBODY})),
    ] {
        site.0.faults.limits.the_next(fault);
        let (status, answer) = site.change_signed_in(&[], &lower).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
        assert_eq!(error(&answer), "PAYOUT_LIMIT_NOT_JUDGED");
        let message = answer["message"].as_str().unwrap();
        assert!(message.contains("was not sent to the ledger"), "{message}");
    }
    assert_eq!(site.changes_sent_to_the_ledger(), 0);
    assert_eq!(site.kept().await, [kept_by(&first, MANAGER)]);

    let (status, answer) = site.change_signed_in(&[], &lower).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}
