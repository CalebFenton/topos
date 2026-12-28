use crate::store::team;
use axum::extract::Path;
use topos_api::{NewTeam, Page, Ref, Team, TeamPatch};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update))
}

/// List teams by key. Visible to all workspace members.
#[utoipa::path(get, path = "/teams", operation_id = "listTeams", tag = "teams",
    responses((status = 200, body = Page<Team>)))]
async fn list(read: Read<Nothing>) -> HandlerResult {
    read.leaving_out(Team::ONLY_ALONE)
        .run(async |tx, Nothing {}| team::list(tx).await)
        .await
}

/// Get a team with its statuses.
#[utoipa::path(get, path = "/teams/{team}", operation_id = "getTeam", tag = "teams",
    responses((status = 200, body = Team)))]
async fn get(Path(team): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| team::get(tx, &team).await)
        .await
}

/// Create a team with default statuses.
///
/// Creates Backlog (default), Todo, In Progress (`started`), In Review (`started`,
/// `review`), Done, and Canceled. Returns 409 if another team has the key or
/// holds it as a former key.
#[utoipa::path(post, path = "/teams", operation_id = "createTeam", tag = "teams",
    request_body = NewTeam,
    extensions(("x-problem-types" = json!(["name-taken", "id-taken"]))),
    responses((status = 201, body = Team)))]
async fn create(write: Write<NewTeam>) -> HandlerResult {
    write.run(async |tx, new| team::create(tx, new).await).await
}

/// Update a team's key, name, default status, or cycle schedule.
#[utoipa::path(patch, path = "/teams/{team}", operation_id = "updateTeam", tag = "teams",
    request_body = TeamPatch,
    extensions(("x-problem-types" = json!(["name-taken", "value-changed"]))),
    responses((status = 200, body = Team)))]
async fn update(Path(team): Path<Ref>, write: Write<TeamPatch>) -> HandlerResult {
    write
        .run(async |tx, patch| team::update(tx, &team, patch).await)
        .await
}
