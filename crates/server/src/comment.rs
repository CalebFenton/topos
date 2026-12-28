use crate::store::comment;
use axum::extract::Path;
use topos_api::{Comment, CommentPatch, CommentQuery, CommentVersion, NewComment, Page, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, trash))
        .routes(routes!(restore))
        .routes(routes!(versions))
        .routes(routes!(version))
}

/// List an issue's comments, oldest first.
#[utoipa::path(get, path = "/issues/{issue}/comments", operation_id = "list_comments",
    tag = "comments", params(CommentQuery), responses((status = 200, body = Page<Comment>)))]
async fn list(Path(issue): Path<Ref>, read: Read<CommentQuery>) -> HandlerResult {
    read.run(async |tx, query| comment::list(tx, &issue, query).await)
        .await
}

/// Create a comment on an issue.
///
/// `@username` notifies a member by current or former username; mentions inside
/// code, links, or email addresses such as `ann@example.com` are ignored.
#[utoipa::path(post, path = "/issues/{issue}/comments", operation_id = "create_comment",
    tag = "comments", request_body = NewComment,
    extensions(("x-topos-conflicts" = json!(["id_taken", "in_trash"]))),
    responses((status = 201, body = Comment)))]
async fn create(Path(issue): Path<Ref>, write: Write<NewComment>) -> HandlerResult {
    write
        .run(async |tx, new| comment::create(tx, &issue, new).await)
        .await
}

/// Get a comment, including a trashed one.
#[utoipa::path(get, path = "/comments/{comment}", operation_id = "get_comment", tag = "comments",
    responses((status = 200, body = Comment)))]
async fn get(Path(comment): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| comment::get(tx, &comment).await)
        .await
}

/// Replace the body of your own comment.
///
/// A user and their agent tokens count as one author; `edited_by` says which of
/// them wrote the present text. The replaced text stays under
/// `/comments/{comment}/versions`.
#[utoipa::path(patch, path = "/comments/{comment}", operation_id = "update_comment",
    tag = "comments", request_body = CommentPatch,
    extensions(("x-topos-conflicts" = json!(["in_trash", "value_changed"]))),
    responses((status = 200, body = Comment)))]
async fn update(Path(comment): Path<Ref>, write: Write<CommentPatch>) -> HandlerResult {
    write
        .run(async |tx, patch| comment::update(tx, &comment, patch).await)
        .await
}

/// Move your own comment, or any comment as an admin in person, to the trash for
/// 30 days.
///
/// An admin's `agent` token cannot delete another user's comment. A trashed
/// comment leaves its issue and the search, and `GET /comments/{comment}` still
/// shows its text to every member. After 30 days Topos erases it with its earlier
/// texts. The change log never stores comment text.
#[utoipa::path(delete, path = "/comments/{comment}", operation_id = "delete_comment",
    tag = "comments",
    extensions(("x-topos-conflicts" = json!(["in_trash"]))),
    responses((status = 204)))]
async fn trash(Path(comment): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| comment::trash(tx, &comment).await)
        .await
}

/// Restore a trashed comment. Whoever may delete it may restore it.
#[utoipa::path(post, path = "/comments/{comment}/restore", operation_id = "restore_comment",
    tag = "comments",
    extensions(("x-topos-conflicts" = json!(["in_trash"]))),
    responses((status = 200, body = Comment)))]
async fn restore(Path(comment): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| comment::restore(tx, &comment).await)
        .await
}

/// List the replaced texts of a comment, newest first.
#[utoipa::path(get, path = "/comments/{comment}/versions", operation_id = "list_comment_versions",
    tag = "comments", responses((status = 200, body = Page<CommentVersion>)))]
async fn versions(Path(comment): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.leaving_out(CommentVersion::ONLY_ALONE)
        .run(async |tx, Nothing {}| comment::versions(tx, &comment).await)
        .await
}

/// Get one replaced text of a comment.
///
/// Patch `body` with it to put it back.
#[utoipa::path(get, path = "/comments/{comment}/versions/{version}",
    operation_id = "get_comment_version", tag = "comments",
    responses((status = 200, body = CommentVersion)))]
async fn version(Path((comment, version)): Path<(Ref, Ref)>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| comment::version(tx, &comment, &version).await)
        .await
}
