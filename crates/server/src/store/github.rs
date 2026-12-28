use hmac::Mac as _;
use jiff_sqlx::ToSqlx as _;
use topos_api::{
    Category, GitHub, GitHubDeliveryResult, GitHubEvent, IssueId, IssuePatch, LinkId, Problem,
    ProblemType, PullRequest, PullRequestState, Ref, WorkspaceId,
};
use uuid::Uuid;

use crate::store::caller::{Admin, new_secret, signer};
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Caller, Error, Store, issue, link, names};

pub async fn get(tx: &mut Tx) -> Result<GitHub, Error> {
    let kept = sqlx::query!("select created_at, last_call_at from github_connections")
        .fetch_optional(&mut *tx.db)
        .await?;
    let slug = &tx.caller.workspace_slug;
    Ok(GitHub {
        url: format!("{}/api/v1/webhooks/github/{slug}", tx.public_url),
        connected_at: kept.as_ref().map(|kept| kept.created_at.to_jiff()),
        last_call_at: kept.and_then(|kept| kept.last_call_at.map(jiff_sqlx::Timestamp::to_jiff)),
        secret: None,
    })
}

pub async fn connect(tx: &mut WriteTx, _by: &Admin) -> Result<GitHub, Error> {
    let secret = new_secret("");
    sqlx::query!(
        "insert into github_connections (secret, created_at) values ($1, $2)
         on conflict (workspace_id) do update
           set secret = excluded.secret, created_at = excluded.created_at, last_call_at = null",
        secret,
        tx.now.to_sqlx() as _,
    )
    .execute(&mut *tx.db)
    .await?;
    let made = get(tx).await?;
    Ok(GitHub {
        secret: Some(secret),
        ..made
    })
}

pub async fn disconnect(tx: &mut WriteTx, _by: &Admin) -> Result<(), Error> {
    sqlx::query!("delete from github_connections")
        .execute(&mut *tx.db)
        .await?;
    Ok(())
}

impl Store {
    /// Authenticates a GitHub webhook delivery; returns the same error whether
    /// the workspace is missing or the signature fails.
    pub async fn github_caller(
        &self,
        workspace: &str,
        signature: &str,
        body: &[u8],
    ) -> Result<Caller, Error> {
        let holder = sqlx::query!(
            r#"select workspace_id as "id!: WorkspaceId", workspace_slug as "slug!",
                      secret as "secret!"
               from github_secret($1)"#,
            workspace,
        )
        .fetch_optional(&self.pool)
        .await?;
        let holder = holder.filter(|holder| is_signed(&holder.secret, signature, body));
        let holder = holder.ok_or_else(|| {
            let detail = "The signature is not one of this address. Give the webhook the secret \
                          that Topos showed when an admin connected GitHub, or make a new one.";
            Problem::new(ProblemType::Unauthenticated, detail)
        })?;
        Ok(Caller::program(holder.id, holder.slug, "GitHub".to_owned()))
    }
}

fn is_signed(secret: &str, signature: &str, body: &[u8]) -> bool {
    let Some(sent) = signature.strip_prefix("sha256=").and_then(from_hex) else {
        return false;
    };
    signer(secret.as_bytes())
        .chain_update(body)
        .verify_slice(&sent)
        .is_ok()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<_>> = text.chars().map(|c| c.to_digit(16)).collect();
    let digits = digits.filter(|digits| digits.len() % 2 == 0)?;
    let bytes = digits.chunks(2).map(|pair| pair[0] * 16 + pair[1]);
    bytes.map(|byte| u8::try_from(byte).ok()).collect()
}

pub async fn hear(tx: &mut WriteTx, event: GitHubEvent) -> Result<GitHubDeliveryResult, Error> {
    sqlx::query!(
        "update github_connections set last_call_at = $1",
        tx.now.to_sqlx() as _
    )
    .execute(&mut *tx.db)
    .await?;
    let pull = event.pull_request.filter(|pull| !pull.is_from_a_fork());
    let Some(pull) = pull else {
        return Ok(GitHubDeliveryResult { issues: Vec::new() });
    };
    // Attribute resulting change-log entries to this pull request.
    tx.caller.client = pull.client();
    let refs = pull.named();
    let found = issue::resolve_all(tx, &refs).await?;
    let all: Vec<_> = refs.iter().filter_map(|issue| found.id(issue)).collect();
    let ids = found.writable(&refs);
    for issue in follow(tx, &pull, &all, &ids).await? {
        advance(tx, issue, &pull).await?;
    }
    let names = names::load(tx).await?;
    let issues = issue::load(tx, &names, &ids).await?;
    let issues = issues.into_iter().map(|(_, issue)| issue.key).collect();
    Ok(GitHubDeliveryResult { issues })
}

