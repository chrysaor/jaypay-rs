use axum::{
    body::{Body, to_bytes},
    extract::{MatchedPath, Request},
    http::{
        HeaderMap, StatusCode,
        header::{CONTENT_LENGTH, CONTENT_TYPE},
    },
    middleware::Next,
    response::Response,
};
use base64::Engine;
use jaypay_common::{
    error::{Refusal, default_error},
    staff::{self, Requester, SERVICE_NOT_NAMED},
};
use serde_json::Value;

pub const ROLES_HEADER: &str = "x-jaypay-staff-roles";
pub const GROUPS_HEADER: &str = "x-jaypay-staff-groups";
pub const MEMBER_ID_FIELDS: [&str; 5] = [
    "merchantId",
    "franchiseId",
    "requestMembershipId",
    "membershipId",
    "payerId",
];
const LONGEST_ANSWER: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettlementRole {
    Viewer,
    Operator,
    Manager,
    Admin,
}

impl SettlementRole {
    pub const ALL: [Self; 4] = [Self::Viewer, Self::Operator, Self::Manager, Self::Admin];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "settlement-viewer",
            Self::Operator => "settlement-operator",
            Self::Manager => "settlement-manager",
            Self::Admin => "settlement-admin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.as_str() == value)
    }
}

pub const GROUPS: [&str; 3] = ["finance", "merchant-operations", "risk"];

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub name: &'static str,
    pub groups: &'static [&'static str],
}

pub const VIEWS: [View; 10] = [
    View {
        name: "payouts",
        groups: &["finance", "merchant-operations"],
    },
    View {
        name: "unpaid-payments",
        groups: &["finance", "merchant-operations"],
    },
    View {
        name: "merchant-reconciliation",
        groups: &["finance", "merchant-operations", "risk"],
    },
    View {
        name: "reconciliation-schedule",
        groups: &["finance"],
    },
    View {
        name: "payout-stop",
        groups: &["finance", "risk"],
    },
    View {
        name: "approvals",
        groups: &["finance", "merchant-operations", "risk"],
    },
    View {
        name: "refunds",
        groups: &["finance", "merchant-operations", "risk"],
    },
    View {
        name: "webhook-deliveries",
        groups: &["merchant-operations"],
    },
    View {
        name: "reports",
        groups: &["finance", "merchant-operations", "risk"],
    },
    View {
        name: "exports",
        groups: &["finance", "merchant-operations", "risk"],
    },
];

#[derive(Debug, PartialEq, Eq)]
pub struct SiteRoute {
    pub method: &'static str,
    pub path: &'static str,
    pub view: &'static str,
    pub role: SettlementRole,
}

const fn route(
    method: &'static str,
    path: &'static str,
    view: &'static str,
    role: SettlementRole,
) -> SiteRoute {
    SiteRoute {
        method,
        path,
        view,
        role,
    }
}

use SettlementRole::{Admin, Manager, Operator, Viewer};

