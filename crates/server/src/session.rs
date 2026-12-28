use std::sync::Arc;

use crate::store::Session;
use axum::extract::{FromRequest, Request};
use axum::http::{HeaderMap, HeaderValue, Method, header};
use serde::Serialize;
use serde::de::DeserializeOwned;
use topos_api::{Problem, ProblemType};

use crate::App;
use crate::middleware::{ApiError, RequestContext, context, limited};
use crate::request::{ApiResponse, input, text_header};

/// `__Host-` restricts the cookie to HTTPS (or localhost) and this exact host.
const COOKIE: &str = "__Host-topos_session";

/// Unauthenticated extractor rate-limited by client IP.
pub struct Anonymous<B> {
    pub input: B,
    pub app: App,
    pub context: Arc<RequestContext>,
    success: u16,
}

/// Authenticated browser-session extractor outside any workspace.
pub struct SignedIn<B> {
    pub input: B,
    pub session: Session,
    pub app: App,
    /// Path of the collection that gets the new object.
    pub location: Option<String>,
    success: u16,
}

impl<B> Anonymous<B> {
    pub fn reply(&self, value: &impl Serialize) -> ApiResponse {
        ApiResponse::outside(self.success, value)
    }
}

impl<B> SignedIn<B> {
    pub fn reply(&self, value: &impl Serialize) -> ApiResponse {
        ApiResponse::outside(self.success, value)
    }
}

impl<B: DeserializeOwned> FromRequest<App> for Anonymous<B> {
    type Rejection = ApiError;

    async fn from_request(request: Request, app: &App) -> Result<Self, ApiError> {
        let (parts, body) = request.into_parts();
        let context = context(&parts).clone();
        // Without an address, all callers share one bucket.
        limited(&parts, &app.anonymous_limiter, &context.client_address)?;
        let input = input(&parts, body, app).await?;
        Ok(Self {
            input: input.value,
            app: app.clone(),
            context,
            success: input.success,
        })
    }
}

impl<B: DeserializeOwned> FromRequest<App> for SignedIn<B> {
    type Rejection = ApiError;

    async fn from_request(request: Request, app: &App) -> Result<Self, ApiError> {
        let (parts, body) = request.into_parts();
        let secret = match secret(&parts.method, &parts.headers)? {
            Some(secret) => secret,
            None if parts.headers.contains_key(header::AUTHORIZATION) => {
                let detail = "This needs a person in a browser, and no token can do it.";
                return Err(Problem::new(ProblemType::Forbidden, detail).into());
            }
            None => return Err(Problem::new(ProblemType::Unauthenticated, "Sign in first.").into()),
        };
        let session = app.store.authenticate_session(secret).await?;
        let context = context(&parts);
        context.set_caller(session.attribution());
        limited(&parts, &app.limiter, &session.id())?;
        let input = input(&parts, body, app).await?;
        Ok(Self {
            input: input.value,
            session: session.in_request(context.request_id),
            app: app.clone(),
            location: input.location,
            success: input.success,
        })
    }
}

/// Extract the session cookie and enforce CSRF via `Sec-Fetch-Site`.
///
/// Accepts `same-origin` for all methods and `none` (direct URL, bookmark, or
/// external link such as a file link) for safe methods only.
pub fn secret<'a>(method: &Method, headers: &'a HeaderMap) -> Result<Option<&'a str>, Problem> {
    let cookies = headers.get_all(header::COOKIE).iter();
    let mut cookies = cookies
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='));
    let Some((_, secret)) = cookies.find(|(name, _)| *name == COOKIE) else {
        return Ok(None);
    };
    let counts = match text_header(headers, "Sec-Fetch-Site")? {
        Some("same-origin") => true,
        Some("none") => method.is_safe(),
        _ => false,
    };
    if !counts {
        let detail = "A session counts only for Topos's own page. A program needs a token.";
        return Err(Problem::new(ProblemType::Forbidden, detail));
    }
    Ok(Some(secret))
}

/// Build a `Set-Cookie` header (clears cookie when `secret` is empty; 400 days is the browser max; server enforces expiry).
pub fn cookie(secret: &str) -> HeaderValue {
    let age = if secret.is_empty() {
        0
    } else {
        400 * 24 * 3600
    };
    let cookie =
        format!("{COOKIE}={secret}; Path=/; Max-Age={age}; Secure; HttpOnly; SameSite=Strict");
    HeaderValue::from_str(&cookie).expect("a secret is ASCII")
}
