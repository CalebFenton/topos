use crate::store::{issue, search};
use axum::extract::{Path, State};
use topos_api::{
    CreateIssueQuery, DescriptionVersion, Issue, IssueContext, IssuePatch, IssueQuery, Issues,
    IssuesPatch, MarkRead, MergeIssue, NewIssue, NewIssues, Page, Ref, RelationType,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(create_batch, update_batch))
        .routes(routes!(get, update, trash))
        .routes(routes!(context))
        .routes(routes!(relate, unrelate))
        .routes(routes!(claim))
        .routes(routes!(restore))
        .routes(routes!(merge))
        .routes(routes!(mark_read, unmark_read))
        .routes(routes!(versions))
        .routes(routes!(version))
}

/// List issues matching a filter.
#[utoipa::path(get, path = "/issues", operation_id = "listIssues", tag = "issues",
    params(IssueQuery), responses((status = 200, body = Page<Issue>)))]
async fn list(read: Read<IssueQuery>) -> HandlerResult {
    let zone = read.time_zone()?;
    read.leaving_out(Issue::ONLY_ALONE)
        .run(async |tx, query| issue::list(tx, query, &zone).await)
        .await
}

/// Create an issue.
///
/// Search first and comment on an existing issue instead of creating a duplicate. With
/// `similar=true` the answer lists the issues nearest in meaning, and with `dryRun=true` too it
/// does so before anything is created. A fault of the model leaves `similar` out and does not stop
/// the create.
#[utoipa::path(post, path = "/issues", operation_id = "createIssue", tag = "issues",
    params(CreateIssueQuery), request_body = NewIssue,
    extensions(("x-problem-types" = json!(["id-taken", "name-taken", "in-trash", "cycle"]))),
    responses((status = 201, body = Issue)))]
async fn create(State(app): State<App>, write: Write<NewIssue>) -> HandlerResult {
    let CreateIssueQuery { similar } = write.query()?;
    let meaning = if similar {
        let NewIssue {
            title, description, ..
        } = &write.input;
        let description = description.0.as_ref().and_then(Option::as_ref);
        let text = search::head(title.as_str(), description.map(|text| text.0.as_str()));
        let read = app.model.read(text).await;
        read.inspect_err(|error| tracing::error!(?error, "creating without similar issues"))
            .ok()
    } else {
        None
    };
    write
        .run(async |tx, new| {
            let mut issue = issue::create(tx, new).await?;
            if let Some(meaning) = &meaning {
                issue.similar = search::introduce(tx, &issue, meaning).await?;
            }
            Ok(issue)
        })
        .await
}

/// Create up to 50 issues atomically.
///
/// Entries with a `ref` can be referenced by earlier or later entries in the batch.
/// Issue numbers and response list rows follow request order. Validation errors
/// report every invalid entry at once, such as `issues[3].status`.
#[utoipa::path(post, path = "/issues/batch", operation_id = "createIssues", tag = "issues",
    request_body = NewIssues,
    extensions(("x-problem-types" = json!(["id-taken", "name-taken", "in-trash", "cycle"]))),
    responses((status = 201, body = Issues)))]
async fn create_batch(write: Write<NewIssues>) -> HandlerResult {
    write
        .leaving_out(Issue::ONLY_ALONE)
        .run(async |tx, new| issue::create_batch(tx, new).await)
        .await
}

/// Apply one patch to up to 50 issues atomically.
///
/// `set` follows `updateIssue` rules per issue (status names resolve in each
/// issue's team). Returns list rows in request order. Errors identify the entry
/// (`issues[3]`) or field (`set.status`), with `issue` naming a conflicting key.
/// Duplicate issues (including former keys) are rejected. `rankAfter` and
/// `rankBefore` place the issues consecutively in request order. No batch delete
/// exists.
#[utoipa::path(patch, path = "/issues/batch", operation_id = "updateIssues", tag = "issues",
    request_body = IssuesPatch,
    extensions(("x-problem-types" = json!(["value-changed", "description-changed", "edit-mismatch", "in-trash", "cycle"]))),
    responses((status = 200, body = Issues)))]
async fn update_batch(write: Write<IssuesPatch>) -> HandlerResult {
    write
        .leaving_out(Issue::ONLY_ALONE)
        .run(async |tx, patch| issue::update_batch(tx, patch).await)
        .await
}

