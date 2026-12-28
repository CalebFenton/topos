//! Notes each error that a test meets and `docs/openapi.json` does not have.

use std::sync::{Arc, Mutex, OnceLock};

use axum::body::{Body, to_bytes};
use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::Value;

#[derive(Clone, Default)]
pub struct Undocumented(Arc<Mutex<Vec<String>>>);

fn document() -> &'static Value {
    static DOCUMENT: OnceLock<Value> = OnceLock::new();
    DOCUMENT.get_or_init(topos_server::document)
}

pub async fn note(State(found): State<Undocumented>, request: Request, next: Next) -> Response {
    let method = request.method().as_str().to_lowercase();
    let method = if method == "head" { "get" } else { &method };
    let route = request.extensions().get::<MatchedPath>();
    let route = route.map(|route| route.as_str().to_owned());
    // No path, a method that the path does not have, or a path that is not published.
    let operation = route.as_ref().and_then(|route| {
        let operation = &document()["paths"][route][method];
        (!operation.is_null()).then_some(operation)
    });
    let response = next.run(request).await;
    let Some(operation) = operation.filter(|_| response.status().as_u16() >= 400) else {
        return response;
    };
    let status = response.status();
    let name = operation["operationId"].as_str().unwrap();
    let add = |what: String| found.0.lock().unwrap().push(format!("{name}: {what}"));
    if operation["responses"][status.as_str()].is_null() {
        add(status.to_string());
    }
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, usize::MAX).await.unwrap();
    if status == 409 {
        let problem: Value = serde_json::from_slice(&body).unwrap();
        let mut known = operation["x-topos-conflicts"]
            .as_array()
            .into_iter()
            .flatten();
        if !known.any(|known| *known == problem["reason"]) {
            add(format!("the conflict {}", problem["reason"]));
        }
    }
    Response::from_parts(parts, Body::from(body))
}

impl Undocumented {
    /// Fails the test at its end, unless it fails already.
    pub fn assert_none(&self) {
        let found = self.0.lock().unwrap();
        assert!(
            found.is_empty() || std::thread::panicking(),
            "answers that docs/openapi.json does not have: {found:?}"
        );
    }
}
