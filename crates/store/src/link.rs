use jiff_sqlx::ToSqlx as _;
use serde_json::json;
use sqlx::types::Json;
use topos_api::{
    Actor, DeleteLink, ImportLink, Imported, IssueId, Link, LinkId, Miss, Names, ObjectKind, Page,
    PullRequestState, PutLink, Ref, TeamId, Title,
};
use uuid::Uuid;

use crate::change::Logged;
use crate::import::{Lines, whose};
use crate::page::whole;
use crate::tx::{Scope, Tx, WriteTx};
use crate::{Error, issue};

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
    let id = issue::resolve(tx, issue).await?.map_err(Miss::in_path)?;
    let links = of_issue(tx, id).await?;
    Ok(whole(tx, links))
}

pub(crate) async fn of_issue(tx: &mut Tx, issue: IssueId) -> Result<Vec<Link>, Error> {
    let links = load(tx, &[issue.0], None).await?;
    Ok(links.into_iter().map(|(_, link)| link).collect())
}

/// Loads links by issue IDs (keeping one query plan), overlaying pull request
/// state and fallback title from `pull_requests`.
pub(crate) async fn load(
    tx: &mut Tx,
    issues: &[Uuid],
    url: Option<&str>,
) -> Result<Vec<(Scope, Link)>, Error> {
    let links = sqlx::query!(
        r#"select l.id as "id: LinkId", t.key || '-' || i.number as "issue!", l.url,
                  coalesce(l.title, p.title) as title,
                  p.state as "pull_request?: PullRequestState",
                  l.created_at, m.username as "user?", l.created_by_agent, l.created_by_client,
                  i.id as "issue_id: IssueId", i.team_id as "team_id: TeamId"
           from links l
           -- First the link, then its issue: see `load` in issue.rs.
           cross join lateral (select * from issues where id = l.issue_id offset 0) i
           join teams t on t.id = i.team_id
           left join members m on m.id = l.created_by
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
                agent: link.created_by_agent,
                client: link.created_by_client,
            },
            created_at: link.created_at.to_jiff(),
        };
        (scope, link)
    });
    Ok(shown.collect())
}

pub async fn put(tx: &mut WriteTx, issue: &Ref, link: PutLink) -> Result<Link, Error> {
    let PutLink { url, title } = link;
    let id = issue::writable(tx, issue).await?;
    let before = load(tx, &[id.0], Some(url.as_str())).await?.pop();
    let title = title.0.map(|title| title.map(Title::into_inner));
    let caller = &tx.caller;
    sqlx::query!(
        "insert into links (id, issue_id, url, site, title,
                            created_by, created_by_agent, created_by_client, created_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         on conflict (workspace_id, issue_id, url) do update
           set title = case when $10 then excluded.title else links.title end",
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

pub async fn delete(tx: &mut WriteTx, issue: &Ref, query: &DeleteLink) -> Result<(), Error> {
    let DeleteLink { url } = query;
    let id = issue::writable(tx, issue).await?;
    let Some((scope, link)) = load(tx, &[id.0], Some(url.as_str())).await?.pop() else {
        return Ok(());
    };
    sqlx::query!("delete from links where id = $1", link.id.0)
        .execute(&mut *tx.db)
        .await?;
    tx.record(scope, Some(&link), None);
    Ok(())
}

pub(crate) async fn import(
    tx: &mut WriteTx,
    names: &Names,
    links: Vec<ImportLink>,
    done: &mut Imported,
) -> Result<(), Error> {
    let issues: Vec<_> = links.iter().map(|line| &line.issue).collect();
    let issues = issue::resolve_all(tx, issues).await?;
    let mut checked = Lines::of("links");
    let (mut rows, mut linked) = (Vec::with_capacity(links.len()), Vec::new());
    for line in links {
        let whose = checked.next(whose(names, &issues, &line.issue, &line.author));
        linked.extend(whose.iter().map(|(issue, _)| issue.0));
        let ImportLink {
            id,
            issue: _,
            link: PutLink { url, title },
            author,
            created_at,
        } = line;
        rows.extend(whose.map(|(issue, user)| {
            json!({
                "id": id.0.unwrap_or_else(LinkId::new), "issue_id": issue, "url": url.as_str(),
                "site": url.site(), "title": title.0.flatten(), "created_by": user,
                "created_by_agent": author.agent, "created_by_client": author.client,
                "created_at": created_at
            })
        }));
    }
    checked.done()?;
    let given = rows.len();
    let created = sqlx::query_scalar!(
        "insert into links (id, issue_id, url, site, title,
                            created_by, created_by_agent, created_by_client, created_at)
         select id, issue_id, url, site, title,
                created_by, created_by_agent, created_by_client, created_at
         from jsonb_populate_recordset(null::links, $1)
         on conflict (workspace_id, issue_id, url) do nothing returning id",
        Json(rows) as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    done.count(created.len(), given - created.len());
    for (scope, link) in load(tx, &linked, None).await? {
        if created.contains(&link.id.0) {
            tx.record(scope, None, Some(&link));
        }
    }
    Ok(())
}

pub(crate) async fn move_all(tx: &mut WriteTx, from: IssueId, to: IssueId) -> Result<(), Error> {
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
        "update pull_requests set named = array_replace(named, $1, $2) where $1 = any(named)",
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

pub(crate) async fn export(
    tx: &mut Tx,
    names: &Names,
    issues: &[Uuid],
) -> Result<Vec<ImportLink>, Error> {
    let links = load(tx, issues, None).await?.into_iter();
    Ok(links.map(|(_, link)| ImportLink::of(link, names)).collect())
}

pub(crate) async fn erase_all(tx: &mut WriteTx, issue: IssueId) -> Result<(), Error> {
    for (scope, link) in load(tx, &[issue.0], None).await? {
        tx.record_erased(scope, &link);
    }
    Ok(())
}
