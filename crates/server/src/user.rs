use crate::store::user;
use axum::extract::Path;
use topos_api::{Page, Ref, User, UserPatch};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(get, update, remove))
}

/// List workspace members by username, including former members.
#[utoipa::path(get, path = "/users", operation_id = "listUsers", tag = "users",
    responses((status = 200, body = Page<User>)))]
async fn list(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| user::list(tx).await).await
}

/// Get a member. Use `me` for the caller.
#[utoipa::path(get, path = "/users/{user}", operation_id = "getUser", tag = "users",
    responses((status = 200, body = User)))]
async fn get(Path(user): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| user::get(tx, &user).await)
        .await
}

/// Update your own name, username, or mail preference, or update a member's role as an admin.
///
/// Demoting the last admin returns 409 with `/problems/last-admin`.
#[utoipa::path(patch, path = "/users/{user}", operation_id = "updateUser", tag = "users",
    security(("person" = [])),
    request_body = UserPatch,
    extensions(("x-problem-types" = json!(["name-taken", "last-admin", "value-changed"]))),
    responses((status = 200, body = User)))]
async fn update(Path(user): Path<Ref>, write: Write<UserPatch>) -> HandlerResult {
    write
        .run(async |tx, patch| {
            let by = tx.person()?;
            user::update(tx, &by, &user, patch).await
        })
        .await
}

/// Remove a member from the workspace as an admin, or leave it yourself with `me`.
///
/// Revokes their tokens and closes active browser sessions within 15 seconds. Their
/// name remains on authored items, assigned issues, led projects, and `listUsers`.
/// Removing the last admin returns 409 with `/problems/last-admin`.
#[utoipa::path(delete, path = "/users/{user}", operation_id = "removeUser", tag = "users",
    security(("person" = [])),
    extensions(("x-problem-types" = json!(["last-admin"]))),
    responses((status = 200, body = User)))]
async fn remove(Path(user): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| {
            let by = tx.person()?;
            user::remove(tx, &by, &user).await
        })
        .await
}
