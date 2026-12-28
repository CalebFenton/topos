//! Request extractors (`Read`, `Write`, `Upload`) that authenticate, rate-limit,
//! validate against OpenAPI, and scope store transactions.

mod upload;

use std::path::PathBuf;
use std::time::Duration;

use crate::store::{Caller, ChangeSubscription, Error, Retry, Tx, WriteTx};
use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, MatchedPath, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use jiff::tz::TimeZone;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use topos_api::{
    FileId, IDEMPOTENCY_KEY, IDEMPOTENCY_REPLAYED, Problem, ProblemType, TIME_ZONE, TOPOS_SEQ,
    TOPOS_WORKSPACE,
};
use uuid::Uuid;

use crate::App;
use crate::contract::{Fields, Operation, Query, decode_query};
use crate::document::Location;
use crate::middleware::{ApiError, context, limited};
use crate::session;

pub use self::upload::Upload;

pub type HandlerResult = Result<ApiResponse, ApiError>;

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
    /// Path of the collection that gets the new object.
    location: Option<String>,
    retry: Option<Retry>,
    dry_run: bool,
    leave_out: &'static [&'static str],
}

struct Checked {
    app: App,
    caller: Caller,
    fields: Fields,
    /// Without the body. In a box, because every write holds it until its answer.
    parts: Box<Parts>,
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
    ) -> HandlerResult {
        Ok(self.value(work).await?.1)
    }

    pub async fn value<T: Serialize>(
        &self,
        work: impl AsyncFnOnce(&mut Tx, &Q) -> Result<T, Error>,
    ) -> Result<(T, ApiResponse), ApiError> {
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
        let reply = ApiResponse {
            status: 200,
            body: body.expect("an API object serializes to JSON"),
            seq: Some(seq),
            ..ApiResponse::default()
        };
        Ok((value, reply))
    }

    /// Re-authenticate the caller for long-lived requests that may outlive the credential.
    pub async fn renew(&mut self) -> Result<(), ApiError> {
        let Checked {
            app, caller, parts, ..
        } = &mut self.request;
        *caller = look_up(parts, app).await?;
        Ok(())
    }

    pub fn place(&self, file: FileId) -> PathBuf {
        let Checked { app, caller, .. } = &self.request;
        app.disk.place(caller.workspace(), file)
    }

    pub fn subscribe(&self) -> ChangeSubscription {
        let Checked { app, caller, .. } = &self.request;
        app.store.notifier().subscribe(caller.workspace())
    }

    pub async fn stopping(&self) {
        self.request.app.stopping.cancelled().await;
    }

    pub fn time_zone(&self) -> Result<TimeZone, Problem> {
        let Some(name) = text_header(&self.request.parts.headers, TIME_ZONE)? else {
            return Ok(TimeZone::UTC);
        };
        TimeZone::get(name).map_err(|_| {
            let detail =
                format!("{TIME_ZONE}: no zone \"{name}\". Send one such as Europe/Berlin.");
            Problem::new(ProblemType::MalformedRequest, detail)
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
    ) -> HandlerResult {
        let (body, shape) = self.commit(work).await?;
        Ok(shape.reply(body))
    }

    pub fn app(&self) -> &App {
        &self.request.app
    }

    pub fn caller(&self) -> &Caller {
        &self.request.caller
    }

    pub fn query<Q: DeserializeOwned>(&self) -> Result<Q, Problem> {
        decode_query(self.query.clone())
    }

    /// Commit `work` and return raw response bytes with `Shape` for post-commit work before `Shape::reply`.
    pub async fn commit<T: Serialize>(
        self,
        work: impl AsyncFnOnce(&mut WriteTx, B) -> Result<T, Error>,
    ) -> Result<(Vec<u8>, Shape), ApiError> {
        let Self {
            input,
            query: _,
            request,
            success,
            location,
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
            // A dry run leaves nothing to look at.
            location: location.filter(|_| !dry_run),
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
    location: Option<String>,
    status: u16,
    seq: i64,
    replayed: bool,
}

impl Shape {
    pub fn reply(self, body: Vec<u8>) -> ApiResponse {
        let location = self.location.map(|collection| created(&collection, &body));
        // Stored idempotency bodies are unfiltered because retries may request different `fields`.
        let body = match serde_json::from_slice(&body) {
            Ok(whole) if self.fields.chosen() || !self.leave_out.is_empty() => {
                let picked = self.fields.pick(whole, self.leave_out);
                picked.to_string().into_bytes()
            }
            _ => body,
        };
        ApiResponse {
            status: self.status,
            body,
            seq: Some(self.seq),
            replayed: self.replayed,
            location,
            cookie: None,
        }
    }
}

pub async fn in_time<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, ApiError> {
    match tokio::time::timeout(limit, work).await {
        Ok(done) => Ok(done?),
        Err(_) => Err(ApiError(Problem::new(
            ProblemType::Unavailable,
            "Topos did not finish in time. A write may be saved: send it again with the same \
             Idempotency-Key.",
        ))),
    }
}

#[derive(Debug, Default)]
pub struct ApiResponse {
    status: u16,
    body: Vec<u8>,
    /// Present on workspace responses; `None` outside a workspace.
    seq: Option<i64>,
    replayed: bool,
    location: Option<String>,
    cookie: Option<HeaderValue>,
}

impl ApiResponse {
    pub fn outside(status: u16, value: &impl Serialize) -> Self {
        let body = serde_json::to_vec(value).expect("an API object serializes to JSON");
        Self {
            status,
            body: if body == b"null" { Vec::new() } else { body },
            ..Self::default()
        }
    }

    pub fn with_cookie(self, cookie: HeaderValue) -> Self {
        Self {
            cookie: Some(cookie),
            ..self
        }
    }

    /// With the `Location` of the object that is the body, when it is in a `collection`.
    pub fn located(self, collection: Option<&String>) -> Self {
        Self {
            location: collection.map(|collection| created(collection, &self.body)),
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

impl From<crate::store::Answer> for ApiResponse {
    fn from(answer: crate::store::Answer) -> Self {
        Self {
            status: answer.status,
            body: answer.body,
            seq: Some(answer.seq),
            replayed: answer.replayed,
            ..Self::default()
        }
    }
}

impl IntoResponse for ApiResponse {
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
        if let Some(location) = self.location {
            let location = HeaderValue::from_str(&location).expect("a path is ASCII");
            headers.insert(header::LOCATION, location);
        }
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if self.replayed {
            headers.insert(IDEMPOTENCY_REPLAYED, HeaderValue::from_static("true"));
        }
        response
    }
}

impl<Q: DeserializeOwned> FromRequest<App> for Read<Q> {
    type Rejection = ApiError;

    async fn from_request(request: Request, app: &App) -> Result<Self, ApiError> {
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
                parts: Box::new(parts),
            },
            leave_out: &[],
        })
    }
}

impl<B: DeserializeOwned> FromRequest<App> for Write<B> {
    type Rejection = ApiError;

    async fn from_request(request: Request, app: &App) -> Result<Self, ApiError> {
        let (parts, body) = request.into_parts();
        let caller = authenticate(&parts, app).await?;
        let Input {
            value,
            query,
            fields,
            success,
            location,
            retry,
            dry_run,
        } = input(&parts, body, app).await?;
        Ok(Self {
            input: value,
            query,
            success,
            location,
            request: Checked {
                app: app.clone(),
                caller,
                fields,
                parts: Box::new(parts),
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
    pub location: Option<String>,
    retry: Option<Retry>,
    dry_run: bool,
}

pub async fn input<B: DeserializeOwned>(
    parts: &Parts,
    body: Body,
    app: &App,
) -> Result<Input<B>, ApiError> {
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
        return Err(Problem::new(ProblemType::MalformedRequest, detail).into());
    };
    Ok(Input {
        value,
        query,
        fields,
        success: operation.success(),
        location: collection(operation, parts),
        retry,
        dry_run,
    })
}

fn created(collection: &str, body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct Created {
        id: Uuid,
    }
    let Created { id } = serde_json::from_slice(body).expect("what has a location has an `id`");
    format!("{collection}/{id}")
}

/// Path of the collection that an object which `parts` creates is in.
fn collection(operation: &Operation, parts: &Parts) -> Option<String> {
    Some(match operation.location()? {
        // `nest` took the prefix away.
        Location::Below => format!("/api/v1{}", parts.uri.path()),
        Location::In(collection) => collection.clone(),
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
        let detail = "The body is too large: no operation takes more than 2 MiB. Split a batch.";
        return Problem::new(ProblemType::TooLarge, detail);
    }
    Problem::new(
        ProblemType::MalformedRequest,
        "The body did not arrive whole.",
    )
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
    Err(Problem::new(ProblemType::UnsupportedMediaType, detail))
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
    Problem::new(ProblemType::Unauthenticated, detail)
}

/// Tells the context who it is as soon as that is known, also when the workspace is refused.
async fn look_up(parts: &Parts, app: &App) -> Result<Caller, ApiError> {
    let (headers, context) = (&parts.headers, context(parts));
    let workspace = text_header(headers, TOPOS_WORKSPACE)?;
    if let Some(token) = token(headers)? {
        let caller = app.store.authenticate_token(token).await?;
        context.set_caller(caller.attribution());
        if let Some(workspace) = workspace
            && !workspace.eq_ignore_ascii_case(caller.workspace_slug())
        {
            let detail = format!("This token belongs to another workspace than \"{workspace}\".");
            return Err(Problem::new(ProblemType::Forbidden, detail).into());
        }
        return Ok(caller);
    }
    let secret = session::secret(&parts.method, headers)?.ok_or_else(no_credential)?;
    let workspace = workspace.ok_or_else(|| {
        let detail = format!("A session is not of one workspace: name it in `{TOPOS_WORKSPACE}`.");
        Problem::new(ProblemType::MalformedRequest, detail)
    })?;
    let (session, caller) = app.store.session_in(secret, workspace).await?;
    let caller = caller.ok_or_else(|| {
        context.set_caller(session.attribution());
        let detail = format!("You are not in a workspace \"{workspace}\".");
        Problem::new(ProblemType::Forbidden, detail)
    })?;
    context.set_caller(caller.attribution());
    Ok(caller)
}

async fn authenticate(parts: &Parts, app: &App) -> Result<Caller, ApiError> {
    let caller = look_up(parts, app).await?;
    limited(parts, &app.limiter, &caller.credential())?;
    Ok(caller.in_request(context(parts).request_id))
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
        return Err(Problem::new(ProblemType::MalformedRequest, detail));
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
    Err(Problem::new(ProblemType::MalformedRequest, detail))
}
