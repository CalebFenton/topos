//! Full-text and semantic search; embedding inference runs outside database transactions.

use std::time::Duration;

use axum::extract::{Path, State};
use futures_util::{StreamExt as _, stream};
use tokio_util::sync::CancellationToken;
use topos_api::{Ref, SearchPage, SearchQuery, SimilarQuery};
use topos_store::search::{self, Meaning};
use topos_store::{Error, Store};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::model::Model;
use crate::request::{Answer, Read};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(find))
        .routes(routes!(similar))
}

/// Search issues by words and meaning, best match first.
///
/// Send a title or draft before filing an issue to find duplicates, including
/// completed and canceled issues. Word matches require the title plus either the
/// description or a comment to contain all query words. Queries of up to three
/// words rank word matches first, then semantic matches; longer queries rank by
/// combined semantic similarity and word overlap. An issue key matches that issue
/// and issues that reference it. Semantic search compares every passage of the
/// descriptions and comments (English) on Topos's local model; `comment` names
/// the comment that is nearest. Word search updates immediately; semantic search
/// updates about a second after write, and `pending_vectors` counts what it still
/// misses after an import. Results are not paginated.
#[utoipa::path(get, path = "/search", operation_id = "search", tag = "search",
    params(SearchQuery), responses((status = 200, body = SearchPage)))]
async fn find(State(app): State<App>, read: Read<SearchQuery>) -> Answer {
    let zone = read.time_zone()?;
    let named = Ref::from(read.input.q.trim());
    let is_key = named.issue_key().is_some()
        && read
            .value(async |tx, _| search::is_issue(tx, &named).await)
            .await?
            .0;
    // Issue keys carry no semantic meaning; skip embedding.
    let meaning = if is_key {
        None
    } else {
        Some(app.model.read(read.input.q.clone()).await)
    };
    read.run(async |tx, query| search::search(tx, query, meaning.as_ref(), &zone).await)
        .await
}

/// List issues most similar in meaning to this issue, closest first (with title word overlap).
///
/// Likely duplicates. It compares titles and the starts of descriptions, and no comments.
#[utoipa::path(get, path = "/issues/{issue}/similar", operation_id = "similar_issues",
    tag = "search", params(SimilarQuery), responses((status = 200, body = SearchPage)))]
async fn similar(
    State(app): State<App>,
    Path(issue): Path<Ref>,
    read: Read<SimilarQuery>,
) -> Answer {
    let zone = read.time_zone()?;
    let near = async |meaning: Option<&Meaning>| {
        read.value(async |tx, query| search::similar(tx, &issue, query, meaning, &zone).await)
            .await
    };
    if let (Some(_), reply) = near(None).await? {
        return Ok(reply);
    }
    // The background loop has not read the current text yet.
    let (text, _) = read
        .value(async |tx, _| search::text(tx, &issue).await)
        .await?;
    let meaning = app.model.read(text).await;
    Ok(near(Some(&meaning)).await?.1)
}

/// Delay between background embedding polls when idle.
const PAUSE: Duration = Duration::from_secs(1);

/// Passages embedded per database write transaction, or one text that has more.
const BATCH: u32 = 16;

/// Concurrent background embeddings; reserves one `Model::AT_ONCE` slot for live searches.
const AT_ONCE: usize = Model::AT_ONCE - 1;

/// Continuously embed new and updated issues and comments until `stopping` (duplicate work across servers is idempotent).
pub async fn read_issues(store: Store, model: Model, stopping: CancellationToken) {
    let mut fresh = false;
    while !stopping.is_cancelled() {
        let done = async {
            if !fresh {
                store.forget_other_models(Model::NAME).await?;
                fresh = true;
            }
            read_batch(&store, &model).await
        };
        match done.await {
            Ok(true) => continue,
            Ok(false) => {}
            // Logs the error via `into_problem`; the next poll retries.
            Err(error) => drop(error.into_problem()),
        }
        tokio::select! {
            () = tokio::time::sleep(PAUSE) => {}
            () = stopping.cancelled() => {}
        }
    }
}

/// Embed one small batch per workspace so a large import does not starve other workspaces.
async fn read_batch(store: &Store, model: &Model) -> Result<bool, Error> {
    let workspaces = store.workspaces_to_read().await?;
    for topos in &workspaces {
        let (unread, _) = store
            .read(topos, async |tx| search::unread(tx, BATCH).await)
            .await?;
        let texts = unread.iter().flat_map(search::Unread::texts);
        let texts: Vec<_> = texts.map(str::to_owned).collect();
        let read = stream::iter(texts).map(|text| model.read(text));
        let read: Vec<_> = read.buffered(AT_ONCE).collect().await;
        let keep = store.write(topos, None, 200, async |tx| {
            search::keep(tx, &unread, &read).await
        });
        keep.await?;
    }
    Ok(!workspaces.is_empty())
}
