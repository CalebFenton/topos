mod account;
mod change;
mod comment;
mod contract;
mod cycle;
mod disk;
mod document;
mod favorite;
mod file;
mod github;
mod health;
mod invitation;
mod issue;
mod label;
mod link;
mod mail;
mod middleware;
mod milestone;
mod model;
mod notification;
mod page;
mod project;
mod request;
mod schedule;
mod search;
mod session;
mod status;
pub mod store;
mod sync;
mod team;
mod telemetry;
mod token;
mod user;
mod view;
mod workspace;

use std::net::IpAddr;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;

use crate::store::Store;
use axum::Router;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use governor::Quota;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use utoipa::OpenApi as _;
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

use crate::contract::Contract;
pub use crate::disk::{Disk, StorageLimits};
pub use crate::mail::Mail;
use crate::middleware::{Observer, RateLimiter};
pub use crate::model::Model;
pub use crate::notification::mail_unread;
pub use crate::schedule::keep_time;
pub use crate::search::read_issues;
use crate::telemetry::Telemetry;

#[derive(Clone)]
pub struct App {
    store: Store,
    model: Model,
    mail: Mail,
    contract: Arc<Contract>,
    disk: Disk,
    telemetry: Telemetry,
    /// Per-token and per-session rate limiter.
    limiter: Arc<RateLimiter<Uuid>>,
    /// Per-IP rate limiter for unauthenticated requests.
    anonymous_limiter: Arc<RateLimiter<Option<IpAddr>>>,
    /// Cancelled on shutdown to end long-polling and streaming requests.
    stopping: CancellationToken,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Authenticated requests per second and burst, per token or session.
    pub per_second: NonZeroU32,
    pub burst: NonZeroU32,
    /// Unauthenticated sign-in requests per minute, per IP address.
    pub sign_ins: NonZeroU32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_second: NonZeroU32::new(50).expect("50 is not 0"),
            burst: NonZeroU32::new(200).expect("200 is not 0"),
            sign_ins: NonZeroU32::new(10).expect("10 is not 0"),
        }
    }
}

#[derive(utoipa::OpenApi)]
#[openapi(
    version = "3.2.0",
    info(
        title = "Topos",
        version = "1",
        license(name = "MIT", identifier = "MIT"),
        description = "An issue tracker for people and their coding agents. `docs/api.md` has \
            what all operations share: credentials, handles, errors, filters, and safe retries."
    ),
    servers((url = "/", description = "The server that this document comes from.")),
    tags(
        (name = "issues", summary = "Issues",
            description = "Create, read, change, relate, merge, and trash issues, one or up to 50 \
                at a time."),
        (name = "comments", summary = "Comments",
            description = "What people and agents write under an issue, with the earlier texts."),
        (name = "links", summary = "Links",
            description = "Web addresses of an issue, such as pull requests, whose state Topos \
                shows."),
        (name = "files", summary = "Files",
            description = "Upload files, and name them in a description or a comment."),
        (name = "search", summary = "Search",
            description = "Find issues by their words and by their meaning. Search before you \
                create an issue."),
        (name = "inbox", summary = "Inbox",
            description = "What waits for a person, and which issues they follow."),
        (name = "favorites", summary = "Favorites",
            description = "The bookmarks of one person, which nobody else sees."),
        (name = "teams", summary = "Teams",
            description = "A team has the prefix of its issue keys, its statuses, and its cycles."),
        (name = "statuses", summary = "Statuses",
            description = "The steps that the issues of a team go through."),
        (name = "labels", summary = "Labels",
            description = "Labels that all teams share."),
        (name = "cycles", summary = "Cycles",
            description = "The time boxes of a team, which Topos starts and closes by itself."),
        (name = "projects", summary = "Projects",
            description = "Work with a goal, of one team or more."),
        (name = "milestones", summary = "Milestones",
            description = "The stages of a project."),
        (name = "views", summary = "Views",
            description = "Saved filters of the issue list, which the whole workspace shares."),
        (name = "workspace", summary = "Workspace",
            description = "The workspace of the credential, and who the caller is in it."),
        (name = "users", summary = "Users",
            description = "The members of the workspace, and those who left."),
        (name = "invitations", summary = "Invitations",
            description = "Ask people to join the workspace. For admins."),
        (name = "tokens", summary = "Tokens",
            description = "Your own API tokens. Only a browser session makes one."),
        (name = "github", summary = "GitHub",
            description = "Pull requests that name an issue link to it and move it forward."),
        (name = "changes", summary = "Changes",
            description = "The log of every change in the workspace, in order, to follow or to \
                read again."),
        (name = "service", summary = "Service",
            description = "Probes for operators, and this document. They ask for no credential."),
        (name = "sign-in", summary = "Sign-in",
            description = "Start and end a browser session with a code that comes by mail."),
        (name = "account", summary = "Account",
            description = "The workspaces of the person who is signed in, and their invitations."),
        (name = "read-marks", summary = "Read marks",
            description = "A person says that they read the present text of an issue. No token can \
                say so."),
        (name = "token-creation", summary = "Token creation",
            description = "A person makes a token. No token can make another.")
    )
)]
struct Info;

