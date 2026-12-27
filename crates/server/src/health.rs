use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use topos_api::{Code, Problem};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::outer::Refusal;

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(alive))
        .routes(routes!(ready))
}

pub fn document_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new().routes(routes!(document))
}

/// Return 200 if the process is alive.
#[utoipa::path(get, path = "/healthz", operation_id = "alive", tag = "health", security(()),
    responses((status = 200, description = "`build` names the build that runs.")))]
async fn alive() -> Response {
    // Set at compile time by the deploy build.
    json_answer(&json!({ "build": option_env!("TOPOS_BUILD").unwrap_or("dev") }))
}

/// Return 200 if Topos can serve requests.
#[utoipa::path(get, path = "/readyz", operation_id = "ready", tag = "health", security(()),
    responses((status = 200, description = "It can.")))]
async fn ready(State(app): State<App>) -> Result<Response, Refusal> {
    let checked = if app.stopping.is_cancelled() {
        Err("the server is stopping".to_owned())
    } else {
        app.store.ready().await
    };
    checked.map_err(|reason| Problem::new(Code::Unavailable, format!("Not ready: {reason}.")))?;
    Ok(json_answer(&json!({})))
}

/// Return this OpenAPI document.
#[utoipa::path(get, path = "/openapi.json", operation_id = "document", tag = "health",
    security(()), responses((status = 200, description = "OpenAPI 3.1")))]
async fn document(State(app): State<App>) -> Response {
    json_answer(app.contract.document())
}

fn json_answer(value: &serde_json::Value) -> Response {
    let json = [(header::CONTENT_TYPE, "application/json")];
    (StatusCode::OK, json, value.to_string()).into_response()
}