pub const ROUTES: [SiteRoute; 54] = [
    route("GET", "/settlement/payouts", "payouts", Operator),
    route(
        "POST",
        "/settlement/payouts/{payoutId}/ask-again",
        "payouts",
        Manager,
    ),
    route(
        "POST",
        "/settlement/payouts/{payoutId}/new-attempt",
        "payouts",
        Manager,
    ),
    route(
        "POST",
        "/settlement/payouts/{payoutId}/acknowledge",
        "payouts",
        Manager,
    ),
    route(
        "POST",
        "/settlement/payouts/{payoutId}/acknowledge-closed-but-paid",
        "payouts",
        Manager,
    ),
    route(
        "POST",
        "/settlement/payouts/{payoutId}/close-as-paid",
        "payouts",
        Manager,
    ),
    route(
        "POST",
        "/settlement/payouts/{payoutId}/close-as-not-paid",
        "payouts",
        Manager,
    ),
    route(
        "GET",
        "/settlement/unpaid-payments",
        "unpaid-payments",
        Operator,
    ),
    route(
        "POST",
        "/settlement/unpaid-payments/{paymentId}/settle-again",
        "unpaid-payments",
        Manager,
    ),
    route(
        "GET",
        "/settlement/merchant-reconciliation",
        "merchant-reconciliation",
        Operator,
    ),
    route(
        "POST",
        "/settlement/merchant-reconciliation/{merchantId}/reconcile-again",
        "merchant-reconciliation",
        Manager,
    ),
    route(
        "GET",
        "/settlement/merchant-reconciliation/schedule",
        "reconciliation-schedule",
        Viewer,
    ),
    route(
        "GET",
        "/settlement/merchant-reconciliation/schedule/changes",
        "reconciliation-schedule",
        Viewer,
    ),
    route(
        "PUT",
        "/settlement/merchant-reconciliation/schedule",
        "reconciliation-schedule",
        Manager,
    ),
    route("GET", "/settlement/payout-stop", "payout-stop", Viewer),
    route("POST", "/settlement/payout-stop", "payout-stop", Manager),
    route(
        "POST",
        "/settlement/payout-stop/lift",
        "payout-stop",
        Manager,
    ),
    route(
        "GET",
        "/settlement/payout-stop/merchants",
        "payout-stop",
        Viewer,
    ),
    route("GET", "/settlement/approvals", "approvals", Operator),
    route(
        "POST",
        "/settlement/approvals/{approvalId}/approve",
        "approvals",
        Manager,
    ),
    route(
        "POST",
        "/settlement/approvals/{approvalId}/approve-as-admin",
        "approvals",
        Manager,
    ),
    route(
        "POST",
        "/settlement/approvals/{approvalId}/refuse",
        "approvals",
        Manager,
    ),
    route(
        "POST",
        "/settlement/approvals/{approvalId}/cancel",
        "approvals",
        Manager,
    ),
    route("GET", "/settlement/refunds", "refunds", Operator),
    route(
        "POST",
        "/settlement/refunds/{refundId}/ask-again",
        "refunds",
        Manager,
    ),
    route(
        "POST",
        "/settlement/refunds/{refundId}/close",
        "refunds",
        Manager,
    ),
    route(
        "POST",
        "/settlement/refunds/{refundId}/approve",
        "refunds",
        Manager,
    ),
    route(
        "POST",
        "/settlement/refunds/{refundId}/refuse",
        "refunds",
        Manager,
    ),
    route("GET", "/settlement/negative-balances", "refunds", Operator),
    route(
        "GET",
        "/settlement/webhook-deliveries",
        "webhook-deliveries",
        Operator,
    ),
    route(
        "POST",
        "/settlement/webhook-deliveries/{deliveryId}/resend",
        "webhook-deliveries",
        Manager,
    ),
    route("GET", "/settlement/reports/copies", "reports", Viewer),
    route("GET", "/settlement/reports/sales", "reports", Viewer),
    route(
        "GET",
        "/settlement/reports/settlement-times",
        "reports",
        Viewer,
    ),
    route("GET", "/settlement/reports/payables", "reports", Viewer),
    route(
        "GET",
        "/settlement/reports/failed-payments",
        "reports",
        Viewer,
    ),
    route("GET", "/settlement/reports/by-domain", "reports", Viewer),
    route("GET", "/settlement/payouts/export", "payouts", Operator),
    route(
        "GET",
        "/settlement/unpaid-payments/export",
        "unpaid-payments",
        Operator,
    ),
    route(
        "GET",
        "/settlement/merchant-reconciliation/export",
        "merchant-reconciliation",
        Operator,
    ),
    route(
        "GET",
        "/settlement/merchant-reconciliation/schedule/changes/export",
        "reconciliation-schedule",
        Viewer,
    ),
    route(
        "GET",
        "/settlement/payout-stop/merchants/export",
        "payout-stop",
        Viewer,
    ),
    route("GET", "/settlement/approvals/export", "approvals", Operator),
    route("GET", "/settlement/refunds/export", "refunds", Operator),
    route(
        "GET",
        "/settlement/negative-balances/export",
        "refunds",
        Operator,
    ),
    route(
        "GET",
        "/settlement/webhook-deliveries/export",
        "webhook-deliveries",
        Operator,
    ),
    route("GET", "/settlement/exports", "exports", Manager),
    route("GET", "/settlement/exports/export", "exports", Manager),
    route("GET", "/settlement/payout-authority", "payout-stop", Admin),
    route(
        "POST",
        "/settlement/payout-authority/pause",
        "payout-stop",
        Admin,
    ),
    route(
        "POST",
        "/settlement/payout-authority/activation",
        "payout-stop",
        Admin,
    ),
    route(
        "POST",
        "/settlement/payout-authority/hold",
        "payout-stop",
        Admin,
    ),
    route(
        "POST",
        "/settlement/payout-authority/hold/release",
        "payout-stop",
        Admin,
    ),
    route(
        "POST",
        "/settlement/payout-authority/permits/{permitId}/retirement",
        "payout-stop",
        Admin,
    ),
];

