use axum::{
    http::{HeaderMap, StatusCode},
    response::Response,
};

use serde::Deserialize;

use crate::{body::Sent, customer::SITE_HEADER, error::Refusal};

pub const STAFF_HEADER: &str = "x-jaypay-staff";
pub const SERVICE_HEADER: &str = "x-jaypay-service";
const LONGEST_SERVICE: usize = 64;
pub const REASON_CODES: [&str; 4] = [
    "SYSTEM_FAULT",
    "CONFIRMED_WITH_THE_OTHER_SIDE",
    "CUSTOMER_REQUEST",
    "OTHER",
];
pub const LONGEST_REASON: usize = 1000;
pub const LONGEST_REFERENCE: usize = 200;
pub const LONGEST_STAFF: usize = 200;
const LONGEST_REASON_CODE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requester {
    AdminConsole,
    CustomerSite,
    Network,
}

pub fn requester(headers: &HeaderMap) -> Requester {
    if headers.contains_key(SITE_HEADER) {
        Requester::CustomerSite
    } else if headers.contains_key(STAFF_HEADER) {
        Requester::AdminConsole
    } else {
        Requester::Network
    }
}

pub fn service_named(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(SERVICE_HEADER)
        .and_then(|service| service.to_str().ok())
        .map(str::trim)
        .filter(|service| !service.is_empty() && service.chars().count() <= LONGEST_SERVICE)
}

pub const SERVICE_NOT_NAMED: Refusal = Refusal {
    error: "SERVICE_NOT_NAMED",
    message: "Name the calling service in X-JayPay-Service, or act through the admin console, the settlement site or the customer site.",
};

pub fn names_staff(headers: &HeaderMap) -> bool {
    requester(headers) == Requester::AdminConsole
}

pub fn staff_named(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(STAFF_HEADER)
        .and_then(|staff| staff.to_str().ok())
        .map(str::trim)
        .filter(|staff| !staff.is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaffReason {
    pub code: &'static str,
    pub note: String,
    pub reference: Option<String>,
    pub staff: String,
}

pub const STAFF_NOT_NAMED: Refusal = Refusal {
    error: "STAFF_NOT_NAMED",
    message: "Act through the admin console or the settlement site, which name the staff member who acts.",
};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasonSent {
    #[serde(default)]
    pub reason: Sent<String>,
    #[serde(default)]
    pub reason_code: Sent<String>,
    #[serde(default)]
    pub reference: Sent<String>,
}

pub fn staff_reason(sent: ReasonSent, headers: &HeaderMap) -> Result<StaffReason, Box<Response>> {
    reason_of(sent, staff_named(headers))
}

pub fn reason_of(sent: ReasonSent, staff: Option<&str>) -> Result<StaffReason, Box<Response>> {
    let trimmed = |field: Sent<String>, longest: usize| {
        field
            .read()
            .ok()
            .flatten()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value.chars().count() <= longest)
    };
    let refused = |refusal: Refusal, status: StatusCode| Box::new(refusal.answer(status));
    let Some(note) = trimmed(sent.reason, LONGEST_REASON) else {
        return Err(refused(
            Refusal {
                error: "REVIEW_REASON_REQUIRED",
                message: "Send the reason for this action, 1 to 1000 characters.",
            },
            StatusCode::BAD_REQUEST,
        ));
    };
    let Some(code) = trimmed(sent.reason_code, LONGEST_REASON_CODE)
        .and_then(|code| REASON_CODES.into_iter().find(|known| *known == code))
    else {
        return Err(refused(
            Refusal {
                error: "REVIEW_REASON_CODE_UNKNOWN",
                message: "Send the reasonCode SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST or OTHER.",
            },
            StatusCode::BAD_REQUEST,
        ));
    };
    let Some(staff) = staff else {
        return Err(refused(STAFF_NOT_NAMED, StatusCode::FORBIDDEN));
    };
    Ok(StaffReason {
        code,
        note,
        reference: trimmed(sent.reference, LONGEST_REFERENCE),
        staff: staff.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderValue, header::CONTENT_TYPE};

    use super::*;
    use crate::customer::MEMBER_HEADER;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        for (name, value) in pairs {
            headers.append(*name, HeaderValue::from_static(value));
        }
        headers
    }

    fn fields(body: &str) -> ReasonSent {
        serde_json::from_str(body).unwrap()
    }

    #[test]
    fn a_request_is_of_the_customer_site_when_it_carries_its_mark_even_with_a_staff_name() {
        assert_eq!(requester(&headers(&[])), Requester::Network);
        assert_eq!(
            requester(&headers(&[(STAFF_HEADER, "kim")])),
            Requester::AdminConsole
        );
        assert_eq!(
            requester(&headers(&[(SITE_HEADER, "true"), (MEMBER_HEADER, "7")])),
            Requester::CustomerSite
        );
        assert_eq!(
            requester(&headers(&[(SITE_HEADER, "true"), (STAFF_HEADER, "kim")])),
            Requester::CustomerSite
        );
        assert!(names_staff(&headers(&[(STAFF_HEADER, "kim")])));
        assert!(!names_staff(&headers(&[
            (SITE_HEADER, "true"),
            (STAFF_HEADER, "kim")
        ])));
    }

    #[test]
    fn the_refusals_name_both_sites_of_the_staff() {
        assert!(STAFF_NOT_NAMED.message.contains("the settlement site"));
        assert!(SERVICE_NOT_NAMED.message.contains("the settlement site"));
        assert!(STAFF_NOT_NAMED.message.contains("the admin console"));
    }

    #[test]
    fn a_staff_reason_needs_a_reason_a_known_code_and_a_named_staff_member_in_that_order() {
        let named = headers(&[(STAFF_HEADER, " operator-kim ")]);
        let refusal = |body: &str, headers: &HeaderMap| {
            staff_reason(fields(body), headers)
                .err()
                .map(|answer| answer.status())
        };

        assert_eq!(
            staff_reason(
                fields(r#"{"reasonCode":"OTHER","reason":" Looked at it ","reference":" T-1 "}"#),
                &named
            )
            .ok(),
            Some(StaffReason {
                code: "OTHER",
                note: "Looked at it".to_owned(),
                reference: Some("T-1".to_owned()),
                staff: "operator-kim".to_owned(),
            })
        );
        assert_eq!(
            refusal(r#"{"reasonCode":"OTHER","reason":"  "}"#, &named),
            Some(StatusCode::BAD_REQUEST)
        );
        assert_eq!(
            refusal(
                &format!(
                    r#"{{"reasonCode":"OTHER","reason":"{}"}}"#,
                    "x".repeat(LONGEST_REASON + 1)
                ),
                &named
            ),
            Some(StatusCode::BAD_REQUEST)
        );
        assert_eq!(
            refusal(r#"{"reasonCode":"BECAUSE","reason":"Looked"}"#, &named),
            Some(StatusCode::BAD_REQUEST)
        );
        assert_eq!(
            refusal(r#"{"reasonCode":"OTHER","reason":"Looked"}"#, &headers(&[])),
            Some(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            refusal(
                r#"{"reasonCode":"OTHER","reason":"Looked"}"#,
                &headers(&[(STAFF_HEADER, "  ")])
            ),
            Some(StatusCode::FORBIDDEN)
        );
    }
}