/// Get an issue, including trashed issues.
#[utoipa::path(get, path = "/issues/{issue}", operation_id = "getIssue", tag = "issues",
    responses((status = 200, body = Issue)))]
async fn get(Path(issue): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| issue::get(tx, &issue).await)
        .await
}

/// Get an issue with its comments, links, and referenced issues.
#[utoipa::path(get, path = "/issues/{issue}/context", operation_id = "getIssueContext",
    tag = "issues", responses((status = 200, body = IssueContext)))]
async fn context(Path(issue): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| issue::context(tx, &issue).await)
        .await
}

/// Add a relation from this issue to another and return the issue.
///
/// Marking an open issue as `duplicate_of` moves it to its team's first `canceled`
/// status. Issues can be in different teams, and a pair can have multiple relation
/// types. Adding an existing relation is a no-op. An issue can be `duplicate_of`
/// at most one other issue. Self-relations and `blocks` or `duplicate_of` cycles
/// (including trashed issues) return 409 with `/problems/cycle`.
#[utoipa::path(put, path = "/issues/{issue}/relations/{relationType}/{relatedIssue}", operation_id = "addRelation",
    tag = "issues",
    extensions(("x-problem-types" = json!(["in-trash", "cycle", "already-duplicate"]))),
    responses((status = 200, body = Issue)))]
async fn relate(
    Path((issue, how, other)): Path<(Ref, String, Ref)>,
    write: Write<Nothing>,
) -> HandlerResult {
    let how = RelationType::named(&how)?;
    write
        .run(async |tx, Nothing {}| issue::relate(tx, &issue, how, &other, true).await)
        .await
}

/// Remove a relation and return the issue.
///
/// Removing an absent relation is a no-op. Removing `duplicate_of` does not reopen
/// the issue.
#[utoipa::path(delete, path = "/issues/{issue}/relations/{relationType}/{relatedIssue}",
    operation_id = "removeRelation", tag = "issues",
    extensions(("x-problem-types" = json!(["in-trash"]))),
    responses((status = 200, body = Issue)))]
async fn unrelate(
    Path((issue, how, other)): Path<(Ref, String, Ref)>,
    write: Write<Nothing>,
) -> HandlerResult {
    let how = RelationType::named(&how)?;
    write
        .run(async |tx, Nothing {}| issue::relate(tx, &issue, how, &other, false).await)
        .await
}

/// Update the specified fields on an issue.
#[utoipa::path(patch, path = "/issues/{issue}", operation_id = "updateIssue", tag = "issues",
    request_body = IssuePatch,
    extensions(("x-problem-types" = json!(["value-changed", "description-changed", "edit-mismatch", "in-trash", "cycle"]))),
    responses((status = 200, body = Issue)))]
async fn update(Path(issue): Path<Ref>, write: Write<IssuePatch>) -> HandlerResult {
    write
        .run(async |tx, patch| issue::update(tx, &issue, patch).await)
        .await
}

/// Take an issue to work on it, and return it.
///
/// Moves it to the first `started` status of its team that is no `review` status, if it is open,
/// not started, and not assigned to another person. Else it returns 409 with
/// `/problems/already-claimed`, also when the same caller asks a second time. Of two callers at
/// once, one gets it. The assignee stays: that is the person whom the issue waits for.
#[utoipa::path(post, path = "/issues/{issue}/claim", operation_id = "claimIssue", tag = "issues",
    extensions(("x-problem-types" = json!(["already-claimed", "in-trash"]))),
    responses((status = 200, body = Issue)))]
async fn claim(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| issue::claim(tx, &issue).await)
        .await
}

/// Move an issue to the trash for 30 days.
///
/// Trashed issues are read-only (writes to the issue, its comments, links, or
/// relations return 409 with `/problems/in-trash`), cannot accept sub-issues or relative rank,
/// leave lists and counts, and block nothing. Filter with `trashed:yes` to list
/// them. Sub-issues keep their `parent` and appear at top level. Trashing again
/// changes nothing and does not reset the 30-day timer. After 30 days Topos
/// permanently erases the issue: its key returns 404, sub-issues clear `parent`,
/// and relations are removed with change-log entries.
#[utoipa::path(delete, path = "/issues/{issue}", operation_id = "trashIssue", tag = "issues",
    responses((status = 204)))]
