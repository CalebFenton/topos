use crate::store::link;
use axum::extract::Path;
use topos_api::{DeleteLink, Link, Page, PutLink, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new().routes(routes!(list, put, delete))
}

/// List an issue's links, oldest first.
#[utoipa::path(get, path = "/issues/{issue}/links", operation_id = "list_links", tag = "links",
    responses((status = 200, body = Page<Link>)))]
async fn list(Path(issue): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| link::list(tx, &issue).await)
        .await
}

/// Add a link or update the title of an existing URL on an issue.
///
/// Each URL appears at most once per issue. Topos never fetches linked URLs.
/// Reference non-public local agent sessions in a comment instead of a link.
#[utoipa::path(put, path = "/issues/{issue}/links", operation_id = "put_link", tag = "links",
    request_body = PutLink,
    extensions(("x-topos-conflicts" = json!(["in_trash"]))),
    responses((status = 200, body = Link)))]
async fn put(Path(issue): Path<Ref>, write: Write<PutLink>) -> HandlerResult {
    write
        .run(async |tx, link| link::put(tx, &issue, link).await)
        .await
}

/// Remove the link with this URL. Succeeds if absent.
#[utoipa::path(delete, path = "/issues/{issue}/links", operation_id = "delete_link", tag = "links",
    params(DeleteLink),
    extensions(("x-topos-conflicts" = json!(["in_trash"]))),
    responses((status = 204)))]
async fn delete(Path(issue): Path<Ref>, write: Write<DeleteLink>) -> HandlerResult {
    write
        .run(async |tx, query| link::delete(tx, &issue, &query).await)
        .await
}
