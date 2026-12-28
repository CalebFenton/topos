use crate::store::link;
use axum::extract::Path;
use topos_api::{Link, NewLink, Page, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, delete))
}

/// List an issue's links, oldest first.
#[utoipa::path(get, path = "/issues/{issue}/links", operation_id = "listLinks", tag = "links",
    responses((status = 200, body = Page<Link>)))]
async fn list(Path(issue): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| link::list(tx, &issue).await)
        .await
}

/// Add a link to an issue, or change the title of the link that has this URL already.
///
/// Each URL appears at most once per issue. Topos never fetches linked URLs.
/// Reference non-public local agent sessions in a comment instead of a link.
#[utoipa::path(post, path = "/issues/{issue}/links", operation_id = "createLink", tag = "links",
    request_body = NewLink,
    extensions(("x-problem-types" = json!(["in-trash"]))),
    responses((status = 201, description = "The new `Link`, or the one that was there.",
        body = Link)))]
async fn create(Path(issue): Path<Ref>, write: Write<NewLink>) -> HandlerResult {
    write
        .run(async |tx, new| link::create(tx, &issue, new).await)
        .await
}

/// Get a link of an issue.
#[utoipa::path(get, path = "/links/{link}", operation_id = "getLink", tag = "links",
    responses((status = 200, body = Link)))]
async fn get(Path(link): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| link::get(tx, &link).await)
        .await
}

/// Take a link off its issue.
#[utoipa::path(delete, path = "/links/{link}", operation_id = "deleteLink", tag = "links",
    extensions(("x-problem-types" = json!(["in-trash"]))),
    responses((status = 204)))]
async fn delete(Path(link): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| link::delete(tx, &link).await)
        .await
}
