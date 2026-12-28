use jiff_sqlx::ToSqlx as _;
use topos_api::{
    Actor, IssueId, Link, LinkId, NewLink, ObjectKind, Page, Problem, ProblemType,
    PullRequestState, Ref, TeamId, Title, UnresolvedRef,
};
use uuid::Uuid;

use crate::store::change::Logged;
use crate::store::page::whole;
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Error, issue};

impl Logged for Link {
    const OBJECT: ObjectKind = ObjectKind::Link;

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        None
    }
}

pub async fn list(tx: &mut Tx, issue: &Ref) -> Result<Page<Link>, Error> {
    let id = issue::resolve(tx, issue)
        .await?
        .map_err(UnresolvedRef::in_path)?;
    let links = of_issue(tx, id).await?;
    Ok(whole(tx, links))
}

pub(super) async fn of_issue(tx: &mut Tx, issue: IssueId) -> Result<Vec<Link>, Error> {
    let links = load(tx, &[issue.0], None).await?;
    Ok(links.into_iter().map(|(_, link)| link).collect())
}

/// Loads links by issue IDs (keeping one query plan), overlaying pull request
/// state and fallback title from `pull_requests`.
pub(super) async fn load(
    tx: &mut Tx,
    issues: &[Uuid],
    url: Option<&str>,
) -> Result<Vec<(Scope, Link)>, Error> {
    let links = sqlx::query!(
        r#"select l.id as "id: LinkId", t.key || '-' || i.number as "issue!", l.url,
                  coalesce(l.title, p.title) as title,
                  p.state as "pull_request?: PullRequestState",
                  l.created_at, m.username as "user?", l.created_by_is_agent, l.created_by_client,
                  i.id as "issue_id: IssueId", i.team_id as "team_id: TeamId"
           from links l
           -- First the link, then its issue: see `load` in issue.rs.
           cross join lateral (select * from issues where id = l.issue_id offset 0) i
           join teams t on t.id = i.team_id
           left join members m on m.id = l.created_by_user_id
           left join pull_requests p on p.url = l.url
           where l.issue_id = any($1) and ($2::text is null or l.url = $2)
           order by l.created_at, l.id"#,
        issues,
        url,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let shown = links.into_iter().map(|link| {
        let scope = Scope {
            team: Some(link.team_id),
            previous_team: None,
            issue: Some(link.issue_id),
        };
        let link = Link {
            id: link.id,
            issue: link.issue,
            url: link.url,
            title: link.title,
            pull_request: link.pull_request,
            created_by: Actor {
                user: link.user,
                agent: link.created_by_is_agent,
                client: link.created_by_client,
            },
            created_at: link.created_at.to_jiff(),
        };
        (scope, link)
    });
    Ok(shown.collect())
}

pub async fn create(tx: &mut WriteTx, issue: &Ref, new: NewLink) -> Result<Link, Error> {
    let NewLink { url, title } = new;
    let id = issue::writable(tx, issue).await?;
    let before = load(tx, &[id.0], Some(url.as_str())).await?.pop();
    let title = title.0.map(|title| title.map(Title::into_inner));
    let caller = &tx.caller;
    sqlx::query!(
        "insert into links (id, issue_id, url, site, title,
                            created_by_user_id, created_by_is_agent, created_by_client, created_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         on conflict (workspace_id, issue_id, url) do update set title = excluded.title
           -- Only a title that changes what the link shows, so that every write has a log row.
           where $10 and (
             select coalesce(links.title, p.title) is distinct from coalesce(excluded.title, p.title)
             from (select) one left join pull_requests p on p.url = links.url)",
        LinkId::new().0,
        id.0,
        url.as_str(),
        url.site(),
        title.as_ref().and_then(Option::as_deref),
        caller.user as _,
        caller.agent(),
        caller.client,
        tx.now.to_sqlx() as _,
        title.is_some(),
    )
    .execute(&mut *tx.db)
    .await?;
    let after = load(tx, &[id.0], Some(url.as_str())).await?.pop();
    let (scope, after) = after.ok_or(sqlx::Error::RowNotFound)?;
    let before = before.map(|(_, link)| link);
    tx.record(scope, before.as_ref(), Some(&after));
    Ok(after)
}

pub async fn get(tx: &mut Tx, link: &Ref) -> Result<Link, Error> {
    Ok(find(tx, link).await?.1)
}

pub async fn delete(tx: &mut WriteTx, link: &Ref) -> Result<(), Error> {
    let (scope, link) = find(tx, link).await?;
    issue::writable(tx, &link.issue.as_str().into()).await?;
    sqlx::query!("delete from links where id = $1", link.id.0)
        .execute(&mut *tx.db)
        .await?;
    tx.record(scope, Some(&link), None);
    Ok(())
}

async fn find(tx: &mut Tx, link: &Ref) -> Result<(Scope, Link), Error> {
    let place = sqlx::query!("select issue_id, url from links where id = $1", link.id());
    let found = match place.fetch_optional(&mut *tx.db).await? {
        Some(place) => load(tx, &[place.issue_id], Some(&place.url)).await?.pop(),
        None => None,
    };
    let missing = || {
        let detail = format!(
            "No link \"{link}\". A link has no name: `GET /issues/{{issue}}/links` has the `id` of \
             each one."
        );
        Problem::new(ProblemType::NotFound, detail)
    };
    Ok(found.ok_or_else(missing)?)
}

pub(super) async fn move_all(tx: &mut WriteTx, from: IssueId, to: IssueId) -> Result<(), Error> {
    let moved = load(tx, &[from.0], None).await?;
    sqlx::query!(
        "with twice as (
           delete from links l where l.issue_id = $1
             and exists (select from links o where o.issue_id = $2 and o.url = l.url)
           returning l.id
         )
         update links set issue_id = $2 where issue_id = $1 and id not in (select id from twice)",
        from.0,
        to.0,
    )
    .execute(&mut *tx.db)
    .await?;
    sqlx::query!(
        "with moved as (delete from pull_request_issues where issue_id = $1 returning pull_request_id)
         insert into pull_request_issues (pull_request_id, issue_id)
         select pull_request_id, $2 from moved on conflict do nothing",
        from.0,
        to.0,
    )
    .execute(&mut *tx.db)
    .await?;
    let there = load(tx, &[to.0], None).await?;
    for (scope, before) in moved {
        match there.iter().find(|(_, after)| after.id == before.id) {
            Some((scope, after)) => tx.record(*scope, Some(&before), Some(after)),
            None => tx.record(scope, Some(&before), None),
        }
    }
    Ok(())
}

pub(super) async fn erase_all(tx: &mut WriteTx, issues: &[IssueId]) -> Result<(), Error> {
    let issues: Vec<_> = issues.iter().map(|issue| issue.0).collect();
    for (scope, link) in load(tx, &issues, None).await? {
        tx.record_erased(scope, &link);
    }
    Ok(())
}
