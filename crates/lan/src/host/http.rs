//! Common request decoding, timeout and response policy.
use std::time::Duration;

use axum::extract::{rejection::JsonRejection, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::{routes, LanError};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) async fn limit_request(request: Request, next: Next) -> Response {
    let timeout = if request.uri().path() == routes::HANDOFF {
        crate::HANDOFF_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    };
    let mut response = match tokio::time::timeout(timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_) => Failure(LanError::Unavailable).into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(super) fn json_body<T>(request: Result<Json<T>, JsonRejection>) -> Result<T, LanError> {
    request
        .map(|Json(body)| body)
        .map_err(|_| LanError::InvalidInput("The request body is invalid.".into()))
}

pub(super) struct Failure(LanError);

impl<E: Into<LanError>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let error = self.0.api_error();
        let status = match error.code.as_str() {
            "invalid_request" => StatusCode::BAD_REQUEST,
            "unauthorized" => StatusCode::UNAUTHORIZED,
            "forbidden" => StatusCode::FORBIDDEN,
            "not_found" => StatusCode::NOT_FOUND,
            "conflict" => StatusCode::CONFLICT,
            "copy_mismatch" => StatusCode::CONFLICT,
            "insufficient_space" => StatusCode::INSUFFICIENT_STORAGE,
            "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let mut response = (status, Json(error)).into_response();
        if status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}
