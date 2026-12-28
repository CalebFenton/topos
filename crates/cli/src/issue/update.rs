use clap::Args;
use topos_api::{
    Category, Field, Issue, IssuePatch, Issues, IssuesPatch, Ref, Status, Team, Title,
};

use super::Fields;
use crate::failure::{Exit, Failure};
use crate::file::Attached;
use crate::input::{self, Expected, OrNone, Rewrite, markdown};
use crate::output::{Text as _, note};
use crate::session::{ApiSession, CommandResult};

#[derive(Args)]
pub struct Update {
    /// Keys, ids or URLs.
    #[arg(required = true, value_name = "ID", value_delimiter = ',', value_parser = input::issue)]
    issues: Vec<Ref>,
    /// Status.
    #[arg(short, long, alias = "state", value_name = "NAME", value_parser = input::name)]
    status: Option<Ref>,
    /// Its first status: backlog, unstarted, started, completed, canceled.
    #[arg(
        long, aliases = ["state-group", "status-category"], value_name = "NAME",
        conflicts_with = "status", value_parser = input::word::<Category>
    )]
    category: Option<Category>,
    /// One line.
    #[arg(short, long)]
    title: Option<Title>,
    #[command(flatten)]
    text: Rewrite,
    /// Labels to add.
    #[arg(
        long, aliases = ["add-labels", "label", "labels"], value_name = "NAME,...",
        value_delimiter = ',', value_parser = input::name
    )]
    add_label: Vec<Ref>,
    /// Labels to take off.
    #[arg(
        long, alias = "remove-labels", value_name = "NAME,...", value_delimiter = ',',
        value_parser = input::name
    )]
    remove_label: Vec<Ref>,
    #[command(flatten)]
    fields: Fields,
    /// Move it to this team; it gets a new key.
    #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
    team: Option<Ref>,
    /// Manual order: after this issue; none is first.
    #[arg(long, value_name = "ID", value_parser = input::or_none(input::issue))]
    rank_after: Option<OrNone<Ref>>,
    /// Before this issue; none is last.
    #[arg(
        long, hide = true, value_name = "ID", value_parser = input::or_none(input::issue),
        conflicts_with = "rank_after"
    )]
    rank_before: Option<OrNone<Ref>>,
    #[command(flatten)]
    attached: Attached,
    #[command(flatten)]
    expect: Expected,
}

impl Update {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        let Self {
            mut issues,
            status,
            category,
            title,
            text,
            add_label,
            remove_label,
            fields,
            team,
            rank_after,
            rank_before,
            attached,
            expect,
        } = self;
        let mut set = IssuePatch {
            team: team.into(),
            title: title.into(),
            description: markdown(text.description.text()),
            description_edits: input::edits(text.replace),
            description_version: text.description_version.into(),
            status: status.into(),
            priority: fields.priority.into(),
            assignee: input::field(fields.assignee),
            parent: input::field(fields.parent),
            project: input::field(fields.project),
            milestone: input::field(fields.milestone),
            cycle: input::field(fields.cycle),
            due_date: input::field(fields.due),
            estimate: input::field(fields.estimate),
            rank_after: input::field(rank_after),
            rank_before: input::field(rank_before),
            labels: Field(None),
            add_labels: input::some(add_label),
            remove_labels: input::some(remove_label),
            expect: expect.into(),
        };
        if let Some(category) = category {
            let status = first_status(session, &issues, set.team.0.as_ref(), category).await?;
            set.status = Some(status).into();
        }
        if !attached.is_empty() {
            return attach(session, &issues, attached, set).await;
        }
        input::changes(&set, "--status or --add-label")?;
        if issues.len() == 1 {
            return session.show(Issue::update(&issues.remove(0), &set)).await;
        }
        session
            .show(Issues::update(&IssuesPatch { issues, set }))
            .await
    }
}

/// The name of the status that the category means for all of these issues.
async fn first_status(
    session: &ApiSession,
    issues: &[Ref],
    to_team: Option<&Ref>,
    category: Category,
) -> Result<Ref, Failure> {
    let mut teams = Vec::new();
    match to_team {
        Some(team) => teams.push(team.clone()),
        None => {
            for issue in issues {
                teams.push(session.send(&Issue::get(issue)).await?.team.into());
            }
        }
    }
    teams.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    teams.dedup();
    let mut names = Vec::new();
    for team in &teams {
        let team = session.send(&Team::get(team)).await?;
        names.push(status_of(&team, category)?.name.clone());
    }
    names.dedup();
    match names.as_slice() {
        [name] => Ok(name.as_str().into()),
        _ => Err(Failure::usage(format!(
            "The teams of these issues name this status differently: {}. Update the issues of one \
             team at a time.",
            names.join(", ")
        ))),
    }
}

pub fn status_of(team: &Team, category: Category) -> Result<&Status, Failure> {
    team.first(category).ok_or_else(|| {
        let why = format!("Team {} has no status of this category.", team.key);
        Failure::new(Exit::Conflict, why)
    })
}

/// Uploads attachments and merges them into one issue's description, using
/// optimistic concurrency when reading the current description.
async fn attach(
    session: &ApiSession,
    issues: &[Ref],
    files: Attached,
    mut set: IssuePatch,
) -> CommandResult {
    let [issue] = issues else {
        let why = "--attach is for one issue: a file belongs to the text that names it.";
        return Err(Failure::usage(why));
    };
    let key = session.command_key();
    let files = files.upload(session, &key).await?;
    let text = if let Field(Some(new)) = &set.description {
        new.as_ref().map(|new| new.0.clone())
    } else {
        let now = session.send(&Issue::get(issue)).await?;
        // The ids of the files come from the key. When all are in the text, an earlier run with
        // this key was saved, and its request cannot be sent again: the text has changed since.
        let text = now.description.as_deref().unwrap_or_default();
        if files.put_into(text) == text {
            let mut saved = session.answer(Issue::get(issue)).await?;
            saved.replayed = true;
            session.print(saved, Issue::text);
            if !session.json() {
                note("The first run of this command was saved. This one changed nothing.");
            }
            return Ok(());
        }
        if set.description_version.0.is_none() {
            set.description_version = Some(now.description_version).into();
        }
        now.description
    };
    set.description = markdown(Some(files.put_into(&text.unwrap_or_default())));
    session.show(Issue::update(issue, &set).key(key)).await
}