pub const VIEW_NOT_REGISTERED: Refusal = Refusal {
    error: "VIEW_NOT_REGISTERED",
    message: "No view of the settlement site holds this route, so nobody may call it.",
};

pub const VIEW_NOT_OPEN: Refusal = Refusal {
    error: "VIEW_NOT_OPEN",
    message: "Your settlement role or your groups do not open this view of the settlement site.",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    Service,
    Staff(SettlementRole),
}

impl Reader {
    pub fn sees_member_ids(self) -> bool {
        match self {
            Self::Service => true,
            Self::Staff(role) => role >= SettlementRole::Manager,
        }
    }
}

pub fn route_of(method: &str, path: &str) -> Option<&'static SiteRoute> {
    ROUTES
        .iter()
        .find(|route| route.method == method && route.path == path)
}

pub fn view_of(name: &str) -> Option<&'static View> {
    VIEWS.iter().find(|view| view.name == name)
}

fn encoded_list(value: &str) -> Option<Vec<String>> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .ok()?;
    serde_json::from_str::<Vec<String>>(&String::from_utf8(decoded).ok()?).ok()
}

fn listed(headers: &HeaderMap, name: &str) -> Vec<String> {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| {
            encoded_list(value).unwrap_or_else(|| value.split(',').map(str::to_owned).collect())
        })
        .map(|item| item.trim().trim_start_matches('/').to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

pub fn groups_held(headers: &HeaderMap) -> Vec<&'static str> {
    let held = listed(headers, GROUPS_HEADER);
    GROUPS
        .into_iter()
        .filter(|group| held.iter().any(|held| held == group))
        .collect()
}

pub fn roles_named(headers: &HeaderMap) -> Vec<String> {
    listed(headers, ROLES_HEADER)
}

pub fn highest_role(headers: &HeaderMap) -> Option<SettlementRole> {
    listed(headers, ROLES_HEADER)
        .iter()
        .filter_map(|role| SettlementRole::parse(role))
        .max()
}

pub fn reader(headers: &HeaderMap, route: &SiteRoute) -> Result<Reader, Refusal> {
    match staff::requester(headers) {
        Requester::CustomerSite => Err(VIEW_NOT_OPEN),
        Requester::Network => staff::service_named(headers)
            .map(|_| Reader::Service)
            .ok_or(SERVICE_NOT_NAMED),
        Requester::AdminConsole => {
            let view = view_of(route.view).ok_or(VIEW_NOT_REGISTERED)?;
            let in_a_group = listed(headers, GROUPS_HEADER)
                .iter()
                .any(|group| view.groups.contains(&group.as_str()));
            match highest_role(headers) {
                Some(role) if role >= route.role && in_a_group => Ok(Reader::Staff(role)),
                _ => Err(VIEW_NOT_OPEN),
            }
        }
    }
}

pub fn masked(id: &str) -> String {
    let digits: Vec<char> = id.chars().collect();
    if digits.len() > 4 {
        let first: String = digits[..2].iter().collect();
        let last: String = digits[digits.len() - 2..].iter().collect();
        format!("{first}••••{last}")
    } else {
        "••••".to_owned()
    }
}

pub fn mask_member_ids(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (name, field) in fields.iter_mut() {
                match field {
                    Value::String(id) if MEMBER_ID_FIELDS.contains(&name.as_str()) => {
                        *id = masked(id);
                    }
                    _ => mask_member_ids(field),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_member_ids),
        _ => {}
    }
}

