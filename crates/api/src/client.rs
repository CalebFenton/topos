use std::time::Duration;

use futures_timer::Delay;
pub use reqwest::Response;
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderValue};
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    Call, ClientSurface, IDEMPOTENCY_KEY, Method, Problem, ProblemType, Request, TIME_ZONE,
    TOPOS_CLIENT_COMMAND, TOPOS_CLIENT_SESSION, TOPOS_CLIENT_SURFACE, TOPOS_SEQ, TOPOS_WORKSPACE,
};

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    server: String,
    token: Option<String>,
    workspace: Option<String>,
    time_zone: Option<String>,
    /// Says what sends the requests, for the server's telemetry.
    sender: HeaderMap,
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

/// Why one try of a request has no result.
#[derive(Debug)]
pub enum TryError {
    /// The server, or a proxy before it, answered with a status that is no success.
    Status {
        /// Of the server, or made of the status when the body is none.
        problem: Box<Problem>,
        /// `Retry-After`
        wait: Option<Duration>,
    },
    /// The answer to a success is not JSON.
    Unreadable(String),
    /// No answer came, or it broke off.
    Lost(String),
}

impl TryError {
    pub const fn wait(&self) -> Option<Duration> {
        match self {
            Self::Status { wait, .. } => *wait,
            Self::Unreadable(_) | Self::Lost(_) => None,
        }
    }

    /// Whether the same request can succeed a little later.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Status { problem, .. } => {
                matches!(problem.status, 408 | 429 | 502 | 503 | 504)
            }
            Self::Unreadable(_) => false,
            Self::Lost(_) => true,
        }
    }

    /// What is left to say when nobody tries again.
    fn end(self, key: Option<String>) -> ClientError {
        let is_transient = self.is_transient();
        let (reason, problem) = match self {
            Self::Status { problem, .. } if !is_transient && problem.status < 500 => {
                return ClientError::Refused(problem);
            }
            Self::Status { problem, .. } => {
                let mut reason = problem.detail.clone();
                if !is_transient && !problem.request_id.is_nil() {
                    reason = format!("{reason} Request {}.", problem.request_id);
                }
                (reason, Some(problem))
            }
            Self::Unreadable(reason) | Self::Lost(reason) => (reason, None),
        };
        ClientError::NoAnswer {
            reason,
            key,
            problem,
        }
    }
}

const TRIES: u32 = 3;

