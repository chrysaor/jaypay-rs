use axum::{body::to_bytes, extract::Request, http::StatusCode};
use jaypay_common::{body, service_identity::DirectPeer};
use uuid::Uuid;

pub(super) fn positive(value: &str) -> Option<i64> {
    let number = value.parse::<i64>().ok()?;
    (number > 0 && number.to_string() == value).then_some(number)
}

pub(super) async fn read<T: serde::de::DeserializeOwned>(
    request: Request,
    caller: &str,
) -> Result<T, StatusCode> {
    read_up_to(request, caller, 4096).await
}

pub(super) async fn read_up_to<T: serde::de::DeserializeOwned>(
    request: Request,
    caller: &str,
    most_bytes: usize,
) -> Result<T, StatusCode> {
    called_by(&request, caller)?;
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, most_bytes)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    body::read(&parts.headers, &bytes).map_err(|_| StatusCode::BAD_REQUEST)
}

pub(super) fn called_by(request: &Request, caller: &str) -> Result<(), StatusCode> {
    request
        .extensions()
        .get::<DirectPeer>()
        .is_some_and(|peer| peer.matches("money-service", caller))
        .then_some(())
        .ok_or(StatusCode::FORBIDDEN)
}

pub(super) fn canonical_uuid(value: &str) -> Result<Uuid, StatusCode> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == value)
        .ok_or(StatusCode::BAD_REQUEST)
}

pub(super) fn named_call(value: &str) -> Result<(), StatusCode> {
    let call = canonical_uuid(value)?;
    (call.get_version_num() == 4 && call.get_variant() == uuid::Variant::RFC4122)
        .then_some(())
        .ok_or(StatusCode::BAD_REQUEST)
}
