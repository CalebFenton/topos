use crate::store::status;
use axum::extract::Path;
use topos_api::{NewStatus, Page, Ref, Status, StatusDelete, StatusPatch};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{Answer, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(update, delete))
}

/// List a team's statuses by position.
#[utoipa::path(get, path = "/teams/{team}/statuses", operation_id = "list_statuses",
    tag = "statuses", responses((status = 200, body = Page<Status>)))]
async fn list(Path(team): Path<Ref>, read: Read<Nothing>) -> Answer {
    read.run(async |tx, Nothing {}| status::list(tx, &team).await)
        .await
}

/// Create a status in a team. Its category cannot change after creation.
#[utoipa::path(post, path = "/teams/{team}/statuses", operation_id = "create_status",
    tag = "statuses", request_body = NewStatus, responses((status = 201, body = Status)))]
async fn create(Path(team): Path<Ref>, write: Write<NewStatus>) -> Answer {
    write
        .run(async |tx, new| status::create(tx, &team, new).await)
        .await
}

/// Update a status's name, position, color, or `review` flag.
///
/// Positions are 0-based and contiguous; every shifted status emits a change.
#[utoipa::path(patch, path = "/teams/{team}/statuses/{status}", operation_id = "update_status",
    tag = "statuses", request_body = StatusPatch, responses((status = 200, body = Status)))]
async fn update(Path((team, status)): Path<(Ref, Ref)>, write: Write<StatusPatch>) -> Answer {
    write
        .run(async |tx, patch| status::update(tx, &team, &status, patch).await)
        .await
}

/// Delete a status after moving its issues to another status in the team.
///
/// `move_to` is required when any issue (including trashed issues) uses the status.
/// The team's default status and the last status in a category cannot be deleted.
#[utoipa::path(delete, path = "/teams/{team}/statuses/{status}", operation_id = "delete_status",
    tag = "statuses", params(StatusDelete), responses((status = 204)))]
async fn delete(Path((team, status)): Path<(Ref, Ref)>, write: Write<StatusDelete>) -> Answer {
    write
        .run(async |tx, query| status::delete(tx, &team, &status, &query).await)
        .await
}
