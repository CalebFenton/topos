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
mod import;
mod invitation;
mod issue;
mod label;
mod link;
mod mail;
mod milestone;
mod model;
mod notification;
mod outer;
mod page;
mod project;
mod request;
mod schedule;
mod search;
mod session;
mod status;
mod sync;
mod team;
mod token;
mod user;
mod view;
mod workspace;

use std::net::IpAddr;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::{Router, middleware};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use topos_store::Store;
use utoipa::OpenApi as _;
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

use crate::contract::Contract;
pub use crate::disk::{Disk, Most};
pub use crate::mail::Mail;
pub use crate::model::Model;
pub use crate::notification::mail_unread;
pub use crate::schedule::keep_time;
pub use crate::search::read_issues;

#[derive(Clone)]
pub struct App {
    store: Store,
    model: Model,
    mail: Mail,
    contract: Arc<Contract>,
    disk: Disk,
    /// Per-token and per-session rate limiter.
    limiter: Arc<DefaultKeyedRateLimiter<Uuid>>,
    /// Per-IP rate limiter for unauthenticated requests.
    strangers: Arc<DefaultKeyedRateLimiter<Option<IpAddr>>>,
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
#[openapi(info(
    title = "Topos",
    version = "1",
    license(name = "Not licensed"),
    description = "An issue tracker for people and their coding agents."
))]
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
                .merge(import::routes())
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
                .merge(token::routes())
                .merge(user::routes())
                .merge(view::routes())
                .merge(workspace::routes()),
        )
}

pub fn document() -> Value {
    document::publish(document::finish(api().into_openapi()))
}

pub fn router(
    store: Store,
    model: Model,
    mail: Mail,
    disk: Disk,
    limits: Limits,
    web: &Path,
    stopping: CancellationToken,
) -> Router {
    let (routes, openapi) = api().split_for_parts();
    let app = App {
        store,
        model,
        mail,
        disk,
        contract: Arc::new(Contract::new(document::finish(openapi))),
        limiter: Arc::new(RateLimiter::keyed(
            Quota::per_second(limits.per_second).allow_burst(limits.burst),
        )),
        strangers: Arc::new(RateLimiter::keyed(Quota::per_minute(limits.sign_ins))),
        stopping,
    };
    tokio::spawn(schedule::forget_callers(app.clone()));
    let unknown = Router::new().fallback(async || StatusCode::NOT_FOUND);
    routes
        .with_state(app)
        .nest("/api", unknown)
        .merge(page::browser(web))
        .layer(middleware::from_fn(outer::wrap))
}