/// Cap automatic Retry-After waits so callers decide whether to keep waiting.
pub(crate) const LONGEST_WAIT: Duration = Duration::from_secs(30);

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
            sender: HeaderMap::new(),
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

    /// Such as `toposctl/1.0.0`. A browser says its own.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn user_agent(self, name: &str) -> Self {
        self.sent_by("User-Agent", name)
    }

    #[must_use]
    pub fn surface(self, surface: ClientSurface) -> Self {
        self.sent_by(TOPOS_CLIENT_SURFACE, surface.as_str())
    }

    /// Such as `issue.claim`, or `tool:topos_claim_issue`.
    #[must_use]
    pub fn command(self, name: &str) -> Self {
        self.sent_by(TOPOS_CLIENT_COMMAND, name)
    }

    /// Such as `pi:ID` of an agent, or `page:ID` of a browser.
    #[must_use]
    pub fn session(self, id: &str) -> Self {
        self.sent_by(TOPOS_CLIENT_SESSION, id)
    }

    /// Leaves out a value that no header can have, because no request may fail for it.
    fn sent_by(mut self, header: &'static str, value: &str) -> Self {
        if let Ok(value) = HeaderValue::from_str(value) {
            self.sender.insert(header, value);
        }
        self
    }

    pub async fn send<T: DeserializeOwned>(&self, call: &Call<T>) -> Result<T, ClientError> {
        self.answer(call).await?.read()
    }

    /// Tries the request a few times and returns the JSON body (`Value::Null` when empty).
    pub async fn answer(&self, call: &Request) -> Result<Answer<Value>, ClientError> {
        let key = match call.method {
            Method::Get => None,
            _ => Some(
                call.key
                    .clone()
                    .unwrap_or_else(|| Uuid::now_v7().to_string()),
            ),
        };
        let mut patience = Patience::default();
        loop {
            match self.once(call, key.as_deref()).await {
                Ok(answer) => return Ok(answer),
                Err(error) => {
                    if let Err(error) = patience.wait_after(error).await {
                        return Err(error.end(key));
                    }
                }
            }
        }
    }

    /// Sends the request one time. The caller decides what to send again, a write with its `key`.
    pub async fn once(&self, call: &Request, key: Option<&str>) -> Result<Answer<Value>, TryError> {
        let response = self.request(call, key, call.file.is_some()).await?;
        let headers = response.headers().clone();
        let body = response.bytes().await.map_err(|e| self.lost(&e))?;
        let value = match body.as_ref() {
            [] => Value::Null,
            body => serde_json::from_slice(body).map_err(|error| {
                TryError::Unreadable(format!(
                    "The answer of {} is no JSON: {error}.",
                    self.server
                ))
            })?,
        };
        Ok(Answer {
            value,
            seq: number(&headers, TOPOS_SEQ),
            replayed: headers.contains_key(crate::IDEMPOTENCY_REPLAYED),
        })
    }

    /// Sends a single unretried request and returns the streaming response before the body arrives.
    pub async fn open(&self, call: &Request) -> Result<Response, ClientError> {
        let response = self.request(call, None, true).await;
        response.map_err(|error| error.end(None))
    }

    /// As `open`, with the tries of `answer` until the body begins.
    pub async fn download(&self, call: &Request) -> Result<Response, ClientError> {
        let mut patience = Patience::default();
        loop {
            match self.request(call, None, true).await {
                Ok(response) => return Ok(response),
                Err(error) => {
                    let waited = patience.wait_after(error).await;
                    waited.map_err(|error| error.end(None))?;
                }
            }
        }
    }

    fn lost(&self, error: &reqwest::Error) -> TryError {
        // The first error names only the URL; the last one says what failed.
        let first: &dyn std::error::Error = error;
        let last = std::iter::successors(Some(first), |error| error.source()).last();
        let last = last.unwrap_or(first);
        TryError::Lost(format!("No answer from {}: {last}.", self.server))
    }

    async fn request(
        &self,
        call: &Request,
        key: Option<&str>,
        is_long: bool,
    ) -> Result<Response, TryError> {
        let method = match call.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let url = format!("{}/api/v1{}", self.server, call.path);
        let request = self.http.request(method, url);
        let mut request = request.headers(self.sender.clone());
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
        let response = request.send().await.map_err(|e| self.lost(&e))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let wait = number(response.headers(), "Retry-After").map(Duration::from_secs);
        let body = response.bytes().await.map_err(|e| self.lost(&e))?;
        let problem = serde_json::from_slice(&body);
        Err(TryError::Status {
            problem: Box::new(problem.unwrap_or_else(|_| self.foreign(status))),
            wait,
        })
    }

    /// What a proxy means that answers in place of Topos. No type of Topos fits it.
    fn foreign(&self, status: StatusCode) -> Problem {
        let detail = format!("{} answered {status}, and not as Topos does.", self.server);
        Problem {
            title: status.canonical_reason().unwrap_or_default().to_owned(),
            status: status.as_u16(),
            ..Problem::new(ProblemType::Unknown, detail)
        }
    }
}

/// How long a command goes on: three tries, and up to `LONGEST_WAIT` for a server that is busy.
#[derive(Default)]
struct Patience {
    tries: u32,
    waited: Duration,
}

impl Patience {
    /// Waits for the time of the next try. Gives `error` back when there is none.
    async fn wait_after(&mut self, error: TryError) -> Result<(), TryError> {
        let is_limited =
            matches!(&error, TryError::Status { problem, .. } if problem.status == 429);
        let delay = if is_limited {
            // Spread concurrent callers across the replenishment window instead of waking in lockstep.
            let millis = u64::try_from(Uuid::now_v7().as_u128() % 500).unwrap_or_default();
            error.wait().unwrap_or(Duration::from_secs(1)) + Duration::from_millis(millis)
        } else {
            self.tries += 1;
            error
                .wait()
                .unwrap_or(Duration::from_millis(200) * self.tries)
        };
        self.waited += delay;
        if !error.is_transient() || self.tries == TRIES || self.waited > LONGEST_WAIT {
            return Err(error);
        }
        Delay::new(delay).await;
        Ok(())
    }
}

fn number<N: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<N> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}
