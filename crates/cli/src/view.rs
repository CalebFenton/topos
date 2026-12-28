use clap::{Args, Subcommand};
use topos_api::{Call, GroupBy, Layout, Name, NewView, Ref, Sort, View, ViewPatch};

use crate::input::{self, Confirm, Expected};
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// Saved filters that everybody sees. To list what one shows: issue list --view NAME.
#[derive(Subcommand)]
pub enum Command {
    /// List the saved views and their filters.
    List,
    /// Show one view.
    Get {
        /// View.
        #[arg(value_name = "NAME", value_parser = input::name)]
        view: Ref,
    },
    /// Save a filter under a name.
    #[command(
        after_help = "  toposctl view create \"Urgent bugs\" --filter 'label:bug priority:urgent -category:completed,canceled'\n\
                      The filter has the terms of issue list."
    )]
    Create {
        /// Name.
        name: Name,
        #[command(flatten)]
        look: Look,
    },
    /// Change a saved view.
    Update {
        /// View.
        #[arg(value_name = "NAME", value_parser = input::name)]
        view: Ref,
        /// New name.
        #[arg(long = "name", value_name = "NEW")]
        name: Option<Name>,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        expect: Expected,
    },
    /// Delete a saved view for everybody. Its issues stay. This cannot be undone.
    Delete {
        /// View.
        #[arg(value_name = "NAME", value_parser = input::name)]
        view: Ref,
        #[command(flatten)]
        confirm: Confirm,
    },
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args)]
pub struct Look {
    /// Such as 'team:ENG label:bug'.
    #[arg(long, allow_hyphen_values = true)]
    filter: Option<String>,
    /// updated, created, completed, due, priority, estimate or rank; -FIELD reverses.
    #[arg(
        short = 'o', long, value_name = "FIELD", value_parser = input::word::<Sort>,
        allow_hyphen_values = true
    )]
    sort: Option<Sort>,
    /// status, workflow or none.
    #[arg(long, value_name = "HOW", value_parser = input::word::<GroupBy>)]
    group_by: Option<GroupBy>,
    /// list or board.
    #[arg(long, value_name = "HOW", value_parser = input::word::<Layout>)]
    layout: Option<Layout>,
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List => session.show(View::list()).await,
            Self::Get { view } => {
                session
                    .show(Call::<View>::get(["views", view.as_str()]))
                    .await
            }
            Self::Create { name, look } => {
                let new = NewView {
                    id: None.into(),
                    name,
                    filter: look.filter.into(),
                    sort: look.sort.into(),
                    group_by: look.group_by.into(),
                    layout: look.layout.into(),
                };
                session.show(View::create(&new)).await
            }
            Self::Update {
                view,
                name,
                look,
                expect,
            } => {
                let patch = ViewPatch {
                    name: name.into(),
                    filter: look.filter.into(),
                    sort: look.sort.into(),
                    group_by: look.group_by.into(),
                    layout: look.layout.into(),
                    expect: expect.into(),
                };
                input::changes(&patch, "--name or --filter")?;
                session.show(View::update(&view, &patch)).await
            }
            Self::Delete { view, confirm } => {
                let what = format!("This deletes the view \"{view}\" for everybody.");
                confirm.check(session.dry_run(), what)?;
                session
                    .done(View::delete(&view), "Deleted", "view", view.as_str())
                    .await
            }
        }
    }
}

impl Text for View {
    fn text(&self) -> String {
        format!(
            "{}  filter: {}  sort: {}",
            self.name,
            self.filter,
            self.sort.name()
        )
    }
}
