use std::path::Path;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse as _, Redirect, Response};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

/// Browsers ask for `/favicon.ico` before the program links the hashed icon.
const ICON: &[u8] = include_bytes!("../../web/assets/favicon.svg");

/// Endings of static files. No route of the browser code ends in one.
const FILES: &[&str] = &[
    "css",
    "gif",
    "ico",
    "jpg",
    "js",
    "json",
    "map",
    "png",
    "svg",
    "txt",
    "wasm",
    "webmanifest",
    "woff2",
    "xml",
];

/// Serve immutable hashed `/assets/` and the icon, and fall back all other paths to `index.html`.
///
/// Missing assets return 404 rather than `index.html` so stale tabs after a deploy
/// do not receive HTML for a missing script or WASM file.
pub fn browser(dir: &Path) -> Router {
    let assets = ServeDir::new(dir.join("assets"))
        .append_index_html_on_directories(false)
        .precompressed_br();
    let page = ServeFile::new(dir.join("index.html")).precompressed_br();
    Router::new()
        .nest_service("/assets", assets)
        .layer(cache("public, max-age=31536000, immutable"))
        .merge(
            Router::new()
                .fallback_service(page)
                .layer(from_fn(root_files))
                .layer(cache("no-cache"))
                .layer(SetResponseHeaderLayer::overriding(
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(POLICY),
                )),
        )
}

async fn root_files(request: Request, next: Next) -> Response {
    match request.uri().path() {
        "/favicon.svg" => ([(header::CONTENT_TYPE, "image/svg+xml")], ICON).into_response(),
        "/favicon.ico" => Redirect::temporary("/favicon.svg").into_response(),
        path if is_file(path) => StatusCode::NOT_FOUND.into_response(),
        _ => next.run(request).await,
    }
}

fn is_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    ending.is_some_and(|ending| FILES.iter().any(|file| file.eq_ignore_ascii_case(ending)))
}

/// Disallows arbitrary eval (so Dioxus `eval` will not work); `unsafe-inline` styles
/// are required for row positioning attributes.
const POLICY: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn cache(value: &'static str) -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::overriding(header::CACHE_CONTROL, HeaderValue::from_static(value))
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use tower::ServiceExt as _;

    use super::*;

    #[tokio::test]
    async fn a_missing_file_is_not_the_page_and_the_icon_is_an_image() {
        let app = Router::new()
            .fallback(|| async { "page" })
            .layer(from_fn(root_files));
        for (path, status) in [
            ("/favicon.svg", 200),
            ("/favicon.ico", 307),
            ("/site.webmanifest", 404),
            ("/lab/old.JS", 404),
            ("/", 200),
            ("/lab/issue/TOPOS-12", 200),
            ("/lab/settings/people/ann.b", 200),
            ("/lab.css/issues", 200),
            ("/lab/issues?filter=app.js", 200),
        ] {
            let request = Request::get(path).body(Body::empty()).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status, "{path}");
            let kind = response.headers().get(header::CONTENT_TYPE);
            let is_icon = kind.is_some_and(|kind| kind == "image/svg+xml");
            assert_eq!(is_icon, path == "/favicon.svg", "{path}");
        }
    }
}
