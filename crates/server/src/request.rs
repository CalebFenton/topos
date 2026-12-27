//! Request extractors (`Read`, `Write`, `Upload`) that authenticate, rate-limit,
//! validate against OpenAPI, and scope store transactions.

mod upload;

use std::path::PathBuf;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, MatchedPath, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use governor::clock::{Clock as _, DefaultClock};
use jiff::tz::TimeZone;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use topos_api::{
    Code, FileId, IDEMPOTENCY_KEY, IDEMPOTENCY_REPLAYED, Problem, TIME_ZONE, TOPOS_SEQ,
    TOPOS_WORKSPACE,
};
use topos_store::{Bell, Caller, Error, Retry, Tx, WriteTx};
use uuid::Uuid;

use crate::App;
use crate::contract::{Fields, Query, decode_query};
use crate::outer::{Refusal, Sender};
use crate::session;

pub use self::upload::Upload;

pub type Answer = Result<Reply, Refusal>;

#[derive(Debug, Deserialize)]
pub struct Nothing {}

pub struct Read<Q> {
    pub input: Q,
    request: Checked,
    leave_out: &'static [&'static str],
}

/// Write extractor; `B` is the JSON body, or query parameters when the operation takes no body.
pub struct Write<B> {
    pub input: B,
    /// The operation's own query parameters beside a body; `null` when they are the `input`.
    query: Value,
    request: Checked,
    success: u16,
    retry: Option<Retry>,
    dry_run: bool,
    leave_out: &'static [&'static str],
}

struct Checked {
    app: App,
    caller: Caller,
    fields: Fields,
    headers: HeaderMap,
}

impl<Q> Read<Q> {
    pub fn leaving_out(self, fields: &'static [&'static str]) -> Self {
        Self {
            leave_out: fields,
            ..self
        }
    }

    pub async fn run<T: Serialize>(
        self,
        work: impl AsyncFnOnce(&mut Tx, &Q) -> Result<T, Error>,
    ) -> Answer {
        Ok(self.value(work).await?.1)
    }

    pub async fn value<T: Serialize>(
        &self,
        work: impl AsyncFnOnce(&mut Tx, &Q) -> Result<T, Error>,
    ) -> Result<(T, Reply), Refusal> {
        let Checked { app, caller, .. } = &self.request;
        let read = app
            .store
            .read(caller, async |tx| work(tx, &self.input).await);
        let (value, seq) = in_time(app.store.time_to_answer(), read).await?;
        let fields = &self.request.fields;
        let body = if fields.chosen() || !self.leave_out.is_empty() {
            let whole = serde_json::to_value(&value);
            whole.map(|whole| fields.pick(whole, self.leave_out).to_string().into_bytes())
        } else {
            serde_json::to_vec(&value)
        };
        let reply = Reply {
            status: 200,
            body: body.expect("an API object serializes to JSON"),
            seq: Some(seq),
            replayed: false,
            cookie: None,
        };
        Ok((value, reply))
    }

    /// Run a read transaction without `time_to_answer` timeout, for streaming responses.
    pub async fn at_leisure<T>(
        &self,
        work: impl AsyncFnOnce(&mut Tx) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let Checked { app, caller, .. } = &self.request;
        Ok(app.store.read(caller, work).await?.0)
    }

    /// Re-authenticate the caller for long-lived requests that may outlive the credential.
    pub async fn renew(&mut self) -> Result<(), Refusal> {
        let Checked {
            app,
            caller,
            headers,
            ..
        } = &mut self.request;
        *caller = look_up(&Method::GET, headers, app).await?;
        Ok(())
    }

    pub fn place(&self, file: FileId) -> PathBuf {
        let Checked { app, caller, .. } = &self.request;
        app.disk.place(caller.workspace(), file)
    }

    pub fn bell(&self) -> Bell {
        let Checked { app, caller, .. } = &self.request;
        app.store.wakes().bell(caller.workspace())
    }

    pub async fn stopping(&self) {
        self.request.app.stopping.cancelled().await;
    }

    pub fn time_zone(&self) -> Result<TimeZone, Problem> {
        let Some(name) = text_header(&self.request.headers, TIME_ZONE)? else {
            return Ok(TimeZone::UTC);
        };
        TimeZone::get(name).map_err(|_| {
            let detail =
                format!("{TIME_ZONE}: no zone \"{name}\". Send one such as Europe/Berlin.");
            Problem::new(Code::MalformedRequest, detail)
        })
    }
}