/// Register all routes and include them in the OpenAPI document.
fn api() -> OpenApiRouter<App> {
    OpenApiRouter::with_openapi(Info::openapi())
        .merge(health::routes())
        .nest(
            "/api/v1",
            OpenApiRouter::new()
                .merge(health::document_routes())
                .merge(account::routes())
                .merge(change::routes())
                .merge(comment::routes())
                .merge(cycle::routes())
                .merge(favorite::routes())
                .merge(file::routes())
                .merge(github::routes())
                .merge(notification::routes())
                .merge(invitation::routes())
                .merge(issue::routes())
                .merge(label::routes())
                .merge(link::routes())
                .merge(milestone::routes())
                .merge(project::routes())
                .merge(search::routes())
                .merge(status::routes())
                .merge(sync::routes())
                .merge(team::routes())
                .merge(telemetry::routes())
                .merge(token::routes())
                .merge(user::routes())
                .merge(view::routes())
                .merge(workspace::routes()),
        )
}

pub fn document() -> Value {
    document::publish(document::finish(api().into_openapi()))
}

/// The server, and the task that writes its telemetry. That one ends after the last request, when
/// the router is gone and everything is written.
pub fn router(
    store: Store,
    model: Model,
    mail: Mail,
    disk: Disk,
    limits: Limits,
    web: &Path,
    stopping: CancellationToken,
) -> (Router, impl Future<Output = ()> + Send + 'static) {
    let (telemetry, queue) = Telemetry::new(telemetry::WAITING);
    let writer = queue.write_to(store.clone());
    let (routes, openapi) = api().split_for_parts();
    let observer = Observer {
        contract: Arc::new(Contract::new(document::finish(openapi))),
        telemetry: telemetry.clone(),
    };
    let state = App {
        store,
        model,
        mail,
        disk,
        telemetry,
        contract: observer.contract.clone(),
        limiter: Arc::new(limiter(
            Quota::per_second(limits.per_second).allow_burst(limits.burst),
        )),
        anonymous_limiter: Arc::new(limiter(Quota::per_minute(limits.sign_ins))),
        stopping,
    };
    tokio::spawn(schedule::forget_callers(state.clone()));
    let unknown = Router::new().fallback(async || StatusCode::NOT_FOUND);
    let app = routes
        .route_layer(from_fn_with_state(state.clone(), middleware::negotiate))
        .with_state(state)
        .nest("/api", unknown)
        .merge(page::browser(web))
        .layer(from_fn_with_state(observer, middleware::wrap));
    (app, writer)
}

fn limiter<K: std::hash::Hash + Eq + Clone>(quota: Quota) -> RateLimiter<K> {
    governor::RateLimiter::keyed(quota).with_middleware()
}
