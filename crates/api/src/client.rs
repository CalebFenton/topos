use std::time::Duration;

pub use reqwest::Response;
use reqwest::header::HeaderMap;
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    Call, IDEMPOTENCY_KEY, Method, Problem, Request, TIME_ZONE, TOPOS_SEQ, TOPOS_WORKSPACE,
};

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    server: String,
    token: Option<String>,
    workspace: Option<String>,
    time_zone: Option<String>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("server", &self.server)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("workspace", &self.workspace)
            .field("time_zone", &self.time_zone)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct Answer<T> {
    pub value: T,
    pub seq: Option<i64>,
    pub replayed: bool,
}

impl Answer<Value> {
    pub fn read<T: DeserializeOwned>(self) -> Result<T, ClientError> {
        serde_json::from_value(self.value).map_err(|error| ClientError::NoAnswer {
            reason: format!("The server's answer is not what this client expects: {error}"),
            key: None,
            problem: None,
        })
    }
}

#[derive(Debug)]
pub enum ClientError {
    /// Non-retryable server rejection.
    Refused(Box<Problem>),
    /// Exhausted retries without a final outcome; retry writes with `key`.
    NoAnswer {
        reason: String,
        key: Option<String>,
        problem: Option<Box<Problem>>,
    },
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(problem) => problem.fmt(f),
            Self::NoAnswer { reason, .. } => f.write_str(reason),
        }
    }
}

impl std::error::Error for ClientError {}

const TRIES: u32 = 3;

/// Cap automatic Retry-After waits so callers decide whether to keep waiting.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// A browser has limits of its own.
#[cfg(target_arch = "wasm32")]
fn http() -> reqwest::Client {
    reqwest::Client::new()
}

/// An address that swallows packets, or a server that hangs, is `NoAnswer` and not a wait without
/// end. The longest answer that a server takes its time for is `GET /changes?wait=30`.
#[cfg(not(target_arch = "wasm32"))]
fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_mins(1))
        .build()
        .expect("the TLS backend starts, as `reqwest::Client::new` expects too")
}

/// For the bytes of a file, and for a stream: 25 MB take longer than a minute on a slow line.
const LONG_TRANSFER: Duration = Duration::from_mins(10);

impl Client {
    pub fn new(server: &str, token: Option<String>) -> Self {
        Self {
            http: http(),
            server: server.trim_end_matches('/').to_owned(),
            token,
            workspace: None,
            time_zone: None,
        }
    }

    #[must_use]
    pub fn workspace(mut self, slug: &str) -> Self {
        self.workspace = Some(slug.to_owned());
        self
    }

    #[must_use]
    pub fn time_zone(mut self, name: Option<String>) -> Self {
        self.time_zone = name;
        self
    }

    pub async fn send<T: DeserializeOwned>(&self, call: &Call<T>) -> Result<T, ClientError> {
        self.answer(call).await?.read()
    }

    /// Sends the request with retries and returns the JSON body (`Value::Null` when empty).
    pub async fn answer(&self, call: &Request) -> Result<Answer<Value>, ClientError> {
        let key = match call.method {
            Method::Get => None,
            _ => Some(
                call.key
                    .clone()
                    .unwrap_or_else(|| Uuid::now_v7().to_string()),
            ),
        };
        let mut tries = 1;
        let mut waited = Duration::ZERO;
        loop {
            let (status, reason, problem, wait) = match self.try_once(call, key.as_deref()).await {
                Ok(Ok(answer)) => return Ok(answer),
                Ok(Err((problem, _))) if !matches!(problem.status, 429 | 500 | 503) => {
                    return Err(ClientError::Refused(Box::new(problem)));
                }
                Ok(Err((problem, wait))) => {
                    let status = problem.status;
                    let mut reason = problem.detail.clone();
                    if status == 500 {
                        // Do not retry 500 immediately; it is likely deterministic.
                        tries = TRIES;
                        reason = format!("{reason} Request {}.", problem.request_id);
                    }
                    (Some(status), reason, Some(Box::new(problem)), wait)
                }
                Err(reason) => (None, reason, None, None),
            };
            let delay = if status == Some(429) {
                // Spread concurrent callers across the replenishment window instead of waking in lockstep.
                let millis = u64::try_from(Uuid::now_v7().as_u128() % 500).unwrap_or_default();
                let jitter = Duration::from_millis(millis);
                wait.unwrap_or(Duration::from_secs(1)) + jitter
            } else {
                wait.unwrap_or(Duration::from_millis(200) * tries)
            };
            let exhausted = if status == Some(429) {
                waited + delay > LONGEST_WAIT
            } else {
                tries == TRIES || wait.is_some_and(|wait| wait > LONGEST_WAIT)
            };
            if exhausted {
                return Err(ClientError::NoAnswer {
                    reason,
                    key,
                    problem,
                });
            }
            waited += delay;
            pause(delay).await;
            if status != Some(429) {
                tries += 1;
            }
        }
    }

