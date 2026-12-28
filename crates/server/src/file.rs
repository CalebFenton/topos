use crate::store::file;
use axum::body::Body;
use axum::extract::{Path, Request};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::map_request;
use axum::response::{IntoResponse as _, Response};
use topos_api::{
    File, FileQuery, NewFile, Problem, ProblemType, Ref, TOPOS_SEQ, TOPOS_WORKSPACE,
    percent_encoded,
};
use tower_http::services::ServeFile;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::disk::TEXT;
use crate::middleware::ApiError;
use crate::request::{HandlerResult, Nothing, Read, Upload, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(content))
        .layer(map_request(name_workspace))
        .routes(routes!(upload))
        .routes(routes!(get, trash))
        .routes(routes!(restore))
}

/// Upload a file (up to 25 MB).
///
/// Send raw bytes as `application/octet-stream` with `Content-Length`, then embed
/// the returned `markdown` in a description or comment. Unreferenced files are
/// deleted after 30 days. Interrupted uploads (including 502 during deploy) leave
/// no file; retry with the same `Idempotency-Key`. Exceeding the per-file limit
/// or the workspace total limit (20 GB by default) returns 413.
#[utoipa::path(post, path = "/files", operation_id = "uploadFile", tag = "files",
    params(NewFile), request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 201, body = File)))]
async fn upload(upload: Upload<NewFile>) -> HandlerResult {
    upload
        .run(async |tx, stored, NewFile { name }| file::create(tx, stored, name).await)
        .await
}

/// Get what Topos knows about a file, also when it is in the trash.
#[utoipa::path(get, path = "/files/{file}", operation_id = "getFile", tag = "files",
    responses((status = 200, body = File)))]
async fn get(Path(file): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| file::metadata(tx, &file).await)
        .await
}

/// Download a file's bytes.
///
/// `Content-Type` is `image/png`, `image/jpeg`, `image/gif`, `image/webp`,
/// `text/plain`, or `application/octet-stream`. Readable by workspace members only.
/// A trashed file returns 404 until somebody restores it.
#[utoipa::path(get, path = "/files/{file}/content", operation_id = "getFileContent",
    tag = "files", params(FileQuery),
    responses(
        (status = 200, description = "The whole file.", content(
            (Vec<u8> = "application/octet-stream"), (Vec<u8> = "image/gif"),
            (Vec<u8> = "image/jpeg"), (Vec<u8> = "image/png"), (Vec<u8> = "image/webp"),
            (Vec<u8> = "text/plain"))),
        (status = 206, description = "The part that `Range` asks for."),
        (status = 304, description = "The file is as `If-Modified-Since` says that you have it.")
    ))]
async fn content(
    Path(file): Path<Ref>,
    method: Method,
    headers: HeaderMap,
    read: Read<FileQuery>,
) -> Result<Response, ApiError> {
    let (file, reply) = read
        .value(async |tx, _| file::readable(tx, &file).await)
        .await?;
    let mut asked = Request::new(Body::empty());
    *asked.method_mut() = method;
    *asked.headers_mut() = headers;
    let mut bytes = ServeFile::new(read.place(file.id));
    let answer = bytes.try_call(asked).await.map_err(|error| {
        tracing::error!(%error, file = %file.id, "a file cannot be read");
        let detail = "Topos cannot read this file now.";
        Problem::new(ProblemType::Unavailable, detail)
    })?;
    if answer.status() == StatusCode::NOT_FOUND {
        tracing::error!(file = %file.id, "the bytes of a file are not on the disk");
        let detail = "Topos knows this file, and its bytes are lost.";
        return Err(Problem::new(ProblemType::NotFound, detail).into());
    }
    let mut response = answer.into_response();
    let headers = response.headers_mut();
    // Override `ServeFile`'s filename-based headers with content-sniffed headers.
    for (name, value) in safe(&file) {
        headers.insert(name, value);
    }
    if let Some(seq) = reply.seq() {
        headers.insert(TOPOS_SEQ, seq.into());
    }
    Ok(response)
}

/// Security headers for same-origin untrusted uploads: block MIME sniffing,
/// sandbox rendered content, force downloads for non-image/non-text types, and
/// require cache revalidation.
fn safe(file: &File) -> [(axum::http::HeaderName, HeaderValue); 5] {
    let is_text = file.content_type == TEXT;
    let shown = is_text || File::is_picture(&file.content_type);
    let how = if shown { "inline" } else { "attachment" };
    let name = percent_encoded(&file.name);
    let kind = if is_text { "; charset=utf-8" } else { "" };
    let value = |text: &str| HeaderValue::from_str(text).expect("it is ASCII");
    [
        (CONTENT_TYPE, value(&format!("{}{kind}", file.content_type))),
        (
            CONTENT_DISPOSITION,
            value(&format!("{how}; filename*=UTF-8''{name}")),
        ),
        (X_CONTENT_TYPE_OPTIONS, value("nosniff")),
        (
            CONTENT_SECURITY_POLICY,
            value("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; sandbox"),
        ),
        (CACHE_CONTROL, value("private, no-cache")),
    ]
}

/// Copy `?workspace=` into `Topos-Workspace` for browser `<img>` and link requests.
async fn name_workspace(mut request: Request) -> Request {
    let query = request.uri().query().unwrap_or_default();
    let query: Vec<(String, String)> = serde_urlencoded::from_str(query).unwrap_or_default();
    let named = query.iter().find(|(name, _)| name == "workspace");
    let named = named.and_then(|(_, slug)| HeaderValue::from_str(slug).ok());
    if let Some(slug) = named {
        request.headers_mut().entry(TOPOS_WORKSPACE).or_insert(slug);
    }
    request
}

/// Move a file you uploaded, or any file as an admin in person, to the trash for
/// 30 days.
///
/// Its bytes are then readable by nobody, and the Markdown that names it stays as
/// it is. The history of each issue that names it says who did this, and
/// `GET /changes` does for a file that no issue names. After 30 days Topos erases
/// the file: its bytes leave disk within two hours and backups after
/// 14 days, and count towards the workspace's limit until then.
#[utoipa::path(delete, path = "/files/{file}", operation_id = "trashFile", tag = "files",
    responses((status = 204)))]
async fn trash(Path(file): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| file::trash(tx, &file).await)
        .await
}

/// Restore a trashed file. Whoever may delete it may restore it.
#[utoipa::path(post, path = "/files/{file}/restore", operation_id = "restoreFile", tag = "files",
    responses((status = 200, body = File)))]
async fn restore(Path(file): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| file::restore(tx, &file).await)
        .await
}
