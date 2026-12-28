use crate::store::view;
use axum::extract::Path;
use topos_api::{NewView, Page, Ref, View, ViewPatch};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, delete))
}

/// List saved views by name.
#[utoipa::path(get, path = "/views", operation_id = "list_views", tag = "views",
    responses((status = 200, body = Page<View>)))]
async fn list(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| view::list(tx).await).await
}

/// Create a saved view. Invalid filters return 422 with suggested candidates.
#[utoipa::path(post, path = "/views", operation_id = "create_view", tag = "views",
    request_body = NewView,
    extensions(("x-topos-conflicts" = json!(["name_taken", "id_taken"]))),
    responses((status = 201, body = View)))]
async fn create(write: Write<NewView>) -> HandlerResult {
    write.run(async |tx, new| view::create(tx, new).await).await
}

/// Get a saved view.
#[utoipa::path(get, path = "/views/{view}", operation_id = "get_view", tag = "views",
    responses((status = 200, body = View)))]
async fn get(Path(view): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| view::get(tx, &view).await)
        .await
}

/// Update a workspace-wide saved view.
#[utoipa::path(patch, path = "/views/{view}", operation_id = "update_view", tag = "views",
    request_body = ViewPatch,
    extensions(("x-topos-conflicts" = json!(["name_taken", "value_changed"]))),
    responses((status = 200, body = View)))]
async fn update(Path(view): Path<Ref>, write: Write<ViewPatch>) -> HandlerResult {
    write
        .run(async |tx, patch| view::update(tx, &view, patch).await)
        .await
}

/// Delete a workspace-wide saved view.
#[utoipa::path(delete, path = "/views/{view}", operation_id = "delete_view", tag = "views",
    responses((status = 204)))]
async fn delete(Path(view): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| view::delete(tx, &view).await)
        .await
}
