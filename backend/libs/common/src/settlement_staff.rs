use axum::http::HeaderMap;
use base64::Engine;

pub const ROLES_HEADER: &str = "x-jaypay-staff-roles";
pub const GROUPS_HEADER: &str = "x-jaypay-staff-groups";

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

fn encoded_list(value: &str) -> Option<Vec<String>> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .ok()?;
    serde_json::from_str::<Vec<String>>(&String::from_utf8(decoded).ok()?).ok()
}

pub fn listed(headers: &HeaderMap, name: &str) -> Vec<String> {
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
