use clap::Args;
use topos_api::{Call, CreateIssueQuery, Field, Issue, NewIssue, Ref, Title};
use uuid::Uuid;

use super::Fields;
use crate::file::Attached;
use crate::input::{self, Description, markdown};
use crate::retry_key;
use crate::session::{ApiSession, CommandResult};

#[derive(Args)]
pub struct Create {
    /// The title, as `-t` gives it.
    #[arg(value_name = "TITLE", required_unless_present = "title")]
    bare_title: Option<Title>,
    /// Team key (required).
    #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
    team: Ref,
    /// One line (required).
    #[arg(short, long, value_name = "TITLE", conflicts_with = "bare_title")]
    title: Option<Title>,
    #[command(flatten)]
    description: Description,
    /// Fixes the key: 42 makes ENG-42. Needs an admin or an agent of one.
    #[arg(long, value_name = "N", value_parser = input::number::<i32>)]
    number: Option<i32>,
    /// Status (default: the team's default status).
    #[arg(short, long, alias = "state", value_name = "NAME", value_parser = input::name)]
    status: Option<Ref>,
    /// Labels: `bug` for a defect. `label list` has them all.
    #[arg(
        long, aliases = ["labels", "add-label"], value_name = "NAME,...", value_delimiter = ',',
        value_parser = input::name
    )]
    label: Vec<Ref>,
    #[command(flatten)]
    fields: Fields,
    /// Issues that wait for this one.
    #[arg(long, value_name = "ID,...", value_delimiter = ',', value_parser = input::issue)]
    blocks: Vec<Ref>,
    /// Issues that this one waits for.
    #[arg(long, value_name = "ID,...", value_delimiter = ',', value_parser = input::issue)]
    blocked_by: Vec<Ref>,
    #[command(flatten)]
    attached: Attached,
    /// Create another, though the same command ran today.
    #[arg(long)]
    new: bool,
}

impl Create {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        let Self {
            bare_title,
            team,
            title,
            description,
            number,
            status,
            label,
            fields,
            blocks,
            blocked_by,
            attached,
            new,
        } = self;
        let text = description.text();
        let mut issue = NewIssue {
            r#ref: Field(None),
            id: Field(None),
            team,
            number: number.into(),
            title: title.or(bare_title).expect("clap asks for one of them"),
            description: markdown(text.clone()),
            status: status.into(),
            priority: fields.priority.into(),
            assignee: input::field(fields.assignee),
            parent: input::field(fields.parent),
            project: input::field(fields.project),
            milestone: input::field(fields.milestone),
            cycle: input::field(fields.cycle),
            due_date: input::field(fields.due),
            estimate: input::field(fields.estimate),
            labels: input::some(label),
            blocks: input::some(blocks),
            blocked_by: input::some(blocked_by),
        };
        let mut call = self::call(&issue);
        if !attached.is_empty() {
            // Include attached file bytes in the idempotency hash.
            let key = if new {
                Uuid::now_v7().to_string()
            } else {
                retry_key::of_create(&mut call, attached.bytes())
            };
            let key = session.key().unwrap_or(key);
            let files = attached.upload(session, &key).await?;
            issue.description = markdown(Some(files.put_into(&text.unwrap_or_default())));
            call = self::call(&issue).key(key);
        }
        session.create(call, new, Some(Issue::get)).await
    }
}

fn call(new: &NewIssue) -> Call<Issue> {
    Issue::create(new).query(&CreateIssueQuery { similar: true })
}
