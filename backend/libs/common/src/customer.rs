use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};

use crate::error::Refusal;

pub const SITE_HEADER: &str = "x-jaypay-customer-site";
pub const MEMBER_HEADER: &str = "x-jaypay-member-id";

#[derive(Debug, PartialEq, Eq)]
pub struct NotYourMembership;

impl IntoResponse for NotYourMembership {
    fn into_response(self) -> Response {
        Refusal {
            error: "NOT_YOUR_MEMBERSHIP",
            message: "You are signed in as another member.",
        }
        .answer(StatusCode::FORBIDDEN)
    }
}

pub fn may_act_for(
    headers: &HeaderMap,
    membership_id: Option<&str>,
) -> Result<(), NotYourMembership> {
    if !headers.contains_key(SITE_HEADER) {
        return Ok(());
    }
    let mut signed_in = headers.get_all(MEMBER_HEADER).iter();
    match (signed_in.next(), signed_in.next(), membership_id) {
        (Some(member), None, Some(named)) if member.as_bytes() == named.as_bytes() => Ok(()),
        _ => Err(NotYourMembership),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(*name, HeaderValue::from_static(value));
        }
        headers
    }

    #[test]
    fn a_request_that_does_not_come_from_the_customer_site_may_name_any_member() {
        assert_eq!(may_act_for(&headers(&[]), Some("7")), Ok(()));
        assert_eq!(
            may_act_for(&headers(&[(MEMBER_HEADER, "8")]), Some("7")),
            Ok(())
        );
        assert_eq!(may_act_for(&headers(&[]), None), Ok(()));
    }

    #[test]
    fn the_customer_site_acts_only_for_the_member_who_is_signed_in() {
        let site = (SITE_HEADER, "true");

        assert_eq!(
            may_act_for(&headers(&[site, (MEMBER_HEADER, "7")]), Some("7")),
            Ok(())
        );
        assert_eq!(
            may_act_for(&headers(&[site, (MEMBER_HEADER, "8")]), Some("7")),
            Err(NotYourMembership)
        );
        assert_eq!(
            may_act_for(&headers(&[site]), Some("7")),
            Err(NotYourMembership)
        );
        assert_eq!(
            may_act_for(&headers(&[site, (MEMBER_HEADER, "7")]), None),
            Err(NotYourMembership)
        );
        assert_eq!(
            may_act_for(
                &headers(&[site, (MEMBER_HEADER, "7"), (MEMBER_HEADER, "7")]),
                Some("7")
            ),
            Err(NotYourMembership)
        );
    }
}
