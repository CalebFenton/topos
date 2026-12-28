use crate::store::milestone;
use axum::extract::Path;
use topos_api::{Milestone, MilestonePatch, NewMilestone, Page, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, delete))
}

/// List a project's milestones by position.
#[utoipa::path(get, path = "/projects/{project}/milestones", operation_id = "list_milestones",
    tag = "milestones", responses((status = 200, body = Page<Milestone>)))]
async fn list(Path(project): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| milestone::list(tx, &project).await)
        .await
}

/// Create a milestone in a project.
#[utoipa::path(post, path = "/projects/{project}/milestones", operation_id = "create_milestone",
    tag = "milestones", request_body = NewMilestone,
    extensions(("x-topos-conflicts" = json!(["name_taken", "id_taken"]))),
    responses((status = 201, body = Milestone)))]
async fn create(Path(project): Path<Ref>, write: Write<NewMilestone>) -> HandlerResult {
    write
        .run(async |tx, new| milestone::create(tx, &project, new).await)
        .await
}

/// Get a milestone of a project.
#[utoipa::path(get, path = "/projects/{project}/milestones/{milestone}", operation_id = "get_milestone", tag = "milestones",
    responses((status = 200, body = Milestone)))]
async fn get(Path((project, milestone)): Path<(Ref, Ref)>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| milestone::get(tx, &project, &milestone).await)
        .await
}

/// Update a milestone's name, target date, or position.
#[utoipa::path(patch, path = "/projects/{project}/milestones/{milestone}",
    operation_id = "update_milestone", tag = "milestones", request_body = MilestonePatch,
    extensions(("x-topos-conflicts" = json!(["name_taken", "value_changed"]))),
    responses((status = 200, body = Milestone)))]
async fn update(
    Path((project, milestone)): Path<(Ref, Ref)>,
    write: Write<MilestonePatch>,
) -> HandlerResult {
    write
        .run(async |tx, patch| milestone::update(tx, &project, &milestone, patch).await)
        .await
}

/// Delete a milestone. Its issues stay in the project.
#[utoipa::path(delete, path = "/projects/{project}/milestones/{milestone}",
    operation_id = "delete_milestone", tag = "milestones", responses((status = 204)))]
async fn delete(
    Path((project, milestone)): Path<(Ref, Ref)>,
    write: Write<Nothing>,
) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| milestone::delete(tx, &project, &milestone).await)
        .await
}