impl<B> Write<B> {
    pub fn leaving_out(self, fields: &'static [&'static str]) -> Self {
        Self {
            leave_out: fields,
            ..self
        }
    }

    pub async fn run<T: Serialize>(
        self,
        work: impl AsyncFnOnce(&mut WriteTx, B) -> Result<T, Error>,
    ) -> Answer {
        let (body, shape) = self.commit(work).await?;
        Ok(shape.reply(body))
    }

    pub fn app(&self) -> &App {
        &self.request.app
    }

    pub fn query<Q: DeserializeOwned>(&self) -> Result<Q, Problem> {
        decode_query(self.query.clone())
    }

    /// Commit `work` and return raw response bytes with `Shape` for post-commit work before `Shape::reply`.
    pub async fn commit<T: Serialize>(
        self,
        work: impl AsyncFnOnce(&mut WriteTx, B) -> Result<T, Error>,
    ) -> Result<(Vec<u8>, Shape), Refusal> {
        let Self {
            input,
            query: _,
            request,
            success,
            retry,
            dry_run,
            leave_out,
        } = self;
        let store = &request.app.store;
        let write = store.transact(&request.caller, retry, dry_run, success, async |tx| {
            work(tx, input).await
        });
        let answer = in_time(store.time_to_answer(), write).await?;
        let shape = Shape {
            fields: request.fields,
            leave_out,
            status: answer.status,
            seq: answer.seq,
            replayed: answer.replayed,
        };
        Ok((answer.body, shape))
    }
}

pub struct Shape {
    fields: Fields,
    leave_out: &'static [&'static str],
    status: u16,
    seq: i64,
    replayed: bool,
}

impl Shape {
    pub fn reply(self, body: Vec<u8>) -> Reply {
        // Stored idempotency bodies are unfiltered because retries may request different `fields`.
        let body = match serde_json::from_slice(&body) {
            Ok(whole) if self.fields.chosen() || !self.leave_out.is_empty() => {
                let picked = self.fields.pick(whole, self.leave_out);
                picked.to_string().into_bytes()
            }
            _ => body,
        };
        Reply {
            status: self.status,
            body,
            seq: Some(self.seq),
            replayed: self.replayed,
            cookie: None,
        }
    }
}

pub async fn in_time<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Refusal> {
    match tokio::time::timeout(limit, work).await {
        Ok(done) => Ok(done?),
        Err(_) => Err(Refusal(Problem::new(
            Code::Unavailable,
            "Topos did not finish in time. A write may be saved: send it again with the same \
             Idempotency-Key.",
        ))),
    }
}

#[derive(Debug)]
pub struct Reply {
    status: u16,
    body: Vec<u8>,
    /// Present on workspace responses; `None` outside a workspace.
    seq: Option<i64>,
    replayed: bool,
    cookie: Option<HeaderValue>,
}

impl Reply {
    pub fn outside(status: u16, value: &impl Serialize) -> Self {
        let body = serde_json::to_vec(value).expect("an API object serializes to JSON");
        Self {
            status,
            body: if body == b"null" { Vec::new() } else { body },
            seq: None,
            replayed: false,
            cookie: None,
        }
    }

    pub fn with_cookie(self, cookie: HeaderValue) -> Self {
        Self {
            cookie: Some(cookie),
            ..self
        }
    }

    pub fn seq(&self) -> Option<i64> {
        self.seq
    }

    pub fn into_body(self) -> Vec<u8> {
        self.body
    }
}

