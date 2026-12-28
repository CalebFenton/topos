use crate::store::favorite::{self, Target};
use axum::extract::Path;
use topos_api::{Favorite, Page, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(add_view, remove_view))
        .routes(routes!(add_project, remove_project))
        .routes(routes!(add_issue, remove_issue))
}

/// List your favorites, oldest first.
///
/// Favorites are private to each user and do not appear in the change log.
/// Adding an existing favorite or removing an absent one is a no-op. Favorites
/// are deleted when their target object is deleted.
#[utoipa::path(get, path = "/favorites", operation_id = "list_favorites", tag = "favorites",
    responses((status = 200, body = Page<Favorite>)))]
async fn list(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| favorite::list(tx).await)
        .await
}

async fn add(write: Write<Nothing>, target: &Target) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| favorite::add(tx, target).await)
        .await
}

async fn remove(write: Write<Nothing>, target: &Target) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| favorite::remove(tx, target).await)
        .await
}

/// Favorite a view.
#[utoipa::path(put, path = "/favorites/views/{view}", operation_id = "add_favorite_view",
    tag = "favorites", responses((status = 200, body = Favorite)))]
async fn add_view(Path(view): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    add(write, &Target::View(view)).await
}

/// Unfavorite a view.
#[utoipa::path(delete, path = "/favorites/views/{view}", operation_id = "remove_favorite_view",
    tag = "favorites", responses((status = 204)))]
async fn remove_view(Path(view): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    remove(write, &Target::View(view)).await
}

/// Favorite a project.
#[utoipa::path(put, path = "/favorites/projects/{project}", operation_id = "add_favorite_project",
    tag = "favorites", responses((status = 200, body = Favorite)))]
async fn add_project(Path(project): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    add(write, &Target::Project(project)).await
}

/// Unfavorite a project.
#[utoipa::path(delete, path = "/favorites/projects/{project}",
    operation_id = "remove_favorite_project", tag = "favorites", responses((status = 204)))]
async fn remove_project(Path(project): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    remove(write, &Target::Project(project)).await
}

/// Favorite an issue.
#[utoipa::path(put, path = "/favorites/issues/{issue}", operation_id = "add_favorite_issue",
    tag = "favorites", responses((status = 200, body = Favorite)))]
async fn add_issue(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    add(write, &Target::Issue(issue)).await
}

/// Unfavorite an issue.
#[utoipa::path(delete, path = "/favorites/issues/{issue}", operation_id = "remove_favorite_issue",
    tag = "favorites", responses((status = 204)))]
async fn remove_issue(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    remove(write, &Target::Issue(issue)).await
}