async fn trash(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| issue::trash(tx, &issue).await)
        .await
}

/// Restore a trashed issue and reattach its sub-issues.
#[utoipa::path(post, path = "/issues/{issue}/restore", operation_id = "restoreIssue",
    tag = "issues", responses((status = 200, body = Issue)))]
async fn restore(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| issue::restore(tx, &issue).await)
        .await
}

/// Merge an issue into another issue and return the target.
///
/// Irreversible. Moves comments, links, relations, and sub-issues to the target
/// and aliases the source key to the target. Appends the source title and
/// description as a comment on the target; target fields stay unchanged, and other
/// source fields (such as labels) are dropped. The source's earlier descriptions
/// stay readable under the target's `description-versions`, with `fromIssue`. Drops
/// duplicate links or relations, relations between the two issues, and source
/// `duplicate_of`. Merging into a descendant is allowed. Returns 409 with `/problems/cycle`
/// if combined relations would form a cycle, or `/problems/in-trash` if either issue is
/// trashed. Retrying a completed merge is a no-op.
#[utoipa::path(post, path = "/issues/{issue}/merge", operation_id = "mergeIssue", tag = "issues",
    request_body = MergeIssue,
    extensions(("x-problem-types" = json!(["in-trash", "cycle"]))),
    responses((status = 200, body = Issue)))]
async fn merge(Path(issue): Path<Ref>, write: Write<MergeIssue>) -> HandlerResult {
    write
        .run(async |tx, merge| issue::merge(tx, &issue, merge).await)
        .await
}

/// Record that you read the current title and description version. Browser session only.
///
/// Every token, including `person` tokens, returns 403. Each issue stores only the
/// latest mark. Returns 409 with `/problems/description-changed` (and `current` holding both)
/// if the title or description changed. Comments do not affect the mark, and marking
/// does not change `updatedAt`. Later edits to title or description keep the mark
/// record, set `current` to false, notify the reader once, and match `read:no`.
#[utoipa::path(put, path = "/issues/{issue}/read-mark", operation_id = "markIssueRead",
    tag = "read-marks",
    security(("browser" = [])), request_body = MarkRead,
    extensions(("x-problem-types" = json!(["description-changed", "in-trash"]))),
    responses((status = 200, body = Issue)))]
async fn mark_read(Path(issue): Path<Ref>, write: Write<MarkRead>) -> HandlerResult {
    write
        .run(async |tx, mark| {
            let by = tx.person()?;
            issue::mark_read(tx, &by, &issue, mark).await
        })
        .await
}

/// Clear your read mark on an issue.
///
/// Allowed only for the user who set the mark, in a browser session.
#[utoipa::path(delete, path = "/issues/{issue}/read-mark", operation_id = "unmarkIssueRead",
    tag = "read-marks", security(("browser" = [])),
    extensions(("x-problem-types" = json!(["in-trash"]))),
    responses((status = 200, body = Issue)))]
async fn unmark_read(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| {
            let by = tx.person()?;
            issue::unmark_read(tx, &by, &issue).await
        })
        .await
}

/// List previous description versions of an issue, newest first, then those of
/// issues merged into it.
#[utoipa::path(get, path = "/issues/{issue}/description-versions",
    operation_id = "listDescriptionVersions", tag = "issues",
    responses((status = 200, body = Page<DescriptionVersion>)))]
async fn versions(Path(issue): Path<Ref>, read: Read<Nothing>) -> HandlerResult {
    read.leaving_out(DescriptionVersion::ONLY_ALONE)
        .run(async |tx, Nothing {}| issue::versions(tx, &issue).await)
        .await
}

/// Get one previous description version.
///
/// Patch `description` with its text to restore it.
#[utoipa::path(get, path = "/issues/{issue}/description-versions/{version}",
    operation_id = "getDescriptionVersion", tag = "issues",
    responses((status = 200, body = DescriptionVersion)))]
async fn version(Path((issue, version)): Path<(Ref, Ref)>, read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| issue::version(tx, &issue, &version).await)
        .await
}
