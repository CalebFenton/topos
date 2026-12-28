use crate::store::{user, workspace};
use topos_api::{Me, Workspace, WorkspacePatch};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{Answer, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(me))
        .routes(routes!(get, update))
}

/// Return the calling user and credential metadata.
#[utoipa::path(get, path = "/me", operation_id = "get_me", tag = "workspace",
    responses((status = 200, body = Me)))]
async fn me(read: Read<Nothing>) -> Answer {
    read.run(async |tx, Nothing {}| user::me(tx).await).await
}

/// Return the caller's workspace.
#[utoipa::path(get, path = "/workspace", operation_id = "get_workspace", tag = "workspace",
    responses((status = 200, body = Workspace)))]
async fn get(read: Read<Nothing>) -> Answer {
    read.run(async |tx, Nothing {}| workspace::get(tx).await)
        .await
}

/// Rename the workspace. Admin only.
#[utoipa::path(patch, path = "/workspace", operation_id = "update_workspace", tag = "workspace",
    security(("admin" = [])),
    request_body = WorkspacePatch, responses((status = 200, body = Workspace)))]
async fn update(write: Write<WorkspacePatch>) -> Answer {
    write
        .run(async |tx, patch| {
            let by = tx.admin()?;
            workspace::update(tx, &by, patch).await
        })
        .await
}
