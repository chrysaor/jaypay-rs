use axum::{
    Json,
    extract::{FromRequest, Request, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Serialize, de::DeserializeOwned};
use tracing_subscriber::fmt::{
    format::Writer,
    time::{FormatTime, SystemTime},
};

#[derive(Debug, Serialize)]
pub struct Refusal {
    pub error: &'static str,
    pub message: &'static str,
}

impl Refusal {
    pub fn answer(self, status: StatusCode) -> Response {
        (status, Json(self)).into_response()
    }
}

#[derive(Serialize)]
struct DefaultError<'a> {
    timestamp: String,
    status: u16,
    error: &'a str,
    path: &'a str,
}

pub fn default_error(status: StatusCode, path: &str) -> Response {
    let mut timestamp = String::new();
    SystemTime
        .format_time(&mut Writer::new(&mut timestamp))
        .expect("writing to a String does not fail");
    let body = DefaultError {
        timestamp,
        status: status.as_u16(),
        error: status.canonical_reason().unwrap_or_default(),
        path,
    };
    (status, Json(body)).into_response()
}

pub struct JsonBody<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for JsonBody<T> {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let path = request.uri().path().to_owned();
        match Json::<T>::from_request(request, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(JsonRejection::MissingJsonContentType(_)) => {
                Err(default_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, &path))
            }
            Err(_) => Err(default_error(StatusCode::BAD_REQUEST, &path)),
        }
    }
}
