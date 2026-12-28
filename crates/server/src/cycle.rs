use crate::store::cycle;
use axum::extract::Path;
use topos_api::{Cycle, Page, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(get))
}

/// List a team's cycles by number.
///
/// Topos creates, starts, and closes cycles on the schedule set by `update_team`
/// and maintains three upcoming cycles. When a cycle ends, its open issues move
/// to the next cycle with change-log entries. Completed cycles keep their closing
/// `progress` and never hold open issues.
#[utoipa::path(get, path = "/teams/{team}/cycles", operation_id = "list_cycles", tag = "cycles",
    responses((status = 200, body = Page<Cycle>)))]
async fn list(Path(team): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| cycle::list(tx, &team).await)
        .await
}

/// Get a cycle by number, `active`, or `next`.
#[utoipa::path(get, path = "/teams/{team}/cycles/{cycle}", operation_id = "get_cycle",
    tag = "cycles", responses((status = 200, body = Cycle)))]
async fn get(Path((team, cycle)): Path<(Ref, Ref)>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| cycle::get(tx, &team, &cycle).await)
        .await
}
