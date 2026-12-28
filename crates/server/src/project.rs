use crate::store::project;
use axum::extract::Path;
use topos_api::{DescriptionVersion, NewProject, Page, Project, ProjectPatch, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, delete))
        .routes(routes!(versions))
        .routes(routes!(version))
}

/// List projects by name.
#[utoipa::path(get, path = "/projects", operation_id = "list_projects", tag = "projects",
    responses((status = 200, body = Page<Project>)))]
async fn list(read: Read<Nothing>) -> HandlerResult {
    read.leaving_out(Project::ONLY_ALONE)
        .run(async |tx, Nothing {}| project::list(tx).await)
        .await
}

/// Create a project.
#[utoipa::path(post, path = "/projects", operation_id = "create_project", tag = "projects",
    request_body = NewProject,
    extensions(("x-topos-conflicts" = json!(["name_taken", "id_taken"]))),
    responses((status = 201, body = Project)))]
async fn create(write: Write<NewProject>) -> HandlerResult {
    write
        .run(async |tx, new| project::create(tx, new).await)
        .await
}

/// Get a project with its description and milestones.
#[utoipa::path(get, path = "/projects/{project}", operation_id = "get_project", tag = "projects",
    responses((status = 200, body = Project)))]
async fn get(Path(project): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| project::get(tx, &project).await)
        .await
}

/// Update the specified fields on a project.
#[utoipa::path(patch, path = "/projects/{project}", operation_id = "update_project",
    tag = "projects", request_body = ProjectPatch,
    extensions(("x-topos-conflicts" = json!(["name_taken", "value_changed", "description_changed", "edit_mismatch", "project_in_use"]))),
    responses((status = 200, body = Project)))]
async fn update(Path(project): Path<Ref>, write: Write<ProjectPatch>) -> HandlerResult {
    write
        .run(async |tx, patch| project::update(tx, &project, patch).await)
        .await
}

/// Delete a project that has no active issues and permanently erase its description.
///
/// Trashed issues do not block deletion and are detached from the project. To hide
/// a finished project with issues, set its status to `completed` or `canceled`.
#[utoipa::path(delete, path = "/projects/{project}", operation_id = "delete_project",
    tag = "projects",
    extensions(("x-topos-conflicts" = json!(["project_in_use"]))),
    responses((status = 204)))]
async fn delete(Path(project): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| project::delete(tx, &project).await)
        .await
}

/// List previous description versions of a project, newest first (retained until deletion).
#[utoipa::path(get, path = "/projects/{project}/description-versions",
    operation_id = "list_project_description_versions", tag = "projects",
    responses((status = 200, body = Page<DescriptionVersion>)))]
async fn versions(Path(project): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.leaving_out(DescriptionVersion::ONLY_ALONE)
        .run(async |tx, Nothing {}| project::versions(tx, &project).await)
        .await
}

/// Get one description version of a project; the present one says who wrote it.
#[utoipa::path(get, path = "/projects/{project}/description-versions/{version}",
    operation_id = "get_project_description_version", tag = "projects",
    responses((status = 200, body = DescriptionVersion)))]
async fn version(Path((project, version)): Path<(Ref, Ref)>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| project::version(tx, &project, &version).await)
        .await
}
