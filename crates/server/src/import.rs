use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use tokio::sync::mpsc;
use topos_api::{Code, Import, Imported, Problem, TOPOS_SEQ};
use topos_store::{Error, import};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::outer::Refusal;
use crate::request::{Answer, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(take))
        .routes(routes!(export))
}

/// Import objects with their original numbers, timestamps, and authors. Admin only.
///
/// Accepts an admin browser session or `person` token (`agent` tokens are rejected).
/// Adds missing objects without modifying existing ones, so retrying is safe.
#[utoipa::path(post, path = "/import", operation_id = "import", tag = "import",
    security(("admin" = [])),
    request_body = Import, responses((status = 200, body = Imported)))]
async fn take(write: Write<Import>) -> Answer {
    write
        .run(async |tx, body| {
            let admin = tx.admin()?;
            import::import(tx, &admin, body).await
        })
        .await
}

struct Piece {
    seq: i64,
    lines: Bytes,
    last: bool,
}

/// Export the workspace as NDJSON compatible with `import`.
///
/// Each line is an `Import` object for one resource. A truncated stream is incomplete.
#[utoipa::path(get, path = "/export", operation_id = "export", tag = "import",
    responses((status = 200, body = Import, content_type = "application/x-ndjson")))]
async fn export(read: Read<Nothing>) -> Result<Response, Refusal> {
    let (send, mut pieces) = mpsc::channel(2);
    tokio::spawn(async move {
        if let Err(error) = write_export(&read, &send).await {
            let _ = send.send(Err(error.into_problem())).await;
        }
    });
    // Receive the first chunk before starting the response so errors return a Problem.
    let first = pieces.recv().await.unwrap_or_else(|| Err(cut()))?;
    let headers = [
        (
            header::CONTENT_TYPE.as_str(),
            "application/x-ndjson".to_owned(),
        ),
        (header::CACHE_CONTROL.as_str(), "no-store".to_owned()),
        (TOPOS_SEQ, first.seq.to_string()),
    ];
    let state = Some((Ok(first), pieces));
    let body = stream::unfold(state, |state| async {
        let (piece, mut pieces) = state?;
        match piece {
            Err(problem) => Some((Err(problem), None)),
            Ok(Piece {
                lines, last: true, ..
            }) => Some((Ok(lines), None)),
            Ok(Piece { lines, .. }) => {
                let next = pieces.recv().await.unwrap_or_else(|| Err(cut()));
                Some((Ok(lines), Some((next, pieces))))
            }
        }
    });
    Ok((headers, Body::from_stream(body)).into_response())
}

async fn write_export(
    read: &Read<Nothing>,
    send: &mpsc::Sender<Result<Piece, Problem>>,
) -> Result<(), Error> {
    read.at_leisure(async |tx| {
        let mut after = None;
        loop {
            let (page, next) = import::export(tx, after).await?;
            let mut lines = Vec::new();
            for line in page {
                serde_json::to_writer(&mut lines, &line).expect("an API object serializes to JSON");
                lines.push(b'\n');
            }
            let piece = Piece {
                seq: tx.seq(),
                lines: lines.into(),
                last: next.is_none(),
            };
            send.send(Ok(piece)).await.map_err(|_| cut())?;
            if next.is_none() {
                return Ok(());
            }
            after = next;
        }
    })
    .await
}

fn cut() -> Problem {
    Problem::new(Code::Internal, "The export broke off.")
}
