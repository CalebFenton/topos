//! Every text that the description of an issue or a project has had, with who wrote it and when.

use jiff::SignedDuration;
use jiff_sqlx::ToSqlx as _;
use topos_api::{Actor, DescriptionVersion, Field, IssueId, Markdown, Problem, ProblemType, Ref};
use uuid::Uuid;

use crate::store::Error;
use crate::store::tx::{Tx, WriteTx};

/// The browser saves while a person types. Saves with shorter pauses than this are one edit,
/// and only the text from before the edit and the last one are kept.
const SESSION: SignedDuration = SignedDuration::from_mins(10);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    Issues,
    Projects,
}

pub(super) struct Written<'a> {
    pub object: Uuid,
    /// The version that this one takes the place of; 0 for a new object.
    pub replaced: i32,
    pub version: i32,
    pub text: Option<&'a str>,
}

/// White space alone is no text: a request with it is one without, or with `null`.
/// `chk_*_description` refuses what gets past this and `drop_blank`.
pub(super) fn whole(text: Field<Option<Markdown>>) -> Field<Option<Markdown>> {
    let whole = |text: Option<Markdown>| text.filter(|Markdown(text)| !text.trim().is_empty());
    Field(text.0.map(whole))
}

/// As `whole`, for what `descriptionEdits` leave.
pub(super) fn drop_blank(text: &mut Option<String>) {
    text.take_if(|text| text.trim().is_empty());
}

/// Keeps new texts as the caller's.
///
/// A replaced text goes for good when it is a step of the edit that the caller goes on with.
/// Never one that an agent wrote, the first text of an object, or one that makes way for an
/// earlier text or for none: then nothing else holds what the person wrote.
pub(super) async fn write(tx: &mut WriteTx, of: Of, written: &[Written<'_>]) -> Result<(), Error> {
    if written.is_empty() {
        return Ok(());
    }
    let (caller, now) = (&tx.caller, tx.now);
    sqlx::query!(
        "with written as (
           select * from unnest($1::uuid[], $2::int4[], $3::int4[], $4::text[])
             as w(object_id, replaced, version, description)
         ), step as (
           delete from description_versions v using written w
           where v.object_id = w.object_id and v.version = w.replaced
             and w.description is not null
             and not $6 and not v.created_by_is_agent and v.created_by_user_id = $5
             and v.created_by_client = $7 and v.created_at > $9
             and exists (
               select from description_versions first
               where first.object_id = v.object_id and first.version < v.version)
             and not exists (
               select from description_versions earlier
               where earlier.object_id = v.object_id and earlier.version < v.version
                 and earlier.description = w.description)
         )
         insert into description_versions (issue_id, project_id, version, description,
           created_by_user_id, created_by_is_agent, created_by_client, created_at)
         select case when not $10 then object_id end, case when $10 then object_id end,
                version, description, $5, $6, $7, $8
         from written where description is not null",
        &written.iter().map(|w| w.object).collect::<Vec<_>>(),
        &written.iter().map(|w| w.replaced).collect::<Vec<_>>(),
        &written.iter().map(|w| w.version).collect::<Vec<_>>(),
        &written.iter().map(|w| w.text).collect::<Vec<_>>() as _,
        caller.user as _,
        caller.agent(),
        caller.client,
        now.to_sqlx() as _,
        (now - SESSION).to_sqlx() as _,
        of == Of::Projects,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Moves every text of the issue that a merge takes away to the issue that stays.
pub(super) async fn move_all(tx: &mut Tx, from: IssueId, to: IssueId) -> Result<(), Error> {
    sqlx::query!(
        "update description_versions
         set merged_from = coalesce(merged_from, issue_id), issue_id = $2 where issue_id = $1",
        from.0,
        to.0,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Texts before version `present`, newest first, then those of the issues that
/// were merged into this one.
pub(super) async fn before(
    tx: &mut Tx,
    object: Uuid,
    present: i32,
) -> Result<Vec<DescriptionVersion>, Error> {
    let rows = sqlx::query!(
        r#"select v.version, v.description, m.username as "username?",
                  v.created_by_is_agent, v.created_by_client, v.created_at,
                  t.key || '-' || n.number as from_issue
           from description_versions v
           left join members m on m.id = v.created_by_user_id
           -- The last key of the merged issue, with the present key of its team.
           left join issue_numbers n on n.merged_from = v.merged_from and n.is_last_key
           left join teams t on t.id = n.team_id
           where (v.object_id = $1 and v.version < $2)
              or (v.issue_id = $1 and v.merged_from is not null)
           order by v.merged_from nulls first, v.version desc"#,
        object,
        present,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let versions = rows.into_iter().map(|row| DescriptionVersion {
        version: row.version,
        from_issue: row.from_issue,
        actor: Actor {
            user: row.username,
            agent: row.created_by_is_agent,
            client: row.created_by_client,
        },
        at: row.created_at.to_jiff(),
        description: row.description,
    });
    Ok(versions.collect())
}

pub(super) fn pick(
    versions: Vec<DescriptionVersion>,
    object: &Ref,
    version: &Ref,
) -> Result<DescriptionVersion, Problem> {
    let missing = format!(
        "{object} has no replaced description \"{version}\". The present one is its `description`."
    );
    pick_version(versions, |known| known.version, version, missing)
}

pub(super) fn pick_version<T>(
    versions: Vec<T>,
    number: impl Fn(&T) -> i32,
    version: &Ref,
    missing: String,
) -> Result<T, Problem> {
    let candidates = versions
        .iter()
        .take(10)
        .map(|known| number(known).to_string());
    let candidates = candidates.collect();
    let wanted: Option<i32> = version.as_str().parse().ok();
    let mut versions = versions.into_iter();
    let found = versions.find(|known| Some(number(known)) == wanted);
    found.ok_or_else(|| Problem {
        candidates,
        ..Problem::new(ProblemType::NotFound, missing)
    })
}
