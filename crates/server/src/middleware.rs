//! What every request passes on its way in and out: the request ID and the log line, panics, the
//! `Accept` header, and problem documents.

use std::net::IpAddr;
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
use crate::contract::{Contract, Operation};
use crate::request::text_header;
use crate::store::Attribution;
use crate::telemetry::{self, Row, Telemetry};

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

/// What is known of a request before its answer. The extractor adds who sent it, and how many
/// requests the caller has left.
#[derive(Debug)]
pub struct RequestContext {
    pub request_id: Uuid,
    /// From `X-Real-IP`, which the reverse proxy overwrites. `None` without a proxy.
    pub client_address: Option<IpAddr>,
    /// What the client calls its session: a claim, and no reason to trust it.
    pub client_session: Option<String>,
    caller: OnceLock<Attribution>,
    quota: OnceLock<QuotaState>,
}

#[derive(Clone, Copy, Debug)]
struct QuotaState {
    quota: Quota,
    remaining: u32,
}

impl RequestContext {
    fn new(headers: &HeaderMap) -> Self {
        let address = text_header(headers, "X-Real-IP").ok().flatten();
        Self {
            request_id: Uuid::now_v7(),
            client_address: address.and_then(|address| address.parse().ok()),
            client_session: telemetry::client_session(headers),
            caller: OnceLock::new(),
            quota: OnceLock::new(),
        }
    }

    /// The first one stays: a long request that asks again is of the same caller.
    pub fn set_caller(&self, caller: Attribution) {
        let _ = self.caller.set(caller);
    }

    pub fn caller(&self) -> Option<&Attribution> {
        self.caller.get()
    }
}

pub fn context(parts: &Parts) -> &Arc<RequestContext> {
    let context = parts.extensions.get();
    context.expect("every request passes `wrap`")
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
    let _ = context(parts).quota.set(QuotaState { quota, remaining });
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

/// What `wrap` needs beside the request.
#[derive(Clone)]
pub struct Observer {
    pub contract: Arc<Contract>,
    pub telemetry: Telemetry,
}

pub async fn wrap(State(observer): State<Observer>, mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let context = Arc::new(RequestContext::new(request.headers()));
    request.extensions_mut().insert(context.clone());
    let id = context.request_id;
    let route = request.extensions().get::<MatchedPath>();
    let route = route.map(MatchedPath::as_str);
    let operation = route.and_then(|route| observer.contract.find(request.method(), route));
    let row = telemetry::received(&context, &request, route, operation.map(Operation::id));

    // Omit path, query, and body to avoid logging user content. The panic hook in `main` and every
    // other event of the request log inside the span, and so with its ID.
    let span =
        tracing::info_span!("request", request_id = %id, method = row.method, http_route = route);
    let answered = AssertUnwindSafe(next.run(request)).catch_unwind();
    let answered = answered.instrument(span.clone()).await;
    let answered = answered.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    let (mut response, problem) = with_problem(answered, id);
    let id_text = HeaderValue::from_str(&id.to_string()).expect("a UUID is a header value");
    response.headers_mut().insert("X-Request-Id", id_text);
    if let Some(quota) = context.quota.get() {
        quota.write(response.headers_mut());
    }

    let took = started.elapsed();
    let row = telemetry::answered(row, &context, &response, problem.as_ref(), took);
    // Probes come every few seconds, and say nothing while all is well.
    let is_probe = matches!(row.path.as_str(), "/health" | "/ready");
    if !(is_probe && response.status().is_success()) {
        telemetry::log(&span, &row);
    }
    if row.path == "/api" || row.path.starts_with("/api/") {
        observer.telemetry.send(Row::Request(Box::new(row)));
    }
    response
}

/// Format every 4xx and 5xx response (including Axum rejections) as `application/problem+json`.
fn with_problem(mut response: Response, id: Uuid) -> (Response, Option<Problem>) {
    let status = response.status();
    if !status.is_client_error() && !status.is_server_error() {
        return (response, None);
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
    (Response::from_parts(parts, Body::from(body)), Some(problem))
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
        let (telemetry, _queue) = Telemetry::new(1);
        let observer = Observer {
            contract: Arc::new(Contract::new(Value::Null)),
            telemetry,
        };
        let app = Router::new()
            .fallback(fail)
            .layer(middleware::from_fn_with_state(observer, wrap));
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
