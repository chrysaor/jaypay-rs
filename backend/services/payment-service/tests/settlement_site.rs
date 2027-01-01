mod support;

use std::{collections::BTreeSet, path::PathBuf};

use payment_service::adapter::settlement_site::{GROUPS, ROUTES, SettlementRole, VIEWS};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{Payment, error, jaypay::BALANCED};

const MANAGER: &str = "manager-kim";
const EVERY_GROUP: &str = "finance,merchant-operations,risk";
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const LIFTED: &str = r#"{"reasonCode":"CONFIRMED_WITH_THE_OTHER_SIDE","reason":"The review ended","reference":"CASE-36"}"#;
const EVIDENCE: &str = r#"{"reasonCode":"CONFIRMED_WITH_THE_OTHER_SIDE","reason":"The merchant is under review","reference":"CASE-35"}"#;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn concrete(path: &str) -> String {
    path.split('/')
        .map(|part| {
            if part.starts_with('{') {
                "1".to_owned()
            } else {
                part.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn body_of(method: &str) -> Option<&'static str> {
    (method != "GET").then_some(r#"{"reasonCode":"OTHER","reason":"checked","everySeconds":600}"#)
}

async fn call_as(
    service: &Payment,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = reqwest::Client::new().request(
        Method::from_bytes(method.as_bytes()).unwrap(),
        format!("{}{path}", service.service),
    );
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if let Some(body) = body {
        request = request
            .header("content-type", "application/json")
            .body(body.to_owned());
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn as_staff(
    service: &Payment,
    method: &str,
    path: &str,
    roles: &str,
    groups: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    call_as(
        service,
        method,
        path,
        &[
            ("x-jaypay-staff", MANAGER),
            ("x-jaypay-staff-roles", roles),
            ("x-jaypay-staff-groups", groups),
        ],
        body,
    )
    .await
}

async fn stop(service: &Payment, body: &str) -> (StatusCode, Value) {
    let body = service
        .naming_the_stop(serde_json::from_str(body).unwrap())
        .to_string();
    as_staff(
        service,
        "POST",
        "/settlement/payout-stop",
        "settlement-manager",
        "finance",
        Some(&body),
    )
    .await
}

async fn lift(service: &Payment, body: &str) -> (StatusCode, Value) {
    let body = service
        .naming_the_block(serde_json::from_str(body).unwrap())
        .await
        .to_string();
    as_staff(
        service,
        "POST",
        "/settlement/payout-stop/lift",
        "settlement-manager",
        "risk",
        Some(&body),
    )
    .await
}

fn with_merchant(body: &str, merchant: &str) -> String {
    let mut value: Value = serde_json::from_str(body).unwrap();
    value["merchantId"] = json!(merchant);
    value.to_string()
}

fn lower_role(role: SettlementRole) -> Option<SettlementRole> {
    SettlementRole::ALL
        .into_iter()
        .rev()
        .find(|lower| *lower < role)
}

#[tokio::test]
async fn each_route_answers_403_to_a_role_below_its_own_and_to_a_group_outside_its_view() {
    let service = Payment::start().await;

    for route in &ROUTES {
        let view = VIEWS.iter().find(|view| view.name == route.view).unwrap();
        let path = concrete(route.path);
        let body = body_of(route.method);
        let inside = view.groups.join(",");
        let outside: Vec<&str> = GROUPS
            .into_iter()
            .filter(|group| !view.groups.contains(group))
            .collect();

        if let Some(lower) = lower_role(route.role) {
            let (status, answer) =
                as_staff(&service, route.method, &path, lower.as_str(), &inside, body).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{} {path} {lower:?}",
                route.method
            );
            assert_eq!(error(&answer), "VIEW_NOT_OPEN");
        }
        if !outside.is_empty() {
            let (status, answer) = as_staff(
                &service,
                route.method,
                &path,
                "settlement-manager",
                &outside.join(","),
                body,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{} {path}", route.method);
            assert_eq!(error(&answer), "VIEW_NOT_OPEN");
        }
        for admin_console in ["viewer", "operator", "admin"] {
            let (status, _) = as_staff(
                &service,
                route.method,
                &path,
                admin_console,
                EVERY_GROUP,
                body,
            )
            .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{} {path} {admin_console}",
                route.method
            );
        }
        let (status, answer) = as_staff(
            &service,
            route.method,
            &path,
            route.role.as_str(),
            view.groups[0],
            body,
        )
        .await;
        assert_ne!(
            status,
            StatusCode::FORBIDDEN,
            "{} {path}: {answer}",
            route.method
        );
    }
}

#[tokio::test]
async fn a_call_without_a_staff_member_names_its_service_or_is_refused() {
    let service = Payment::start().await;

    let (status, answer) = call_as(&service, "GET", "/settlement/payout-stop", &[], None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(error(&answer), "SERVICE_NOT_NAMED");

    let (status, answer) = call_as(
        &service,
        "GET",
        "/settlement/payout-stop",
        &[("x-jaypay-service", "smoke")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let (status, answer) = call_as(
        &service,
        "GET",
        "/settlement/payout-stop",
        &[("x-jaypay-staff", MANAGER), ("x-jaypay-service", "smoke")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(error(&answer), "VIEW_NOT_OPEN");
}

#[tokio::test]
async fn below_a_settlement_manager_the_api_answers_member_ids_masked() {
    let service = Payment::start().await;
    service.jaypay.with(|ledger| ledger.next_member = 1_000_000);
    let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    assert_eq!(merchant, "1009001");
    service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;

    let path = "/settlement/payouts?status=UNCONFIRMED";
    let (status, as_operator) = as_staff(
        &service,
        "GET",
        path,
        "settlement-operator",
        "merchant-operations",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{as_operator}");
    assert_eq!(as_operator["payouts"][0]["merchantId"], "10••••01");
    let (_, as_manager) =
        as_staff(&service, "GET", path, "settlement-manager", "finance", None).await;
    assert_eq!(as_manager["payouts"][0]["merchantId"], merchant);
    let (_, as_service) = call_as(
        &service,
        "GET",
        path,
        &[("x-jaypay-service", "smoke")],
        None,
    )
    .await;
    assert_eq!(as_service["payouts"][0]["merchantId"], merchant);

    let (_, unpaid) = as_staff(
        &service,
        "GET",
        "/settlement/unpaid-payments",
        "settlement-operator",
        "finance",
        None,
    )
    .await;
    assert_eq!(unpaid["payments"][0]["franchiseId"], "10••••01");

    let (status, stopped) = stop(&service, &with_merchant(EVIDENCE, &merchant)).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    let (_, listed) = as_staff(
        &service,
        "GET",
        "/settlement/payout-stop/merchants",
        "settlement-viewer",
        "risk",
        None,
    )
    .await;
    assert_eq!(listed["stops"][0]["merchantId"], "10••••01");
    assert_eq!(listed["stops"][0]["stoppedBy"], MANAGER);
}

#[tokio::test]
async fn a_settlement_manager_stops_every_payout_with_evidence_and_only_a_lift_ends_it() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    let one = service.paid(&merchant, 9700).await;

    let (status, stopped) = stop(&service, EVIDENCE).await;

    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["outcome"], "OPENED");
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["cause"], "STAFF");
    let stopped = service.payout_stop().await;
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["cause"], "STAFF");
    assert_eq!(stopped["stoppedBy"], MANAGER);
    assert_eq!(stopped["reasonCode"], "CONFIRMED_WITH_THE_OTHER_SIDE");
    assert_eq!(stopped["reason"], "The merchant is under review");
    assert_eq!(stopped["reference"], "CASE-35");
    assert_eq!(stopped["merchantId"], Value::Null);
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 1"
    );

    let (status, again) = stop(&service, EVIDENCE).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(error(&again), "PAYOUTS_ALREADY_STOPPED");

    service.jaypay.reconciliation_answers(200, BALANCED);
    service.settle().await;
    service.settle().await;
    assert_eq!(service.status_of(one).await, "PAID");
    assert!(service.jaypay.sent().is_empty());
    assert!(service.jaypay.recorded().is_empty());
    assert!(service.batches().await.is_empty());
    assert_eq!(service.payout_stop().await["cause"], "STAFF");

    for (body, refusal) in [
        (
            r#"{"reason":"The review ended"}"#,
            "REVIEW_REASON_CODE_UNKNOWN",
        ),
        (r#"{"reasonCode":"OTHER"}"#, "REVIEW_REASON_REQUIRED"),
    ] {
        let (status, refused) = lift(&service, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {refused}");
        assert_eq!(error(&refused), refusal, "{body}");
    }
    let (status, lifted) = lift(&service, LIFTED).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED");
    assert_eq!(lifted["stopped"], false);
    let kept: (String, String, String, String) = sqlx::query_as(
        "SELECT staff, reason, reason_code, reference FROM payout_control_command \
         WHERE operation = 'LIFT'",
    )
    .fetch_one(service.money().database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        (
            MANAGER.to_owned(),
            "The review ended".to_owned(),
            "CONFIRMED_WITH_THE_OTHER_SIDE".to_owned(),
            "CASE-36".to_owned()
        )
    );
    assert_eq!(service.payout_stop().await["stopped"], false);
    service.settle().await;
    assert_eq!(service.status_of(one).await, "SETTLED");
}

#[tokio::test]
async fn a_stop_of_one_merchant_holds_only_its_payouts_names_its_cause_and_outlives_its_reconciliation()
 {
    let service = Payment::start().await;
    let stopped_merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    let other = service.merchant_with_account("otherbank", "200-2").await;
    let held = service.paid(&stopped_merchant, 9700).await;
    let paid = service.paid(&other, 4825).await;

    let (status, stopped) = stop(&service, &with_merchant(EVIDENCE, &stopped_merchant)).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["merchantId"], stopped_merchant.as_str());
    assert_eq!(service.payout_stop().await["stopped"], false);
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 0"
    );
    let (status, again) = stop(&service, &with_merchant(EVIDENCE, &stopped_merchant)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(error(&again), "PAYOUTS_ALREADY_STOPPED");

    service.settle().await;
    service.settlement.reconcile_merchants().await.unwrap();
    service.settle().await;

    assert_eq!(service.status_of(paid).await, "SETTLED");
    assert_eq!(service.status_of(held).await, "PAID");
    assert_eq!(service.jaypay.sent(), ["200-2:4825 SUCCEEDED"]);
    assert_eq!(service.jaypay.recorded().len(), 1);
    assert_eq!(service.batches().await.len(), 1);
    let (_, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(unpaid["payments"][0]["paymentId"], held);
    assert_eq!(unpaid["payments"][0]["reason"], "MERCHANT_PAYOUTS_STOPPED");

    let (status, not_stopped) = lift(&service, &with_merchant(LIFTED, &other)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{not_stopped}");
    assert_eq!(error(&not_stopped), "PAYOUTS_NOT_STOPPED");
    let (status, lifted) = lift(&service, &with_merchant(LIFTED, &stopped_merchant)).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["merchantId"], stopped_merchant.as_str());
    service.settle().await;
    assert_eq!(service.status_of(held).await, "SETTLED");
}

#[tokio::test]
async fn a_stop_needs_a_reason_a_known_code_and_a_merchant_id_that_is_a_number() {
    let service = Payment::start().await;

    for (body, refusal) in [
        (r#"{"reasonCode":"OTHER"}"#, "REVIEW_REASON_REQUIRED"),
        (
            r#"{"reasonCode":"BECAUSE","reason":"x"}"#,
            "REVIEW_REASON_CODE_UNKNOWN",
        ),
        (
            r#"{"reasonCode":"OTHER","reason":"x","merchantId":"not-a-number"}"#,
            "INVALID_MERCHANT_ID",
        ),
    ] {
        let (status, answer) = stop(&service, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(error(&answer), refusal, "{body}");
    }
    assert_eq!(service.money().open_blocks().await, []);
}

fn settlement_site_of_the_gateway() -> String {
    let values =
        std::fs::read_to_string(repository().join("deploy/charts/gateway/values.yaml")).unwrap();
    let start = values.find("\nsettlementSite:\n").unwrap() + 1;
    values[start..]
        .lines()
        .skip(1)
        .take_while(|line| line.starts_with(' ') || line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn listed_under(section: &str, key: &str) -> Vec<(String, Vec<String>)> {
    let mut lines = section
        .lines()
        .skip_while(|line| *line != format!("  {key}:"));
    lines.next();
    lines
        .take_while(|line| line.starts_with("    "))
        .filter_map(|line| {
            let (name, list) = line.trim().split_once(": ")?;
            let list = list.strip_prefix('[')?.strip_suffix(']')?;
            Some((
                name.to_owned(),
                list.split(", ").map(str::to_owned).collect(),
            ))
        })
        .collect()
}

fn field<'a>(line: &'a str, name: &str) -> &'a str {
    let start = line.find(&format!("{name}: ")).unwrap() + name.len() + 2;
    let rest = &line[start..];
    let end = rest.find([',', '}']).unwrap();
    rest[..end].trim().trim_matches('"')
}

#[test]
fn the_registry_of_payment_service_is_the_settlement_site_of_the_gateway() {
    let site = settlement_site_of_the_gateway();

    let views: Vec<(String, Vec<String>)> = VIEWS
        .iter()
        .map(|view| {
            (
                view.name.to_owned(),
                view.groups
                    .iter()
                    .map(|group| (*group).to_owned())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(listed_under(&site, "views"), views);

    let roles: Vec<(String, Vec<String>)> = SettlementRole::ALL
        .into_iter()
        .map(|role| {
            (
                role.as_str().to_owned(),
                SettlementRole::ALL
                    .into_iter()
                    .filter(|admitted| *admitted >= role)
                    .map(|admitted| admitted.as_str().to_owned())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(listed_under(&site, "roles"), roles);

    let gateway: BTreeSet<(String, String, String, String)> = site
        .lines()
        .filter(|line| line.trim_start().starts_with("- { view:"))
        .map(|line| {
            (
                field(line, "method").to_owned(),
                format!("/api/{}{}", field(line, "service"), field(line, "path")),
                field(line, "view").to_owned(),
                field(line, "role").to_owned(),
            )
        })
        .collect();
    let registry: BTreeSet<(String, String, String, String)> = ROUTES
        .iter()
        .map(|route| {
            let path = route
                .path
                .split('/')
                .map(|part| {
                    if part.starts_with('{') {
                        "[0-9]+"
                    } else {
                        part
                    }
                })
                .collect::<Vec<_>>()
                .join("/");
            (
                route.method.to_owned(),
                format!("/api/payment{path}"),
                route.view.to_owned(),
                route.role.as_str().to_owned(),
            )
        })
        .collect();
    assert_eq!(gateway, registry);
}

fn routes_in(router: &str) -> BTreeSet<(String, String)> {
    let mut served = BTreeSet::new();
    for routed in router.split(".route(").skip(1) {
        let path = routed.split('"').nth(1).unwrap();
        for method in ["get", "post", "put", "delete", "patch"] {
            if routed.contains(&format!("{method}(")) {
                served.insert((method.to_uppercase(), path.to_owned()));
            }
        }
    }
    served
}

fn routes_served_by(file: &str) -> BTreeSet<(String, String)> {
    let source = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/adapter/web")
            .join(file),
    )
    .unwrap();
    let routed = &source[source.find("fn routes<").unwrap()..];
    routes_in(&routed[..routed.find(".route_layer(").unwrap()])
}

#[test]
fn every_settlement_route_of_payment_service_is_in_the_registry() {
    let web = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/adapter/web.rs"),
    )
    .unwrap();
    let start = web.find("fn settlement_routes<").unwrap();
    let end = start + web[start..].find(".route_layer(").unwrap();
    let mut served = routes_in(&web[start..end]);
    for (method, path) in jaypay_common::approval_book::ROUTES {
        served.insert((method.to_owned(), format!("/settlement{path}")));
    }
    for (method, path) in payment_service::adapter::reports::routes_served() {
        served.insert((method.to_owned(), path.to_owned()));
    }
    for (file, routes) in [
        (
            "payout_authority.rs",
            [
                ("GET", "/settlement/payout-authority"),
                ("POST", "/settlement/payout-authority/adoption"),
            ]
            .as_slice(),
        ),
        (
            "payout_limits.rs",
            &[
                ("GET", "/settlement/payout-limits"),
                ("POST", "/settlement/payout-limits"),
                ("GET", "/settlement/payout-limits/changes"),
            ],
        ),
    ] {
        let routes: BTreeSet<(String, String)> = routes
            .iter()
            .map(|(method, path)| ((*method).to_owned(), (*path).to_owned()))
            .collect();
        assert_eq!(routes_served_by(file), routes, "{file}");
        served.extend(routes);
    }
    let registered: BTreeSet<(String, String)> = ROUTES
        .iter()
        .map(|route| (route.method.to_owned(), route.path.to_owned()))
        .collect();
    assert_eq!(served, registered);
    let outside = &web[..start];
    assert!(
        !outside.contains("\"/settlement/"),
        "a route under /settlement/ is served outside the registry"
    );
}

#[tokio::test]
async fn an_operator_in_risk_reads_the_approvals_the_refunds_and_the_negative_balances() {
    let service = Payment::start().await;

    for path in [
        "/settlement/approvals",
        "/settlement/refunds?status=REQUESTED",
        "/settlement/negative-balances",
    ] {
        let (status, answer) =
            as_staff(&service, "GET", path, "settlement-operator", "risk", None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
    }
}
