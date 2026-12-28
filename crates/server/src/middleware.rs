//! What every request passes on its way in and out: the request ID and the log line, panics, the
//! `Accept` header, and problem documents.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{MatchedPath, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::FutureExt as _;
use governor::Quota;
use governor::clock::{Clock as _, DefaultClock};
use governor::middleware::StateInformationMiddleware;
use governor::state::keyed::DefaultKeyedStateStore;
use topos_api::{Problem, ProblemType};
use tracing::Instrument as _;
use uuid::Uuid;

use crate::App;

/// Error response carrying a `Problem` formatted by `wrap`.
#[derive(Clone, Debug)]
pub struct ApiError(pub Problem);

impl From<Problem> for ApiError {
    fn from(problem: Problem) -> Self {
        Self(problem)
    }
}

impl From<crate::store::Error> for ApiError {
    fn from(error: crate::store::Error) -> Self {
        Self(error.into_problem())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.status).expect("a problem has an HTTP status");
        let mut response = status.into_response();
        response.extensions_mut().insert(self);
        response
    }
}

/// The ID of a request, and what its extractor finds out: who sent it, for the log, and how many
/// requests the caller has left.
#[derive(Clone, Debug)]
pub struct RequestContext {
    request_id: Uuid,
    caller: Arc<OnceLock<(Uuid, Uuid)>>,
    quota: Arc<OnceLock<QuotaState>>,
}

#[derive(Clone, Copy, Debug)]
struct QuotaState {
    quota: Quota,
    remaining: u32,
}

impl RequestContext {
    pub fn set_caller(&self, workspace: Uuid, credential: Uuid) {
        let _ = self.caller.set((workspace, credential));
    }
}

pub fn request_id(parts: &Parts) -> Option<Uuid> {
    let context = parts.extensions.get::<RequestContext>();
    context.map(|context| context.request_id)
}

pub type RateLimiter<K> =
    governor::RateLimiter<K, DefaultKeyedStateStore<K>, DefaultClock, StateInformationMiddleware>;

/// Counts one request of `key`, and leaves what it has now for the headers of the response.
pub fn limited<K: std::hash::Hash + Eq + Clone>(
    parts: &Parts,
    limiter: &RateLimiter<K>,
    key: &K,
) -> Result<(), ApiError> {
    let (quota, remaining, wait) = match limiter.check_key(key) {
        Ok(state) => (state.quota(), state.remaining_burst_capacity(), None),
        Err(full) => {
            let wait = full.wait_time_from(DefaultClock::default().now());
            (full.quota(), 0, Some(wait))
        }
    };
    if let Some(context) = parts.extensions.get::<RequestContext>() {
        let _ = context.quota.set(QuotaState { quota, remaining });
    }
    match wait {
        None => Ok(()),
        Some(wait) => {
            let seconds = wait.as_secs() + 1;
            let detail = format!("Too many requests. Wait {seconds} s.");
            Err(ApiError(Problem {
                retry_after: Some(seconds),
                ..Problem::new(ProblemType::RateLimited, detail)
            }))
        }
    }
}

impl QuotaState {
    /// `RateLimit` and `RateLimit-Policy` of draft-ietf-httpapi-ratelimit-headers. The bucket fills
    /// all the time, so its window is the time in which an empty one is full again.
    fn write(self, headers: &mut HeaderMap) {
        let Self { quota, remaining } = self;
        let most = quota.burst_size().get();
        let refill = |requests: u32| {
            let time: Duration = quota.replenish_interval() * requests;
            time.as_millis().div_ceil(1000)
        };
        let policy = format!("\"default\";q={most};w={}", refill(most));
        let now = format!(
            "\"default\";r={remaining};t={}",
            refill(most.saturating_sub(remaining))
        );
        for (name, value) in [("RateLimit-Policy", policy), ("RateLimit", now)] {
            let value = HeaderValue::from_str(&value).expect("numbers are ASCII");
            headers.insert(name, value);
        }
    }
}