/// Syncs `pull_requests` and auto-created links, returning non-trashed issues
/// that should advance. `named` is all referenced issues; `open` excludes trashed ones.
/// Manually removed links stay removed until the PR stops referencing the issue
/// and references it again.
async fn follow(
    tx: &mut WriteTx,
    pull: &PullRequest,
    named: &[IssueId],
    open: &[IssueId],
) -> Result<Vec<IssueId>, Error> {
    let known = sqlx::query!(
        r#"select url, state as "state: PullRequestState", changed_at,
                  array(select issue_id from pull_request_issues where pull_request_id = p.id)
                    as "named!"
           from pull_requests p where id = $1"#,
        pull.id,
    )
    .fetch_optional(&mut *tx.db)
    .await?;
    let state = pull.now();
    // GitHub timestamps have 1-second resolution; break same-second ties by
    // `PullRequestState` lifecycle order.
    let is_late = known.as_ref().is_some_and(|known| {
        (known.changed_at.to_jiff(), known.state as u8) > (pull.updated_at, state as u8)
    });
    if is_late {
        return Ok(Vec::new());
    }
    let is_new = known.as_ref().is_none_or(|known| known.state != state);
    let url = pull.html_url.as_str();
    let (old_url, before) = known.map_or_else(
        || (url.to_owned(), Vec::new()),
        |known| (known.url, known.named),
    );
    let ids = open.iter().map(|issue| issue.0);
    let anew: Vec<_> = ids.filter(|issue| !before.contains(issue)).collect();
    let (still, no_longer): (Vec<_>, Vec<_>) = before
        .into_iter()
        .partition(|issue| named.contains(&IssueId(*issue)));

    let issues = sqlx::query_scalar!(
        r#"select issue_id as "issue!" from links where url = $1 or url = $2
           union select unnest($3::uuid[])"#,
        url,
        old_url,
        &anew,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut shown = link::load(tx, &issues, Some(&old_url)).await?;
    if old_url != url {
        shown.extend(link::load(tx, &issues, Some(url)).await?);
        move_links(tx, &old_url, pull).await?;
    }
    keep(tx, pull, &[&still[..], &anew].concat()).await?;
    write_links(tx, pull, &anew, &no_longer).await?;

    let now = link::load(tx, &issues, Some(url)).await?;
    for (scope, old) in &shown {
        let new = now.iter().find(|(_, link)| link.id == old.id);
        tx.record(*scope, Some(old), new.map(|(_, link)| link));
    }
    for (scope, new) in &now {
        if shown.iter().all(|(_, link)| link.id != new.id) {
            tx.record(*scope, None, Some(new));
        }
    }
    let is_news = |issue: &IssueId| {
        let is_linked = now.iter().any(|(scope, _)| scope.issue == Some(*issue));
        is_linked && (is_new || anew.contains(&issue.0))
    };
    Ok(open.iter().copied().filter(is_news).collect())
}

/// Rewrites link URLs after a repository rename, dropping duplicates if an
/// issue already links the new URL.
async fn move_links(tx: &mut WriteTx, from: &str, pull: &PullRequest) -> Result<(), Error> {
    sqlx::query!(
        "with twice as (
           delete from links l where l.url = $1
             and exists (select from links o where o.issue_id = l.issue_id and o.url = $2)
           returning l.id
         )
         update links set url = $2, site = $3 where url = $1 and id not in (select id from twice)",
        from,
        pull.html_url.as_str(),
        pull.html_url.site(),
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Upserts `pull_requests`, deleting any stale row holding the same URL from a
/// deleted repository first.
async fn keep(tx: &mut WriteTx, pull: &PullRequest, named: &[Uuid]) -> Result<(), Error> {
    let title: String = pull.title.replace(char::is_control, " ");
    let title: String = title.trim().chars().take(255).collect();
    let url = pull.html_url.as_str();
    sqlx::query!(
        "delete from pull_requests where url = $1 and id <> $2",
        url,
        pull.id
    )
    .execute(&mut *tx.db)
    .await?;
    sqlx::query!(
        "with kept as (
           insert into pull_requests (id, url, title, state, changed_at)
           values ($1, $2, nullif($3, ''), $4, $5)
           on conflict (workspace_id, id) do update
             set url = excluded.url, title = excluded.title, state = excluded.state,
                 changed_at = excluded.changed_at
         ), named_no_more as (
           delete from pull_request_issues where pull_request_id = $1 and issue_id <> all($6)
         )
         insert into pull_request_issues (pull_request_id, issue_id) select $1, unnest($6::uuid[])
         on conflict do nothing",
        pull.id,
        url,
        title,
        pull.now() as _,
        pull.updated_at.to_sqlx() as _,
        named,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Inserts links for `anew` and deletes those for `no_longer` that nobody added by hand.
async fn write_links(
    tx: &mut WriteTx,
    pull: &PullRequest,
    anew: &[Uuid],
    no_longer: &[Uuid],
) -> Result<(), Error> {
    sqlx::query!(
        "with gone as (
           delete from links where url = $3 and from_github and issue_id = any($9)
         )
         insert into links (id, issue_id, url, site, from_github,
                            created_by_user_id, created_by_is_agent, created_by_client, created_at)
         select id, issue_id, $3, $4, true, $5, $6, $7, $8
         from unnest($1::uuid[], $2::uuid[]) as new(id, issue_id)
         on conflict (workspace_id, issue_id, url) do nothing",
        &anew.iter().map(|_| LinkId::new().0).collect::<Vec<_>>(),
        anew,
        pull.html_url.as_str(),
        pull.html_url.site(),
        tx.caller.user as _,
        tx.caller.agent(),
        tx.caller.client,
        tx.now.to_sqlx() as _,
        no_longer,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

async fn advance(tx: &mut WriteTx, issue: IssueId, pull: &PullRequest) -> Result<(), Error> {
    let names = names::load(tx).await?;
    let found = issue::load(tx, &names, &[issue]).await?;
    let Some((row, shown)) = found.first() else {
        return Ok(());
    };
    let team = names.team_of(row.team_id);
    let to = match pull.now() {
        PullRequestState::Draft => team.and_then(|team| team.first(Category::Started)),
        PullRequestState::Open => team.and_then(|team| {
            let review = team.review_status();
            review.or_else(|| team.first(Category::Started))
        }),
        PullRequestState::Merged => {
            let links = link::of_issue(tx, issue).await?;
            let mut states = links.iter().filter_map(|link| link.pull_request);
            let waits = states
                .any(|state| matches!(state, PullRequestState::Draft | PullRequestState::Open));
            team.filter(|_| !waits)
                .and_then(|team| team.first(Category::Completed))
        }
        PullRequestState::Closed | PullRequestState::Unknown => None,
    };
    let from = team.and_then(|team| team.statuses.iter().find(|has| has.id == row.status_id));
    let (Some(from), Some(to)) = (from, to) else {
        return Ok(());
    };
    let ahead = (to.category, to.position) > (from.category, from.position);
    if shown.category.is_open() && ahead {
        let patch = IssuePatch {
            status: Some(Ref::from(to.id.to_string())).into(),
            ..IssuePatch::default()
        };
        issue::update(tx, &Ref::from(issue.to_string()), patch).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_signed;

    /// Test vector from GitHub's "Validating webhook deliveries" documentation.
    #[test]
    fn a_signature_is_checked_as_github_makes_it() {
        let secret = "It's a Secret to Everybody";
        let right = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        assert!(is_signed(secret, right, b"Hello, World!"));
        assert!(!is_signed(secret, right, b"Hello, World?"));
        assert!(!is_signed("another", right, b"Hello, World!"));
        for wrong in [
            "",
            "sha256=",
            "sha256=7",
            "sha256=zz",
            &right[7..],
            "sha1=75",
        ] {
            assert!(!is_signed(secret, wrong, b"Hello, World!"), "{wrong}");
        }
    }
}
