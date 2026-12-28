use crate::store::token;
use axum::extract::Path;
use topos_api::{NewToken, Page, Ref, Token};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{Answer, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(delete))
}

/// List your tokens in this workspace, by name.
#[utoipa::path(get, path = "/tokens", operation_id = "list_tokens", tag = "tokens",
    responses((status = 200, body = Page<Token>)))]
async fn list(read: Read<Nothing>) -> Answer {
    read.run(async |tx, Nothing {}| token::list(tx).await).await
}

/// Create a personal or agent token. Browser session only.
///
/// Tokens cannot create tokens. The response is the only time `secret` is returned;
/// if lost, revoke the token and create a new one.
#[utoipa::path(post, path = "/tokens", operation_id = "create_token", tag = "tokens",
    security(("browser" = [])),
    request_body = NewToken, responses((status = 201, body = Token)))]
async fn create(write: Write<NewToken>) -> Answer {
    write
        .run(async |tx, new| {
            let by = tx.person()?;
            token::create(tx, &by, new).await
        })
        .await
}

/// Revoke one of your own tokens.
///
/// `me` refers to the calling token, which is the only token an `agent` token can revoke.
#[utoipa::path(delete, path = "/tokens/{token}", operation_id = "delete_token", tag = "tokens",
    responses((status = 204)))]
async fn delete(Path(token): Path<Ref>, write: Write<Nothing>) -> Answer {
    write
        .run(async |tx, Nothing {}| token::delete(tx, &token).await)
        .await
}
