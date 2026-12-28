use crate::store::label;
use axum::extract::Path;
use topos_api::{Label, LabelPatch, NewLabel, Page, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, delete))
}

/// List workspace labels by name (shared across all teams).
#[utoipa::path(get, path = "/labels", operation_id = "list_labels", tag = "labels",
    responses((status = 200, body = Page<Label>)))]
async fn list(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| label::list(tx).await).await
}

/// Create a label.
#[utoipa::path(post, path = "/labels", operation_id = "create_label", tag = "labels",
    request_body = NewLabel,
    extensions(("x-topos-conflicts" = json!(["name_taken", "id_taken"]))),
    responses((status = 201, body = Label)))]
async fn create(write: Write<NewLabel>) -> HandlerResult {
    write
        .run(async |tx, new| label::create(tx, new).await)
        .await
}

/// Get a label.
#[utoipa::path(get, path = "/labels/{label}", operation_id = "get_label", tag = "labels",
    responses((status = 200, body = Label)))]
async fn get(Path(label): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| label::get(tx, &label).await)
        .await
}

/// Update a label's name or color.
#[utoipa::path(patch, path = "/labels/{label}", operation_id = "update_label", tag = "labels",
    request_body = LabelPatch,
    extensions(("x-topos-conflicts" = json!(["name_taken", "value_changed"]))),
    responses((status = 200, body = Label)))]
async fn update(Path(label): Path<Ref>, write: Write<LabelPatch>) -> HandlerResult {
    write
        .run(async |tx, patch| label::update(tx, &label, patch).await)
        .await
}

/// Delete a label and remove it from all issues.
#[utoipa::path(delete, path = "/labels/{label}", operation_id = "delete_label", tag = "labels",
    responses((status = 204)))]
async fn delete(Path(label): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| label::delete(tx, &label).await)
        .await
}