fn is_json(answer: &Response) -> bool {
    answer
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| kind.starts_with("application/json"))
}

pub async fn admit(matched: MatchedPath, mut request: Request, next: Next) -> Response {
    let Some(route) = route_of(request.method().as_str(), matched.as_str()) else {
        return VIEW_NOT_REGISTERED.answer(StatusCode::FORBIDDEN);
    };
    let reader = match reader(request.headers(), route) {
        Ok(reader) => reader,
        Err(refusal) => {
            tracing::warn!(
                refusal = refusal.error,
                route = matched.as_str(),
                "the settlement site refused a request"
            );
            return refusal.answer(StatusCode::FORBIDDEN);
        }
    };
    let path = request.uri().path().to_owned();
    request.extensions_mut().insert(reader);
    let answer = next.run(request).await;
    if reader.sees_member_ids() || !is_json(&answer) {
        return answer;
    }
    let (mut parts, body) = answer.into_parts();
    let Ok(bytes) = to_bytes(body, LONGEST_ANSWER).await else {
        return default_error(StatusCode::INTERNAL_SERVER_ERROR, &path);
    };
    let Some(mut value) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
    else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    mask_member_ids(&mut value);
    parts.headers.remove(CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(value.to_string()))
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;
    use serde_json::json;

    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(*name, HeaderValue::from_static(value));
        }
        headers
    }

    fn staff(roles: &'static str, groups: &'static str) -> HeaderMap {
        headers(&[
            ("x-jaypay-staff", "kim"),
            (ROLES_HEADER, roles),
            (GROUPS_HEADER, groups),
        ])
    }

    #[test]
    fn roles_and_groups_that_the_gateway_sends_as_an_encoded_list_open_the_view() {
        let from_the_gateway = staff(
            "WyJvZmZsaW5lX2FjY2VzcyIsInVtYV9hdXRob3JpemF0aW9uIiwiZGVmYXVsdC1yb2xlcy1zdGFmZiIsInNldHRsZW1lbnQtdmlld2VyIl0=",
            "WyJmaW5hbmNlIl0=",
        );
        let payout_stop = route_of("GET", "/settlement/payout-stop").unwrap();
        assert_eq!(
            who(&from_the_gateway, payout_stop),
            Ok(Reader::Staff(SettlementRole::Viewer))
        );
        let payouts = route_of("GET", "/settlement/payouts").unwrap();
        assert_eq!(who(&from_the_gateway, payouts), Err("VIEW_NOT_OPEN"));
        let in_a_group_with_a_path = staff("WyJzZXR0bGVtZW50LXZpZXdlciJd", "WyIvZmluYW5jZSJd");
        assert_eq!(
            who(&in_a_group_with_a_path, payout_stop),
            Ok(Reader::Staff(SettlementRole::Viewer))
        );
    }

    fn who(headers: &HeaderMap, route: &SiteRoute) -> Result<Reader, &'static str> {
        reader(headers, route).map_err(|refusal| refusal.error)
    }

    fn get(path: &str) -> &'static SiteRoute {
        route_of("GET", path).unwrap()
    }

    fn post(path: &str) -> &'static SiteRoute {
        route_of("POST", path).unwrap()
    }

    #[test]
    fn a_route_opens_to_a_role_at_or_above_its_own_in_a_group_of_its_view() {
        let payouts = get("/settlement/payouts");
        assert_eq!(
            who(
                &staff("settlement-operator,offline_access", "merchant-operations"),
                payouts
            ),
            Ok(Reader::Staff(SettlementRole::Operator))
        );
        assert_eq!(
            who(&staff("settlement-manager", "/finance,/risk"), payouts),
            Ok(Reader::Staff(SettlementRole::Manager))
        );
        assert_eq!(
            who(&staff("settlement-viewer", "finance"), payouts),
            Err(VIEW_NOT_OPEN.error)
        );
        assert_eq!(
            who(&staff("settlement-manager", "risk"), payouts),
            Err(VIEW_NOT_OPEN.error)
        );
        assert_eq!(
            who(&staff("settlement-manager", ""), payouts),
            Err(VIEW_NOT_OPEN.error)
        );
    }

    #[test]
    fn the_roles_of_the_admin_console_open_no_route() {
        for route in &ROUTES {
            for role in ["viewer", "operator", "admin", "viewer,operator,admin"] {
                assert_eq!(
                    who(&staff(role, "finance,merchant-operations,risk"), route),
                    Err(VIEW_NOT_OPEN.error),
                    "{} {} {role}",
                    route.method,
                    route.path
                );
            }
        }
    }

    #[test]
    fn a_staff_member_without_roles_or_groups_is_refused_even_naming_a_service() {
        let stop = get("/settlement/payout-stop");
        assert_eq!(
            who(
                &headers(&[("x-jaypay-staff", "kim"), ("x-jaypay-service", "smoke")]),
                stop
            ),
            Err(VIEW_NOT_OPEN.error)
        );
    }

    #[test]
    fn a_call_from_inside_the_network_without_a_staff_member_names_its_service() {
        let lift = post("/settlement/payout-stop/lift");
        assert_eq!(who(&headers(&[]), lift), Err(SERVICE_NOT_NAMED.error));
        assert_eq!(
            who(&headers(&[("x-jaypay-service", " ")]), lift),
            Err(SERVICE_NOT_NAMED.error)
        );
        assert_eq!(
            who(&headers(&[("x-jaypay-service", "smoke")]), lift),
            Ok(Reader::Service)
        );
        assert_eq!(
            who(
                &headers(&[
                    ("x-jaypay-customer-site", "true"),
                    ("x-jaypay-service", "smoke")
                ]),
                lift
            ),
            Err(VIEW_NOT_OPEN.error)
        );
    }

    #[test]
    fn every_route_names_a_view_of_the_registry_and_no_route_is_listed_twice() {
        for route in &ROUTES {
            assert!(view_of(route.view).is_some(), "{}", route.view);
            assert_eq!(
                ROUTES
                    .iter()
                    .filter(|other| other.method == route.method && other.path == route.path)
                    .count(),
                1,
                "{} {}",
                route.method,
                route.path
            );
        }
        for view in &VIEWS {
            assert!(
                ROUTES.iter().any(|route| route.view == view.name),
                "{}",
                view.name
            );
            assert!(view.groups.iter().all(|group| GROUPS.contains(group)));
        }
    }

    #[test]
    fn the_groups_a_staff_member_holds_are_the_known_ones_in_the_order_of_the_site() {
        assert_eq!(
            groups_held(&staff("settlement-manager", "/risk, finance,/interns")),
            ["finance", "risk"]
        );
        assert!(groups_held(&staff("settlement-manager", "")).is_empty());
    }

    #[test]
    fn only_a_settlement_manager_and_a_service_see_whole_member_ids() {
        assert!(Reader::Service.sees_member_ids());
        assert!(Reader::Staff(SettlementRole::Manager).sees_member_ids());
        assert!(!Reader::Staff(SettlementRole::Operator).sees_member_ids());
        assert!(!Reader::Staff(SettlementRole::Viewer).sees_member_ids());
    }

    #[test]
    fn a_member_id_keeps_its_first_two_and_last_two_digits_and_a_short_one_nothing() {
        assert_eq!(masked("1000042"), "10••••42");
        assert_eq!(masked("12345"), "12••••45");
        assert_eq!(masked("1234"), "••••");
        assert_eq!(masked("7"), "••••");
        let mut answer = json!({
            "merchantId": "1000042",
            "mismatches": [{"merchantId": null, "found": 1200}, {"merchantId": "9001", "expected": 100}],
            "payments": [{"franchiseId": "5550001", "requestMembershipId": "77", "paymentId": 12345678}],
            "requestId": "payout-12345678-1",
        });
        mask_member_ids(&mut answer);
        assert_eq!(
            answer,
            json!({
                "merchantId": "10••••42",
                "mismatches": [{"merchantId": null, "found": 1200}, {"merchantId": "••••", "expected": 100}],
                "payments": [{"franchiseId": "55••••01", "requestMembershipId": "••••", "paymentId": 12345678}],
                "requestId": "payout-12345678-1",
            })
        );
    }
}
