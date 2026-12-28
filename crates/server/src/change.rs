use std::time::Duration;

use crate::store::change;
use tokio::time::Instant;
use topos_api::{Changes, ChangesQuery};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Read};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new().routes(routes!(list))
}

/// List workspace changes after `after`, oldest first.
///
/// With `wait`, blocks until a change arrives or the wait expires. File uploads
/// are not separate changes; file deletion emits one change per referencing issue.
#[utoipa::path(get, path = "/changes", operation_id = "list_changes", tag = "changes",
    params(ChangesQuery), responses((status = 200, body = Changes)))]
async fn list(mut read: Read<ChangesQuery>) -> HandlerResult {
    let wait = read.input.wait.unwrap_or_default();
    let end = Instant::now() + Duration::from_secs(wait.into());
    let mut subscription = read.subscribe();
    loop {
        let (changes, reply) = read
            .value(async |tx, query| change::list(tx, query).await)
            .await?;
        if !changes.items.is_empty() || Instant::now() >= end {
            return Ok(reply);
        }
        // Wait with no database connection held.
        tokio::select! {
            () = subscription.wait() => {}
            () = tokio::time::sleep_until(end) => {}
            () = read.stopping() => return Ok(reply),
        }
        read.renew().await?;
    }
}
