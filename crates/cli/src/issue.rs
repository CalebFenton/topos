mod claim;
mod create;
mod show;
mod update;

use clap::{Args, Subcommand};
use topos_api::{
    DescriptionVersion, Followers, Issue, IssueContext, IssueQuery, Issues, MergeIssue, NewIssues,
    Priority, Ref, SearchResult, Sort,
};

use crate::change::history;
use crate::filter::{self, Term, filter};
use crate::input::{self, Confirm, OrNone};
use crate::search::{self, Which};
use crate::session::{ApiSession, CommandResult};

/// Read and change issues. The word `issue` may be left out: toposctl get ENG-12.
#[derive(Subcommand)]
pub enum Command {
    /// List issues, last updated first.
    List(Box<List>),
    /// Print an issue whole: description, links, relations, files, every comment, who edited what.
    /// Text that somebody wrote is indented.
    Get {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
        /// `get` prints the comments anyway.
        #[arg(long, hide = true)]
        comments: bool,
    },
    /// Create an issue, and print the issues that are most like it. The same command within a day
    /// returns the first issue.
    #[command(
        override_usage = "toposctl issue create --team KEY -t TITLE [FLAGS]",
        after_help = "  toposctl issue create --team ENG -t \"Login fails\" --label bug -r high --description-file draft.md"
    )]
    Create(Box<create::Create>),
    /// Create up to 50 issues: all or none.
    #[command(
        after_help = "  [{\"ref\":\"api\",\"team\":\"ENG\",\"title\":\"API\"},{\"team\":\"ENG\",\"title\":\"UI\",\"parent\":\"ref:api\",\"blockedBy\":[\"ref:api\"]}]\n\
                      Fields: ref team number title description status priority assignee parent project milestone \
                      cycle dueDate estimate labels blocks blockedBy. `ref` names an entry for the others."
    )]
    CreateMany {
        /// File with a JSON array of issues; - reads stdin.
        #[arg(value_name = "FILE", value_parser = input::json)]
        issues: serde_json::Value,
        /// Create them again, though the same command ran today.
        #[arg(long)]
        new: bool,
    },
    /// Change fields of one issue, or of up to 50 at once: all or none.
    #[command(
        after_help = "`none` clears a field.\n\n  toposctl issue update ENG-12 --status \"In Review\" --add-label ready\n\
                      To start work use issue claim. For a duplicate use relation create."
    )]
    Update(Box<update::Update>),
    /// Take an issue to work on. It moves to the team's first started status, only if it is open, not
    /// started, and not assigned to another person. Else exit 5 says who has it. The assignee stays
    /// as it is: that is the person whom an issue waits for, not who works on it.
    Claim {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Move an issue to the trash. `restore` brings it back for 30 days.
    Delete {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Bring an issue back from the trash. `list trashed:yes` shows what is there.
    Restore {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Merge an issue into another for good, which cannot be undone. Comments, links, relations and sub-issues move, and the
    /// old key leads to the other issue. To close a duplicate and keep both
    /// issues: `relation create ID duplicate_of OTHER`.
    #[command(override_usage = "toposctl issue merge ID --into ID --yes")]
    Merge {
        /// The issue that goes away.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
        /// The issue that stays.
        #[arg(long, value_name = "ID", value_parser = input::issue)]
        into: Ref,
        #[command(flatten)]
        confirm: Confirm,
    },
    /// Find issues like this one, such as duplicates. For a draft use `search`.
    Similar {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
        #[command(flatten)]
        which: Which,
    },
    /// List the replaced descriptions of an issue, or print the text of version N.
    Versions {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
        /// Version to print.
        #[arg(value_name = "N")]
        version: Option<Ref>,
    },
    /// List every change of an issue and its parts, oldest first.
    Activity {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Be told of comments and of the end of an issue. Needs a token of a person.
    Follow {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Stop following an issue. You still hear when somebody mentions you.
    Unfollow {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
}

#[derive(Args)]
#[command(after_help = "\
Flags take several values, comma-separated: any of them matches. All flags and FILTER terms must \
match. FILTER has more fields: key creator by read milestone cycle parent link blocked blocking \
created updated completed closed due estimate trashed. -field:value negates, `or` and ( ) group, \
field:none is empty, a bare word searches titles.

  toposctl issue list --team ENG --open -r urgent,high
  toposctl issue list blocked:no 'updated:>-7d' -label:triage -link:github.com")]
pub struct List {
    /// Terms such as blocked:no.
    #[arg(value_name = "FILTER")]
    terms: Vec<Term>,
    #[command(flatten)]
    flags: filter::Flags,
    /// Saved view.
    #[arg(long, value_name = "NAME", value_parser = input::name)]
    view: Option<Ref>,
    /// updated, created, completed, due, priority, estimate or rank; -FIELD reverses.
    #[arg(
        short = 'o', long, value_name = "FIELD", value_parser = input::word::<Sort>,
        allow_hyphen_values = true
    )]
    sort: Option<Sort>,
    /// 1 to 200 (default 50).
    #[arg(short, long, value_name = "N", value_parser = input::number::<u32>)]
    limit: Option<u32>,
    /// Every page.
    #[arg(long, conflicts_with = "cursor")]
    all: bool,
    /// Next page.
    #[arg(long)]
    cursor: Option<String>,
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten `Fields`.
#[derive(Args)]
struct Fields {
    /// urgent, high, medium, low or none.
    #[arg(short = 'r', long, value_name = "LEVEL", value_parser = input::word::<Priority>)]
    priority: Option<Priority>,
    /// The person it waits for, not who works on it.
    #[arg(short, long, value_name = "USER", value_parser = input::or_none(input::name))]
    assignee: Option<OrNone<Ref>>,
    /// Project.
    #[arg(short = 'P', long, value_name = "NAME", value_parser = input::or_none(input::name))]
    project: Option<OrNone<Ref>>,
    /// Milestone of the project.
    #[arg(long, value_name = "NAME", value_parser = input::or_none(input::name))]
    milestone: Option<OrNone<Ref>>,
    /// Makes it a sub-issue.
    #[arg(long, value_name = "ID", value_parser = input::or_none(input::issue))]
    parent: Option<OrNone<Ref>>,
    /// Number, active or next.
    #[arg(long, value_name = "N", value_parser = input::or_none(input::name))]
    cycle: Option<OrNone<Ref>>,
    /// YYYY-MM-DD.
    #[arg(long, alias = "due-date", value_name = "DATE", value_parser = input::or_none(input::date))]
    due: Option<OrNone<jiff::civil::Date>>,
    /// 0 to 1000.
    #[arg(long, value_name = "N", value_parser = input::or_none(input::number::<i32>))]
    estimate: Option<OrNone<i32>>,
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List(list) => list.run(session).await,
            Self::Get { issue, comments: _ } => get(session, &issue).await,
            Self::Create(create) => create.run(session).await,
            Self::CreateMany { issues, new } => {
                // Send raw JSON so the server reports per-entry validation errors.
                let mut call = Issues::create(&NewIssues { issues: Vec::new() });
                call.body = Some(serde_json::json!({ "issues": issues }));
                session.create(call, new, None).await
            }
            Self::Update(update) => update.run(session).await,
            Self::Claim { issue } => claim::claim(session, &issue).await,
            Self::Delete { issue } => {
                let name = issue.to_string();
                session
                    .done(Issue::trash(&issue), "Trashed", "issue", &name)
                    .await
            }
            Self::Restore { issue } => session.show(Issue::restore(&issue)).await,
            Self::Merge {
                issue,
                into,
                confirm,
            } => {
                let what = format!(
                    "Merging {issue} into {into} cannot be undone. To close it as a duplicate and \
                     keep both: toposctl relation create {issue} duplicate_of {into}\n"
                );
                confirm.check(session.dry_run(), what)?;
                session
                    .show(Issue::merge(&issue, &MergeIssue { into }))
                    .await
            }
            Self::Similar { issue, which } => {
                search::print(session, SearchResult::similar(&issue, &which.into())).await
            }
            Self::Versions { issue, version } => match version {
                None => session.show(DescriptionVersion::list(&issue)).await,
                Some(version) => {
                    session
                        .view(DescriptionVersion::get(&issue, &version))
                        .await
                }
            },
            Self::Activity { issue } => {
                // A missing issue is a bad filter to `GET /changes`, and not a 404.
                let issue = session.send(&Issue::get(&issue)).await?.key.into();
                session.say(&topos_api::Page {
                    items: history(session, &issue).await?,
                    next_cursor: None,
                    head: 0,
                });
                Ok(())
            }
            Self::Follow { issue } => session.show(Followers::follow(&issue, true)).await,
            Self::Unfollow { issue } => session.show(Followers::follow(&issue, false)).await,
        }
    }
}

impl List {
    async fn run(self, session: &ApiSession) -> CommandResult {
        let Self {
            terms,
            flags,
            view,
            sort,
            limit,
            all,
            cursor,
        } = self;
        let query = IssueQuery {
            filter: filter(&terms, &flags),
            view,
            // Default `--all` to `Created` order so concurrent edits cannot shift items across pages.
            sort: sort.or(all.then_some(Sort::Created)),
            limit: limit.or(all.then_some(200)),
            cursor,
        };
        session.list(Issue::list(&query), all).await
    }
}

async fn get(session: &ApiSession, issue: &Ref) -> CommandResult {
    let context = session.answer(IssueContext::get(issue)).await?;
    let history = if session.json() {
        Vec::new()
    } else {
        history(session, issue).await?
    };
    session.print(context, |context| show::whole(context, &history));
    Ok(())
}
