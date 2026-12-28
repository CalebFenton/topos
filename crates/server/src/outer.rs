use std::panic::AssertUnwindSafe;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::FutureExt as _;
use serde_json::Value;
use topos_api::{Code, Problem};
use uuid::Uuid;

/// Error response carrying a `Problem` formatted by `wrap`.
#[derive(Debug)]
pub struct Refusal(pub Problem);

impl From<Problem> for Refusal {
    fn from(problem: Problem) -> Self {
        Self(problem)
    }
}

impl From<crate::store::Error> for Refusal {
    fn from(error: crate::store::Error) -> Self {
        Self(error.into_problem())
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.status).expect("a problem has an HTTP status");
        let mut response = status.into_response();
        response.extensions_mut().insert(self);
        response
    }
}

impl Clone for Refusal {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// The ID of a request, and who sent it: workspace and credential IDs that the auth extractors
/// set for access logging.
#[derive(Clone, Debug)]
pub struct Sender {
    request_id: Uuid,
    known: Arc<OnceLock<(Uuid, Uuid)>>,
}

impl Sender {
    pub fn set(&self, workspace: Uuid, credential: Uuid) {
        let _ = self.known.set((workspace, credential));
    }
}

pub fn request_id(parts: &Parts) -> Option<Uuid> {
    let sender = parts.extensions.get::<Sender>();
    sender.map(|sender| sender.request_id)
}

pub async fn wrap(mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let id = Uuid::now_v7();
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let sender = Sender {
        request_id: id,
        known: Arc::default(),
    };
    request.extensions_mut().insert(sender.clone());

    let answered = AssertUnwindSafe(next.run(request)).catch_unwind().await;
    // The panic hook in `main` already logged the panic.
    let answered = answered.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    let mut response = with_problem(answered, id);
    let id_text = HeaderValue::from_str(&id.to_string()).expect("a UUID is a header value");
    response.headers_mut().insert("X-Request-Id", id_text);

    let (workspace, credential) = sender.known.get().copied().unzip();
    // Omit path, query, and body to avoid logging user content.
    tracing::info!(
        request_id = %id,
        %method,
        route,
        status = response.status().as_u16(),
        ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        workspace = workspace.map(tracing::field::display),
        credential = credential.map(tracing::field::display),
        "request"
    );
    response
}

/// Format every 4xx and 5xx response (including Axum rejections) as `application/problem+json`.
fn with_problem(mut response: Response, id: Uuid) -> Response {
    let status = response.status();
    if !status.is_client_error() && !status.is_server_error() {
        return response;
    }
    let mut problem = match response.extensions_mut().remove::<Refusal>() {
        Some(Refusal(problem)) => problem,
        None => of_status(status),
    };
    problem.request_id = id;
    let (mut parts, _) = response.into_parts();
    parts.status = StatusCode::from_u16(problem.status).expect("a problem has an HTTP status");
    let json = HeaderValue::from_static("application/problem+json");
    parts.headers.insert(header::CONTENT_TYPE, json);
    parts
        .headers
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    parts.headers.remove(header::CONTENT_LENGTH);
    if let Some(seconds) = problem.more.get("retry_after").and_then(Value::as_u64) {
        parts.headers.insert(header::RETRY_AFTER, seconds.into());
    }
    let body = serde_json::to_vec(&problem).expect("a problem serializes to JSON");
    Response::from_parts(parts, Body::from(body))
}

fn of_status(status: StatusCode) -> Problem {
    match status {
        StatusCode::NOT_FOUND => {
            let detail = "No such path. /api/v1/openapi.json lists the operations.";
            Problem::new(Code::NotFound, detail)
        }
        StatusCode::METHOD_NOT_ALLOWED => Problem::new(
            Code::MethodNotAllowed,
            "The `Allow` header lists the methods of this path.",
        ),
        status if status.is_client_error() => {
            Problem::new(Code::MalformedRequest, "The request cannot be read.")
        }
        _ => Problem::new(
            Code::Internal,
            "A fault in Topos. `request_id` names it in the server's log.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::Request;
    use axum::{Router, middleware};
    use tower::ServiceExt as _;

    use super::*;

    #[tokio::test]
    async fn a_panic_is_one_500_and_the_server_goes_on() {
        async fn fail() {
            panic!("a fault in a handler");
        }
        let app = Router::new()
            .fallback(fail)
            .layer(middleware::from_fn(wrap));
        for _ in 0..2 {
            let request = Request::get("/").body(Body::empty()).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), 500);
            let id = response.headers()["X-Request-Id"]
                .to_str()
                .unwrap()
                .to_owned();
            let body = axum::body::to_bytes(response.into_body(), 10_000)
                .await
                .unwrap();
            let problem: Problem = serde_json::from_slice(&body).unwrap();
            assert_eq!(problem.code, Code::Internal);
            assert_eq!(problem.request_id.to_string(), id);
        }
    }
}
