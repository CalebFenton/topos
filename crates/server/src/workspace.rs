use crate::store::{user, workspace};
use topos_api::{Me, Workspace, WorkspacePatch};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(me))
        .routes(routes!(get, update))
}

/// Return the calling user and credential metadata.
#[utoipa::path(get, path = "/me", operation_id = "get_me", tag = "workspace",
    responses((status = 200, body = Me)))]
async fn me(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| user::me(tx).await).await
}

/// Return the caller's workspace.
#[utoipa::path(get, path = "/workspace", operation_id = "get_workspace", tag = "workspace",
    responses((status = 200, body = Workspace)))]
async fn get(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| workspace::get(tx).await)
        .await
}

/// Rename the workspace. Admin only.
#[utoipa::path(patch, path = "/workspace", operation_id = "update_workspace", tag = "workspace",
    security(("admin" = [])),
    request_body = WorkspacePatch,
    extensions(("x-topos-conflicts" = json!(["value_changed"]))),
    responses((status = 200, body = Workspace)))]
async fn update(write: Write<WorkspacePatch>) -> HandlerResult {
    write
        .run(async |tx, patch| {
            let by = tx.admin()?;
            workspace::update(tx, &by, patch).await
        })
        .await
}