    async fn try_once(
        &self,
        call: &Request,
        key: Option<&str>,
    ) -> Result<Result<Answer<Value>, (Problem, Option<Duration>)>, String> {
        let response = match self.request(call, key, call.file.is_some()).await? {
            Ok(response) => response,
            Err(refused) => return Ok(Err(refused)),
        };
        let headers = response.headers().clone();
        let body = response.bytes().await.map_err(|e| self.unreachable(&e))?;
        let value = match body.as_ref() {
            [] => Value::Null,
            body => serde_json::from_slice(body).map_err(|error| error.to_string())?,
        };
        Ok(Ok(Answer {
            value,
            seq: number(&headers, TOPOS_SEQ),
            replayed: headers.contains_key(crate::IDEMPOTENCY_REPLAYED),
        }))
    }

    /// Sends a single unretried request and returns the streaming response before the body arrives.
    pub async fn open(&self, call: &Request) -> Result<Response, ClientError> {
        let no_answer = |reason, problem| ClientError::NoAnswer {
            reason,
            key: None,
            problem,
        };
        match self.request(call, None, true).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err((problem, _))) if matches!(problem.status, 429 | 500 | 503) => {
                Err(no_answer(problem.detail.clone(), Some(Box::new(problem))))
            }
            Ok(Err((problem, _))) => Err(ClientError::Refused(Box::new(problem))),
            Err(reason) => Err(no_answer(reason, None)),
        }
    }

    fn unreachable(&self, error: &reqwest::Error) -> String {
        // The first error names only the URL; the last one says what failed.
        let first: &dyn std::error::Error = error;
        let last = std::iter::successors(Some(first), |error| error.source()).last();
        format!("No answer from {}: {}.", self.server, last.unwrap_or(first))
    }

    async fn request(
        &self,
        call: &Request,
        key: Option<&str>,
        is_long: bool,
    ) -> Result<Result<Response, (Problem, Option<Duration>)>, String> {
        let method = match call.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let url = format!("{}/api/v1{}", self.server, call.path);
        let mut request = self.http.request(method, url);
        // A browser sets no limit to raise.
        if is_long && cfg!(not(target_arch = "wasm32")) {
            request = request.timeout(LONG_TRANSFER);
        }
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if let Some(workspace) = &self.workspace {
            request = request.header(TOPOS_WORKSPACE, workspace);
        }
        if let Some(zone) = &self.time_zone {
            request = request.header(TIME_ZONE, zone);
        }
        if let Some(key) = key {
            request = request.header(IDEMPOTENCY_KEY, key);
        }
        if let Some(body) = &call.body {
            request = request.json(body);
        }
        if let Some(file) = &call.file {
            request = request
                .header("Content-Type", "application/octet-stream")
                .body(file.clone());
        }
        let response = request.send().await.map_err(|e| self.unreachable(&e))?;
        let status = response.status();
        if status.is_success() {
            return Ok(Ok(response));
        }
        let wait = number(response.headers(), "Retry-After").map(Duration::from_secs);
        let body = response.bytes().await.map_err(|e| self.unreachable(&e))?;
        let problem = serde_json::from_slice(&body)
            .map_err(|_| format!("{} answered {status}, and not as Topos does.", self.server))?;
        Ok(Err((problem, wait)))
    }
}

fn number<N: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<N> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

#[cfg(not(target_arch = "wasm32"))]
async fn pause(time: Duration) {
    tokio::time::sleep(time).await;
}

#[cfg(target_arch = "wasm32")]
async fn pause(time: Duration) {
    gloo_timers::future::sleep(time).await;
}