impl From<topos_store::Answer> for Reply {
    fn from(answer: topos_store::Answer) -> Self {
        Self {
            status: answer.status,
            body: answer.body,
            seq: Some(answer.seq),
            replayed: answer.replayed,
            cookie: None,
        }
    }
}

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).expect("the document has HTTP statuses");
        let mut response = if self.body.is_empty() {
            status.into_response()
        } else {
            let json = [(header::CONTENT_TYPE, "application/json")];
            (status, json, self.body).into_response()
        };
        let headers = response.headers_mut();
        if let Some(seq) = self.seq {
            headers.insert(TOPOS_SEQ, seq.into());
        }
        if let Some(cookie) = self.cookie {
            headers.insert(header::SET_COOKIE, cookie);
        }
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if self.replayed {
            headers.insert(IDEMPOTENCY_REPLAYED, HeaderValue::from_static("true"));
        }
        response
    }
}

impl<Q: DeserializeOwned> FromRequest<App> for Read<Q> {
    type Rejection = Refusal;

    async fn from_request(request: Request, app: &App) -> Result<Self, Refusal> {
        let (parts, _) = request.into_parts();
        let caller = authenticate(&parts, app).await?;
        let operation = app.contract.operation(&parts.method, matched(&parts));
        let Query { input, fields, .. } = operation.query(parts.uri.query().unwrap_or_default())?;
        Ok(Self {
            input: decode_query(input)?,
            request: Checked {
                app: app.clone(),
                caller,
                fields,
                headers: parts.headers,
            },
            leave_out: &[],
        })
    }
}

impl<B: DeserializeOwned> FromRequest<App> for Write<B> {
    type Rejection = Refusal;

    async fn from_request(request: Request, app: &App) -> Result<Self, Refusal> {
        let (parts, body) = request.into_parts();
        let caller = authenticate(&parts, app).await?;
        let Input {
            value,
            query,
            fields,
            success,
            retry,
            dry_run,
        } = input(&parts, body, app).await?;
        Ok(Self {
            input: value,
            query,
            success,
            request: Checked {
                app: app.clone(),
                caller,
                fields,
                headers: parts.headers,
            },
            retry,
            dry_run,
            leave_out: &[],
        })
    }
}

pub struct Input<B> {
    pub value: B,
    query: Value,
    fields: Fields,
    pub success: u16,
    retry: Option<Retry>,
    dry_run: bool,
}

pub async fn input<B: DeserializeOwned>(
    parts: &Parts,
    body: Body,
    app: &App,
) -> Result<Input<B>, Refusal> {
    let body = read_body(parts, body, app).await?;
    let operation = app.contract.operation(&parts.method, matched(parts));
    let Query {
        input: query,
        fields,
        dry_run,
    } = operation.query(parts.uri.query().unwrap_or_default())?;
    // A dry run neither answers from an earlier write nor stands in for a later one.
    let retry = if operation.replays() && !dry_run {
        retry(parts, &query, &body)?
    } else {
        None
    };
    let (value, query) = if operation.takes_body() {
        check_media_type(&parts.headers, "application/json")?;
        (operation.decode_body(&body)?, query)
    } else if body.is_empty() {
        (decode_query(query)?, Value::Null)
    } else {
        let detail = "This operation takes no body.";
        return Err(Problem::new(Code::MalformedRequest, detail).into());
    };
    Ok(Input {
        value,
        query,
        fields,
        success: operation.success(),
        retry,
        dry_run,
    })
}

pub async fn read_body(parts: &Parts, body: Body, app: &App) -> Result<Bytes, Problem> {
    let body = Bytes::from_request(Request::from_parts(parts.clone(), body), app).await;
    body.map_err(|rejection| unreadable(rejection.into_response().status()))
}

fn matched(parts: &Parts) -> &str {
    let path = parts.extensions.get::<MatchedPath>();
    path.expect("an extractor runs behind a route").as_str()
}

fn unreadable(status: StatusCode) -> Problem {
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        let detail = "A body is at most 2 MiB. Split a batch.";
        return Problem::new(Code::TooLarge, detail);
    }
    Problem::new(Code::MalformedRequest, "The body did not arrive whole.")
}

