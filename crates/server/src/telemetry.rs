//! What requests and pages did, for the operator to read (docs/telemetry.md).
//!
//! Rows wait in a bounded queue, and one task writes them in batches. No request waits for it: when
//! the queue is full a row is dropped and counted, and a batch that fails is logged and dropped.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Extension;
use axum::body::HttpBody as _;
use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use jiff::{SignedDuration, Timestamp};
use serde_json::Value;
use tokio::sync::mpsc;
use topos_api::{
    ClientSurface, FieldCode, FieldViolation, IDEMPOTENCY_REPLAYED, Problem, TOPOS_CLIENT_COMMAND,
    TOPOS_CLIENT_SESSION, TOPOS_CLIENT_SURFACE, TOPOS_SEQ, TelemetryBatch,
};
use tracing::Span;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::health::BUILD;
use crate::middleware::RequestContext;
use crate::request::{ApiResponse, HandlerResult, Write};
use crate::store::Store;
use crate::store::telemetry::{EventRow, RequestRow};

/// How many rows wait at most: some minutes of a busy server.
pub const WAITING: usize = 10_000;

/// How many rows one statement writes at most.
const BATCH: usize = 1_000;

/// Between two batches that are not full, so that a quiet server has no commit for each request.
const PAUSE: Duration = Duration::from_millis(250);

/// Largest body of `POST /telemetry`.
const MOST_BYTES: usize = 65_536;

/// How long `telemetry.prune` keeps a row.
const KEPT: SignedDuration = SignedDuration::from_hours(90 * 24);

pub enum Row {
    Request(Box<RequestRow>),
    Event(Box<EventRow>),
}

/// Takes rows to be written. The writer ends when the last clone is gone.
#[derive(Clone)]
pub struct Telemetry {
    rows: mpsc::Sender<Row>,
    dropped: Arc<AtomicU64>,
}

/// The rows that wait to be written.
pub struct Queue {
    rows: mpsc::Receiver<Row>,
    dropped: Arc<AtomicU64>,
}

impl Telemetry {
    pub fn new(waiting: usize) -> (Self, Queue) {
        let (sender, rows) = mpsc::channel(waiting);
        let dropped = Arc::<AtomicU64>::default();
        let queue = Queue {
            rows,
            dropped: dropped.clone(),
        };
        let telemetry = Self {
            rows: sender,
            dropped,
        };
        (telemetry, queue)
    }

