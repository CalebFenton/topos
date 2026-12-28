use crate::store::file::Stored;
use crate::store::{Error, WriteTx};
use axum::extract::{FromRequest, Request};
use axum::http::{HeaderMap, header};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use topos_api::{Problem, ProblemType};

use super::{
    Checked, HandlerResult, Write, authenticate, check_media_type, collection, matched, retry,
    text_header,
};
use crate::App;
use crate::contract::{Query, decode_query};
use crate::middleware::ApiError;

/// Write extractor that streams the file body to disk before opening a database transaction.
pub struct Upload<Q> {
    write: Write<Q>,
    /// Storage result or deferred quota error (surfaced only if no idempotency replay matches).
    stored: Result<Stored, Problem>,
}

impl<Q> Upload<Q> {
    /// Run `work` and delete the uploaded file immediately if it gets no row (replay or 4xx).
    pub async fn run<T: Serialize>(
        self,
        work: impl AsyncFnOnce(&mut WriteTx, &Stored, Q) -> Result<T, Error>,
    ) -> HandlerResult {
        let Self { write, stored } = self;
        let disk = write.request.app.disk.clone();
        let workspace = write.request.caller.workspace();
        let id = stored.as_ref().ok().map(|stored| stored.id);
        let answer = write
            .run(async |tx, input| work(tx, &stored?, input).await)
            .await;
        // Leave the file on 5xx because the row may have committed; `sweep` handles it.
        let unused = match &answer {
            Ok(reply) => reply.replayed,
            Err(ApiError(problem)) => problem.status < 500,
        };
        if let Some(id) = id.filter(|_| unused) {
            disk.erase(workspace, id).await;
        }
        answer
    }
}

impl<Q: DeserializeOwned + Send> FromRequest<App> for Upload<Q> {
    type Rejection = ApiError;

    /// Validate auth, query, media type, and `Content-Length` before reading the body.
    async fn from_request(request: Request, app: &App) -> Result<Self, ApiError> {
        let (parts, body) = request.into_parts();
        let caller = authenticate(&parts, app).await?;
        caller.may_write()?;
        let operation = app.contract.operation(&parts.method, matched(&parts));
        let Query {
            input: query,
            fields,
            dry_run,
        } = operation.query(parts.uri.query().unwrap_or_default())?;
        let input = decode_query(query.clone())?;
        check_media_type(&parts.headers, "application/octet-stream")?;
        let length = length(&parts.headers, app.disk.limits.per_file)?;
        let received = app.disk.receive(caller.workspace(), length, body);
        let (stored, hash) = received.await?;
        let write = Write {
            input,
            query: Value::Null,
            success: operation.success(),
            location: collection(operation, &parts),
            retry: retry(&parts, &query, &hash)?,
            dry_run,
            request: Checked {
                app: app.clone(),
                caller,
                fields,
                headers: parts.headers,
            },
            leave_out: &[],
        };
        Ok(Self { write, stored })
    }
}

/// Require explicit `Content-Length` so truncated or proxy-retried bodies cannot pass as complete.
fn length(headers: &HeaderMap, most: u64) -> Result<u64, Problem> {
    let length = match text_header(headers, header::CONTENT_LENGTH.as_str())? {
        Some(length) => length.parse::<u64>().ok(),
        // Absent both Content-Length and Transfer-Encoding means an empty body.
        None if headers.contains_key(header::TRANSFER_ENCODING) => None,
        None => Some(0),
    };
    let Some(length) = length else {
        let detail = "Send the size of the file as `Content-Length`.";
        return Err(Problem::new(ProblemType::MalformedRequest, detail));
    };
    if length > most {
        let detail = format!("A file is at most {most} bytes, and this one is {length}.");
        return Err(Problem::new(ProblemType::TooLarge, detail));
    }
    Ok(length)
}