/// Refuses a request whose `Accept` header takes nothing that the operation answers with.
pub async fn negotiate(State(app): State<App>, request: Request, next: Next) -> Response {
    let route = request.extensions().get::<MatchedPath>();
    let operation = route.and_then(|route| app.contract.find(request.method(), route.as_str()));
    let accept = request.headers().get_all(header::ACCEPT).iter();
    let accept: Vec<_> = accept.filter_map(|value| value.to_str().ok()).collect();
    match operation.map(|operation| operation.check_accept(&accept.join(","))) {
        Some(Err(problem)) => ApiError(problem).into_response(),
        _ => next.run(request).await,
    }
}

pub async fn wrap(mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let id = Uuid::now_v7();
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let context = RequestContext {
        request_id: id,
        caller: Arc::default(),
        quota: Arc::default(),
    };
    request.extensions_mut().insert(context.clone());

    // Omit path, query, and body to avoid logging user content. The panic hook in `main` and every
    // other event of the request log inside the span, and so with its ID.
    let span = tracing::info_span!("request", request_id = %id, %method, route);
    let answered = AssertUnwindSafe(next.run(request)).catch_unwind();
    let answered = answered.instrument(span.clone()).await;
    let answered = answered.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    let mut response = with_problem(answered, id);
    let id_text = HeaderValue::from_str(&id.to_string()).expect("a UUID is a header value");
    response.headers_mut().insert("X-Request-Id", id_text);
    if let Some(quota) = context.quota.get() {
        quota.write(response.headers_mut());
    }

    let (workspace, credential) = context.caller.get().copied().unzip();
    tracing::info!(
        parent: &span,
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
    let mut problem = match response.extensions_mut().remove::<ApiError>() {
        Some(ApiError(problem)) => problem,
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
    if parts.status == StatusCode::UNAUTHORIZED {
        let bearer = HeaderValue::from_static("Bearer");
        parts.headers.insert(header::WWW_AUTHENTICATE, bearer);
    }
    if let Some(seconds) = problem.retry_after {
        parts.headers.insert(header::RETRY_AFTER, seconds.into());
    }
    let body = serde_json::to_vec(&problem).expect("a problem serializes to JSON");
    Response::from_parts(parts, Body::from(body))
}

fn of_status(status: StatusCode) -> Problem {
    match status {
        StatusCode::NOT_FOUND => {
            let detail = "No such path. /api/v1/openapi.json lists the operations.";
            Problem::new(ProblemType::NotFound, detail)
        }
        StatusCode::METHOD_NOT_ALLOWED => Problem::new(
            ProblemType::MethodNotAllowed,
            "The `Allow` header lists the methods of this path.",
        ),
        StatusCode::RANGE_NOT_SATISFIABLE => Problem::new(
            ProblemType::RangeNotSatisfiable,
            "The file has no such part. `Content-Range` has its size.",
        ),
        status if status.is_client_error() => {
            Problem::new(ProblemType::MalformedRequest, "The request cannot be read.")
        }
        _ => Problem::new(
            ProblemType::Internal,
            "A fault in Topos. `requestId` names it in the server's log.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::Mutex;

    use axum::http::Request;
    use axum::{Router, middleware};
    use serde_json::Value;
    use tower::ServiceExt as _;
    use tracing_subscriber::fmt::MakeWriter;

    use super::*;

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Log {
        type Writer = Self;

        fn make_writer(&'a self) -> Self {
            self.clone()
        }
    }

    #[tokio::test]
    async fn a_panic_is_one_500_and_every_line_of_the_log_has_its_request_id() {
        async fn fail() {
            tracing::error!("a statement failed");
            panic!("a fault in a handler");
        }
        let log = Log::default();
        let subscriber = tracing_subscriber::fmt().json().with_writer(log.clone());
        let _guard = tracing::subscriber::set_default(subscriber.finish());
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
            assert_eq!(problem.r#type, ProblemType::Internal);
            assert_eq!(problem.request_id.to_string(), id);
            let lines = String::from_utf8(std::mem::take(&mut *log.0.lock().unwrap())).unwrap();
            let lines: Vec<Value> = lines
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(lines.len(), 2);
            for line in lines {
                assert_eq!(line["span"]["request_id"], id, "{line}");
            }
        }
    }
}