    /// Never waits.
    pub fn send(&self, row: Row) {
        if self.rows.try_send(row).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Queue {
    /// Writes until every `Telemetry` is gone and nothing waits.
    pub async fn write_to(mut self, store: Store) {
        let mut rows = Vec::with_capacity(BATCH);
        while self.rows.recv_many(&mut rows, BATCH).await > 0 {
            let is_full = rows.len() == BATCH;
            write(&store, rows.drain(..)).await;
            let dropped = self.dropped.swap(0, Ordering::Relaxed);
            if dropped > 0 {
                tracing::error!(dropped, "too much telemetry waited to be written");
            }
            if !is_full {
                tokio::time::sleep(PAUSE).await;
            }
        }
    }
}

async fn write(store: &Store, rows: impl Iterator<Item = Row>) {
    let (mut requests, mut events) = (Vec::new(), Vec::new());
    for row in rows {
        match row {
            Row::Request(row) => requests.push(*row),
            Row::Event(row) => events.push(*row),
        }
    }
    if !requests.is_empty()
        && let Err(error) = store.insert_requests(BUILD, &requests).await
    {
        tracing::error!(?error, dropped = requests.len(), "writing requests");
    }
    if !events.is_empty()
        && let Err(error) = store.insert_events(&events).await
    {
        tracing::error!(?error, dropped = events.len(), "writing events");
    }
}

/// Without what Postgres refuses in a text, and not longer than `most` characters.
fn text(value: &str, most: usize) -> String {
    let kept = value.chars().filter(|character| *character != '\0');
    kept.take(most).collect()
}

/// What a client says of itself: no reason to refuse a request, whatever it is.
fn claim(headers: &HeaderMap, name: &str, most: usize) -> Option<String> {
    let value = String::from_utf8_lossy(headers.get(name)?.as_bytes());
    Some(text(&value, most)).filter(|text| !text.is_empty())
}

pub fn client_session(headers: &HeaderMap) -> Option<String> {
    claim(headers, TOPOS_CLIENT_SESSION, 200)
}

/// The row of a request that has no answer yet.
pub fn received(
    context: &RequestContext,
    request: &Request,
    http_route: Option<&str>,
    operation_id: Option<&str>,
) -> RequestRow {
    let headers = request.headers();
    let surface = claim(headers, TOPOS_CLIENT_SURFACE, 10);
    let surface = surface.and_then(|claimed| {
        let known = [ClientSurface::Cli, ClientSurface::Mcp, ClientSurface::Web];
        let mut known = known.into_iter().map(ClientSurface::as_str);
        known.find(|known| *known == claimed)
    });
    RequestRow {
        id: context.request_id,
        started_at: Timestamp::now(),
        method: text(request.method().as_str(), 20),
        http_route: http_route.map(str::to_owned),
        operation_id: operation_id.map(str::to_owned),
        path: text(request.uri().path(), 500),
        query: request.uri().query().map(|query| text(query, 500)),
        client_surface: surface,
        client_command: claim(headers, TOPOS_CLIENT_COMMAND, 200),
        client_address: context.client_address,
        user_agent: claim(headers, header::USER_AGENT.as_str(), 300),
        client_session: context.client_session.clone(),
        ..RequestRow::default()
    }
}

/// The same row with the answer and who asked. Leaves out `Problem::current`, which can be the
/// whole text of an issue.
pub fn answered(
    row: RequestRow,
    context: &RequestContext,
    response: &Response,
    problem: Option<&Problem>,
    took: Duration,
) -> RequestRow {
    let seq = response.headers().get(TOPOS_SEQ);
    let bytes = response.body().size_hint().exact();
    let fields = problem.map(|problem| problem.violations.iter().take(50));
    let fields = fields.map(|all| all.map(|one| text(&one.field, 200)).collect::<Vec<_>>());
    RequestRow {
        status_code: response.status().as_u16(),
        duration_ms: i32::try_from(took.as_millis()).unwrap_or(i32::MAX),
        response_bytes: bytes.and_then(|bytes| i64::try_from(bytes).ok()),
        seq: seq.and_then(|seq| seq.to_str().ok()?.parse().ok()),
        replayed: response.headers().contains_key(IDEMPOTENCY_REPLAYED),
        problem_type: problem.and_then(|problem| {
            let name = serde_json::to_value(problem.r#type).ok()?;
            name.as_str().map(str::to_owned)
        }),
        problem_fields: fields.filter(|fields| !fields.is_empty()),
        problem_detail: problem.map(|problem| text(&problem.detail, 500)),
        caller: context.caller().cloned(),
        ..row
    }
}

/// The path, the query and the detail stay out, because people wrote what is in them.
pub fn log(span: &Span, row: &RequestRow) {
    let caller = row.caller.as_ref();
    tracing::info!(
        parent: span,
        status_code = row.status_code,
        duration_ms = row.duration_ms,
        operation_id = row.operation_id.as_deref(),
        workspace_id = caller.and_then(|caller| caller.workspace_id).map(tracing::field::display),
        user_id = caller.and_then(|caller| caller.user_id).map(tracing::field::display),
        credential_id = caller.and_then(|caller| caller.credential_id).map(tracing::field::display),
        credential_kind = caller.map(|caller| caller.credential_kind),
        client_name = caller.map(|caller| caller.client_name.as_str()),
        client_address = row.client_address.map(tracing::field::display),
        client_surface = row.client_surface,
        client_command = row.client_command.as_deref(),
        client_session = row.client_session.as_deref(),
        problem_type = row.problem_type.as_deref(),
        problem_fields = row.problem_fields.as_ref().map(|fields| fields.join(",")),
        "request"
    );
}

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(record))
        .layer(DefaultBodyLimit::max(MOST_BYTES))
}

/// Keep what people did in an open page. Not in the published document: only the page calls it.
///
/// It is no write of the workspace. It takes no lock, and `Topos-Seq` stays as it is.
#[utoipa::path(post, path = "/telemetry", operation_id = "recordTelemetry", tag = "telemetry",
    request_body = Object, responses((status = 204)))]
async fn record(
    Extension(context): Extension<Arc<RequestContext>>,
    write: Write<TelemetryBatch>,
) -> HandlerResult {
    let events = &write.input.events;
    if events.len() > TelemetryBatch::MAX_EVENTS {
        let message = format!("Send at most {} at a time.", TelemetryBatch::MAX_EVENTS);
        let wrong = FieldViolation::new("events", FieldCode::TooLong, message);
        return Err(Problem::invalid(vec![wrong]).into());
    }
    let received_at = Timestamp::now();
    for (ordinal, event) in (0..).zip(events) {
        let properties: Value = event.kind.properties();
        write.app().telemetry.send(Row::Event(Box::new(EventRow {
            request_id: context.request_id,
            ordinal,
            workspace_id: write.caller().workspace().0,
            user_id: write.caller().user().map(|user| user.0),
            client_session: context.client_session.clone(),
            // A clock that is wrong makes no row that stays for ever, or that Postgres refuses.
            occurred_at: event.occurred_at.clamp(received_at - KEPT, received_at),
            received_at,
            event_name: event.kind.event_name(),
            properties,
        })));
    }
    Ok(ApiResponse::outside(204, &()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_drops_a_row_and_counts_it() {
        let (telemetry, mut queue) = Telemetry::new(2);
        for _ in 0..5 {
            telemetry.send(Row::Request(Box::default()));
        }
        assert_eq!(queue.dropped.load(Ordering::Relaxed), 3);
        assert!(queue.rows.try_recv().is_ok() && queue.rows.try_recv().is_ok());
        assert!(queue.rows.try_recv().is_err());
    }

    #[test]
    fn a_text_is_cut_between_characters_and_has_no_nul() {
        assert_eq!(text("a\0ééé", 3), "aéé");
        let mut headers = HeaderMap::new();
        assert_eq!(client_session(&headers), None);
        let latin = axum::http::HeaderValue::from_bytes(b"pi:\xe9").unwrap();
        headers.insert(TOPOS_CLIENT_SESSION, latin);
        assert_eq!(client_session(&headers).as_deref(), Some("pi:\u{fffd}"));
    }
}
