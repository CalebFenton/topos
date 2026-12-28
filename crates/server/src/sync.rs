//! Internal browser sync endpoints (excluded from the published OpenAPI document).

use std::time::Duration;

use crate::store::{ChangeSubscription, sync};
use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use topos_api::{SyncEvent, SyncPageQuery, SyncStreamQuery};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::middleware::ApiError;
use crate::request::{HandlerResult, Read};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(rows))
        .routes(routes!(follow))
}

/// Return one page of workspace rows for initial sync.
#[utoipa::path(get, path = "/sync/rows", operation_id = "sync_rows", tag = "sync",
    params(SyncPageQuery), responses((status = 200, description = "A `SyncPage`")))]
async fn rows(read: Read<SyncPageQuery>) -> HandlerResult {
    read.run(async |tx, query| sync::page(tx, query.after).await)
        .await
}

/// Minimum interval between stream messages to coalesce change bursts.
const PAUSE: Duration = Duration::from_millis(200);

/// Stream workspace changes after `after` as NDJSON.
///
/// Emits a keepalive line at least every 15 seconds (`ChangeSubscription::wait`) so both sides
/// detect dead connections.
#[utoipa::path(get, path = "/sync/stream", operation_id = "sync_stream", tag = "sync",
    params(SyncStreamQuery), responses((status = 200, description = "A `SyncEvent` per line")))]
async fn follow(mut read: Read<SyncStreamQuery>) -> Result<Response, ApiError> {
    let subscription = read.subscribe();
    // Fetch the first event before starting the stream so errors return a Problem.
    let first = look(&mut read).await?;
    let state = Some((read, subscription, Some(first)));
    let lines = stream::unfold(state, |state| async move {
        let (mut read, mut subscription, first) = state?;
        let line = match first {
            Some(line) => line,
            None => next(&mut read, &mut subscription).await?,
        };
        let state = line.goes_on.then_some((read, subscription, None));
        Some((Ok::<_, std::convert::Infallible>(line.json), state))
    });
    let headers = [
        (header::CONTENT_TYPE, "application/x-ndjson"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((headers, Body::from_stream(lines)).into_response())
}

struct Line {
    json: Bytes,
    goes_on: bool,
}

/// Return `None` to end the stream on shutdown, revoked credential, or DB error; the client reconnects to learn why.
async fn next(
    read: &mut Read<SyncStreamQuery>,
    subscription: &mut ChangeSubscription,
) -> Option<Line> {
    tokio::select! {
        () = async {
            tokio::time::sleep(PAUSE).await;
            subscription.wait().await;
        } => {}
        () = read.stopping() => return None,
    }
    read.renew().await.ok()?;
    look(read).await.ok()
}

async fn look(read: &mut Read<SyncStreamQuery>) -> Result<Line, ApiError> {
    let (event, reply) = read
        .value(async |tx, query| sync::changes(tx, query.after).await)
        .await?;
    if let SyncEvent::Rows { seq, .. } = event {
        read.input.after = seq;
    }
    let mut json = reply.into_body();
    json.push(b'\n');
    Ok(Line {
        json: json.into(),
        goes_on: matches!(event, SyncEvent::Rows { .. }),
    })
}