fn check_media_type(headers: &HeaderMap, wanted: &str) -> Result<(), Problem> {
    let given = headers.get(header::CONTENT_TYPE).map(HeaderValue::as_bytes);
    let essence = given
        .and_then(|given| given.split(|b| *b == b';').next())
        .map(<[u8]>::trim_ascii);
    if essence.is_some_and(|essence| essence.eq_ignore_ascii_case(wanted.as_bytes())) {
        return Ok(());
    }
    let detail = format!("Send the body with `Content-Type: {wanted}`.");
    Err(Problem::new(Code::UnsupportedMediaType, detail))
}

fn token(headers: &HeaderMap) -> Result<Option<&str>, Problem> {
    let Some(value) = text_header(headers, header::AUTHORIZATION.as_str())? else {
        return Ok(None);
    };
    let bearer = value
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"));
    match bearer {
        Some((_, secret)) => Ok(Some(secret.trim())),
        None => Err(no_credential()),
    }
}

fn no_credential() -> Problem {
    let detail = "Send a token as `Authorization: Bearer topos_…`. With the CLI, run \
                  `toposctl auth login` or set TOPOS_TOKEN.";
    Problem::new(Code::Unauthenticated, detail)
}

async fn look_up(method: &Method, headers: &HeaderMap, app: &App) -> Result<Caller, Refusal> {
    let workspace = text_header(headers, TOPOS_WORKSPACE)?;
    if let Some(token) = token(headers)? {
        let caller = app.store.token_holder(token).await?;
        if let Some(workspace) = workspace
            && !workspace.eq_ignore_ascii_case(caller.workspace_slug())
        {
            let detail = format!("This token belongs to another workspace than \"{workspace}\".");
            return Err(Problem::new(Code::Forbidden, detail).into());
        }
        return Ok(caller);
    }
    let secret = session::secret(method, headers)?.ok_or_else(no_credential)?;
    let workspace = workspace.ok_or_else(|| {
        let detail = format!("A session is not of one workspace: name it in `{TOPOS_WORKSPACE}`.");
        Problem::new(Code::MalformedRequest, detail)
    })?;
    Ok(app.store.session_in(secret, workspace).await?)
}

async fn authenticate(parts: &Parts, app: &App) -> Result<Caller, Refusal> {
    let caller = look_up(&parts.method, &parts.headers, app).await?;
    if let Some(sender) = parts.extensions.get::<Sender>() {
        sender.set(caller.workspace().0, caller.credential());
    }
    limited(app, caller.credential())?;
    Ok(caller)
}

pub fn limited(app: &App, credential: Uuid) -> Result<(), Refusal> {
    let counted = app.limiter.check_key(&credential);
    counted.map_err(|full| too_many(full.wait_time_from(DefaultClock::default().now())))
}

pub fn too_many(wait: Duration) -> Refusal {
    let seconds = wait.as_secs() + 1;
    let detail = format!("Too many requests. Wait {seconds} s.");
    Refusal(Problem::new(Code::RateLimited, detail).with("retry_after", seconds))
}

/// Build an idempotency record; omits `fields` because it only shapes the response.
fn retry(parts: &Parts, query: &Value, body: &[u8]) -> Result<Option<Retry>, Problem> {
    let Some(key) = text_header(&parts.headers, IDEMPOTENCY_KEY)? else {
        return Ok(None);
    };
    let key = key
        .strip_prefix('"')
        .and_then(|key| key.strip_suffix('"'))
        .unwrap_or(key);
    if key.is_empty() || key.len() > 255 {
        let detail = format!("{IDEMPOTENCY_KEY} is 1 to 255 characters.");
        return Err(Problem::new(Code::MalformedRequest, detail));
    }
    let method: &Method = &parts.method;
    let head = format!("{method} {}\n{query}\n", parts.uri.path());
    Ok(Some(Retry {
        key: key.to_owned(),
        request: Sha256::new()
            .chain_update(head)
            .chain_update(body)
            .finalize()
            .into(),
    }))
}

pub fn text_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, Problem> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if let (Ok(value), None) = (value.to_str(), values.next()) {
        return Ok(Some(value.trim()));
    }
    let detail = format!("Send `{name}` once, in ASCII.");
    Err(Problem::new(Code::MalformedRequest, detail))
}
