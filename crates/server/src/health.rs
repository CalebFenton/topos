use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use topos_api::{Problem, ProblemType};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::middleware::ApiError;

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(alive))
        .routes(routes!(ready))
}

pub fn document_routes() -> OpenApiRouter<App> {
    OpenApiRouter::new().routes(routes!(document))
}

/// Commit that the server was built from, which the deploy build sets at compile time.
pub const BUILD: &str = match option_env!("TOPOS_BUILD") {
    Some(commit) => commit,
    None => "dev",
};

#[derive(Serialize, ToSchema)]
struct Health {
    /// `ok`: the process answers.
    status: &'static str,
    /// Commit that the server was built from, or `dev`.
    build: &'static str,
}

#[derive(Serialize, ToSchema)]
struct Readiness {
    /// `ready`. A server that is not ready answers with a problem.
    status: &'static str,
}

/// Say that the process is alive, and which build it is.
///
/// Looks at nothing else: a database that is down makes a server unready, and does not make it
/// need a restart.
#[utoipa::path(get, path = "/health", operation_id = "getHealth", tag = "service", security(()),
    responses((status = 200, body = Health)))]
async fn alive() -> Response {
    no_store(&Health {
        status: "ok",
        build: BUILD,
    })
}

/// Say whether Topos can serve requests now.
///
/// It can when the database answers and has every migration of this build, and changes are heard.
#[utoipa::path(get, path = "/ready", operation_id = "getReadiness", tag = "service", security(()),
    responses((status = 200, body = Readiness)))]
async fn ready(State(app): State<App>) -> Result<Response, ApiError> {
    let checked = if app.stopping.is_cancelled() {
        Err("the server is stopping".to_owned())
    } else {
        app.store.ready().await
    };
    checked.map_err(|reason| {
        Problem::new(ProblemType::Unavailable, format!("Not ready: {reason}."))
    })?;
    Ok(no_store(&Readiness { status: "ready" }))
}

/// Get this OpenAPI document.
#[utoipa::path(get, path = "/openapi.json", operation_id = "getOpenApiDocument", tag = "service",
    security(()), responses((status = 200, description = "OpenAPI 3.2", body = Object)))]
async fn document(State(app): State<App>) -> Response {
    no_store(app.contract.document())
}

fn no_store(value: &impl Serialize) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    let body = serde_json::to_vec(value).expect("it serializes to JSON");
    (headers, body).into_response()
}
