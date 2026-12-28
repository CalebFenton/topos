//! Full-text and semantic search; embedding inference runs outside database transactions.

use std::time::Duration;

use crate::store::search::{self, Meaning};
use crate::store::{Caller, Store};
use axum::extract::{Path, State};
use futures_util::{StreamExt as _, stream};
use tokio_util::sync::CancellationToken;
use topos_api::{Problem, ProblemType, Ref, SearchPage, SearchQuery, SimilarQuery};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::middleware::ApiError;
use crate::model::Model;
use crate::request::{HandlerResult, Read};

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
/// updates about a second after write, and `pendingVectors` counts what it still
/// unresolved after a large batch. Results are not paginated.
#[utoipa::path(get, path = "/search", operation_id = "searchIssues", tag = "search",
    params(SearchQuery), responses((status = 200, body = SearchPage)))]
async fn find(State(app): State<App>, read: Read<SearchQuery>) -> HandlerResult {
    let zone = read.time_zone()?;
    let named = Ref::from(read.input.query.trim());
    let is_key = named.issue_key().is_some()
        && read
            .value(async |tx, _| search::is_issue(tx, &named).await)
            .await?
            .0;
    // Issue keys carry no semantic meaning; skip embedding.
    let meaning = if is_key {
        None
    } else {
        Some(
            app.model
                .read(read.input.query.clone())
                .await
                .map_err(|error| cannot_read(&error))?,
        )
    };
    read.run(async |tx, query| search::search(tx, query, meaning.as_ref(), &zone).await)
        .await
}

/// List issues most similar in meaning to this issue, closest first (with title word overlap).
///
/// Likely duplicates. It compares titles and the starts of descriptions, and no comments.
#[utoipa::path(get, path = "/issues/{issue}/similar", operation_id = "listSimilarIssues",
    tag = "search", params(SimilarQuery), responses((status = 200, body = SearchPage)))]
async fn similar(
    State(app): State<App>,
    Path(issue): Path<Ref>,
    read: Read<SimilarQuery>,
) -> HandlerResult {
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
    let meaning = app
        .model
        .read(text)
        .await
        .map_err(|error| cannot_read(&error))?;
    Ok(near(Some(&meaning)).await?.1)
}

fn cannot_read(error: &anyhow::Error) -> ApiError {
    tracing::error!(?error, "the model cannot read a text");
    ApiError(Problem::new(
        ProblemType::Internal,
        "The model that searches by meaning failed. `GET /issues?filter=` finds words in titles.",
    ))
}

/// Delay between background embedding polls when idle.
const PAUSE: Duration = Duration::from_secs(1);

/// Delay after a poll that failed.
const RECOVER: Duration = Duration::from_secs(5);

/// Passages embedded per database write transaction, or one text that has more.
const BATCH: u32 = 16;

/// Concurrent background embeddings; reserves one `Model::AT_ONCE` slot for live searches.
const AT_ONCE: usize = Model::AT_ONCE - 1;

/// Continuously embed new and updated issues and comments until `stopping` (duplicate work across servers is idempotent).
pub async fn read_issues(store: Store, model: Model, stopping: CancellationToken) {
    let mut fresh = false;
    let work = async {
        loop {
            let done = async {
                if !fresh {
                    store.invalidate_stale_model_embeddings(Model::NAME).await?;
                    fresh = true;
                }
                read_batch(&store, &model).await
            };
            let pause = match done.await {
                Ok(true) => continue,
                Ok(false) => PAUSE,
                Err(error) => {
                    tracing::error!(?error, "reading issues for the search by meaning");
                    RECOVER
                }
            };
            tokio::time::sleep(pause).await;
        }
    };
    stopping.run_until_cancelled(work).await;
}

/// Embed one small batch per workspace, so that a large one or a fault does not starve the others.
/// Returns whether more may wait, or the last error once each workspace had its turn.
async fn read_batch(store: &Store, model: &Model) -> anyhow::Result<bool> {
    let workspaces = store.workspaces_needing_embeddings().await?;
    let mut read = Ok(!workspaces.is_empty());
    for topos in &workspaces {
        if let Err(error) = read_workspace(store, model, topos).await {
            read = Err(error.context(format!("in workspace {}", topos.workspace())));
        }
    }
    read
}

/// Keeps what the model could read, so that one text that it cannot read does not hold up the rest.
async fn read_workspace(store: &Store, model: &Model, topos: &Caller) -> anyhow::Result<()> {
    let (texts, _) = store
        .read(topos, async |tx| search::unembedded(tx, BATCH).await)
        .await?;
    let passages = texts.iter().flat_map(search::UnembeddedText::texts);
    let passages: Vec<_> = passages.map(str::to_owned).collect();
    let read = stream::iter(passages).map(|passage| model.read(passage));
    let mut read = read.buffered(AT_ONCE).collect::<Vec<_>>().await.into_iter();
    let (mut whole, mut meanings, mut result) = (Vec::new(), Vec::new(), Ok(()));
    for text in texts {
        let parts: Vec<_> = read.by_ref().take(text.texts().count()).collect();
        match parts.into_iter().collect::<anyhow::Result<Vec<_>>>() {
            Ok(parts) => {
                meanings.extend(parts);
                whole.push(text);
            }
            Err(error) => result = Err(error),
        }
    }
    let keep = store.write(topos, None, 200, async |tx| {
        search::keep_embeddings(tx, &whole, &meanings).await
    });
    keep.await?;
    result
}
