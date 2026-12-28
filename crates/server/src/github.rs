use crate::store::{Caller, github};
use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, FromRequestParts as _, Path, Request};
use topos_api::{GitHub, GitHubDeliveryResult, GitHubEvent, Problem, ProblemType};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::middleware::{ApiError, RequestContext, request_id};
use crate::request::{
    ApiResponse, HandlerResult, Nothing, Read, Write, in_time, input, read_body, text_header,
};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(get, connect, disconnect))
        .routes(routes!(hear))
}

/// Return GitHub connection status and webhook URL.
#[utoipa::path(get, path = "/integrations/github", operation_id = "getGitHub", tag = "github",
    responses((status = 200, body = GitHub)))]
async fn get(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| github::get(tx).await).await
}

/// Connect GitHub or rotate the webhook secret. Admin only.
///
/// The response is the only time `secret` is returned; rotating invalidates the
/// previous secret. Configure a GitHub webhook with `url`, `secret`, content type
/// `application/json`, and the "Pull requests" event (one per organization, or
/// one per repository on a personal account). Matching pull requests link and
/// transition issues according to `receiveGitHubEvent`.
#[utoipa::path(put, path = "/integrations/github", operation_id = "connectGitHub", tag = "github",
    security(("admin" = [])),
    responses((status = 200, body = GitHub)))]
async fn connect(write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| {
            let by = tx.admin()?;
            github::connect(tx, &by).await
        })
        .await
}

/// Disconnect GitHub and reject subsequent webhook deliveries. Admin only.
#[utoipa::path(delete, path = "/integrations/github", operation_id = "disconnectGitHub", tag = "github",
    security(("admin" = [])),
    responses((status = 204)))]
async fn disconnect(write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| {
            let by = tx.admin()?;
            github::disconnect(tx, &by).await
        })
        .await
}

/// Receive a signed GitHub pull request webhook.
///
/// Authenticated only by `X-Hub-Signature-256`; invalid signatures and unknown
/// workspaces both return 401.
///
/// Matches current or former issue keys (case-insensitive) in the PR title or
/// branch name. Descriptions, comments, commits, and fork PRs are ignored.
///
/// Moves issues forward only when the PR state changes or newly names an issue:
/// draft moves to the team's first `started` status; open moves to the first
/// `review` status (or first `started` if none); merged moves to the first
/// `completed` status if no other linked PR is draft or open. Closing without
/// merge and trashed issues do not move. Manual status changes stay until the PR
/// state changes again; closed issues stay closed.
///
/// Links show PR state and title unless manually titled. Removing a key from the
/// title drops auto-created links; manually added links stay and do not move
/// issues. Manually removed links are not recreated until the PR names the issue
/// again.
///
/// Duplicate or out-of-order deliveries are harmless. Each event carries full PR
/// state, so later events recover missed ones; redeliver a lost merge from GitHub.
#[utoipa::path(post, path = "/webhooks/github/{workspaceSlug}", operation_id = "receiveGitHubEvent",
    tag = "github", security(("github" = [])), request_body = GitHubEvent,
    responses((status = 200, body = GitHubDeliveryResult)))]
async fn hear(signed: Signed) -> HandlerResult {
    let Signed { app, caller, event } = signed;
    let limit = app.store.time_to_answer();
    // Detach the write so a 10s GitHub client timeout does not abort it.
    let write = tokio::spawn(async move {
        let write = app
            .store
            .write(&caller, None, 200, async |tx| github::hear(tx, event).await);
        in_time(limit, write).await
    });
    let answer = write.await.map_err(|_| {
        Problem::new(
            ProblemType::Internal,
            "A fault in Topos. Deliver the event again.",
        )
    })?;
    Ok(ApiResponse::from(answer?))
}

/// GitHub webhook payload whose HMAC signature is verified before body parsing.
struct Signed {
    app: App,
    caller: Caller,
    event: GitHubEvent,
}

impl FromRequest<App> for Signed {
    type Rejection = ApiError;

    async fn from_request(request: Request, app: &App) -> Result<Self, ApiError> {
        let (mut parts, body) = request.into_parts();
        let workspace = Path::<String>::from_request_parts(&mut parts, app).await;
        // Strip NUL bytes because Postgres text columns reject them.
        let workspace = workspace.map_or_default(|Path(slug)| slug.replace('\0', ""));
        let signature = text_header(&parts.headers, "X-Hub-Signature-256")?.ok_or_else(|| {
            let detail = "Only GitHub calls this address, and signs each call. Give the webhook \
                          the secret that Topos showed.";
            Problem::new(ProblemType::Unauthenticated, detail)
        })?;
        let body: Bytes = read_body(&parts, body, app).await?;
        let caller = app.store.github_caller(&workspace, signature, &body);
        let caller = caller.await?;
        if let Some(context) = parts.extensions.get::<RequestContext>() {
            context.set_caller(caller.workspace().0, caller.credential());
        }
        let input = input(&parts, Body::from(body), app).await?;
        Ok(Self {
            app: app.clone(),
            caller: caller.in_request(request_id(&parts)),
            event: input.value,
        })
    }
}
