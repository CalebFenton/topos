use clap::{Args, Subcommand};
use topos_api::{
    Call, Category, Color, Name, NewStatus, Position, Ref, Status, StatusDelete, StatusPatch,
};

use crate::input::{self, Confirm, Expected};
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// The statuses of a team. To move an issue use issue update --status.
#[derive(Subcommand)]
pub enum Command {
    /// List a team's statuses in their order: name, category.
    List {
        /// Team key (required); `--team KEY` works too.
        #[arg(value_name = "KEY", value_parser = input::name, required_unless_present = "team")]
        bare_team: Option<Ref>,
        /// Team key.
        #[arg(
            short = 'T', long, value_name = "KEY", value_parser = input::name, hide = true,
            conflicts_with = "bare_team"
        )]
        team: Option<Ref>,
    },
    /// Show one status of a team.
    Get {
        /// Status.
        #[arg(value_name = "NAME", value_parser = input::name)]
        status: Ref,
        /// Team key (required).
        #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
        team: Ref,
    },
    /// Add a status to a team.
    #[command(after_help = "  toposctl status create Blocked --team ENG --category started")]
    Create {
        /// Name.
        name: Name,
        /// Team key (required).
        #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
        team: Ref,
        /// backlog, unstarted, started, completed or canceled (required; it cannot change later).
        #[arg(long, value_name = "NAME", value_parser = input::word::<Category>)]
        category: Category,
        /// Tell a person when their agent moves an issue here.
        #[arg(long)]
        review: bool,
        #[command(flatten)]
        look: Look,
    },
    /// Change a status of a team.
    Update {
        /// Status.
        #[arg(value_name = "NAME", value_parser = input::name)]
        status: Ref,
        /// Team key (required).
        #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
        team: Ref,
        /// New name.
        #[arg(long = "name", value_name = "NEW")]
        name: Option<Name>,
        /// Tell a person when their agent moves an issue here: true or false.
        #[arg(long, value_name = "BOOL")]
        review: Option<bool>,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        expect: Expected,
    },
    /// Delete a status of a team. This cannot be undone.
    Delete {
        /// Status.
        #[arg(value_name = "NAME", value_parser = input::name)]
        status: Ref,
        /// Team key (required).
        #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
        team: Ref,
        /// Status for the issues that have this one.
        #[arg(long, value_name = "NAME", value_parser = input::name)]
        move_to: Option<Ref>,
        #[command(flatten)]
        confirm: Confirm,
    },
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args)]
pub struct Look {
    /// Place in the order; 0 is first (default: last).
    #[arg(long, value_name = "N", value_parser = input::number::<u32>)]
    position: Option<u32>,
    /// Color, such as #d97706.
    #[arg(long, value_name = "HEX")]
    color: Option<Color>,
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List { bare_team, team } => {
                let team = team.or(bare_team).expect("clap asks for one of them");
                session.show(Status::list(&team)).await
            }
            Self::Get { status, team } => {
                session
                    .show(Call::<Status>::get([
                        "teams",
                        team.as_str(),
                        "statuses",
                        status.as_str(),
                    ]))
                    .await
            }
            Self::Create {
                name,
                team,
                category,
                review,
                look,
            } => {
                let new = NewStatus {
                    id: None.into(),
                    name,
                    category,
                    position: look.position.map(Position).into(),
                    color: look.color.into(),
                    review: review.then_some(true).into(),
                };
                session.show(Status::create(&team, &new)).await
            }
            Self::Update {
                status,
                team,
                name,
                review,
                look,
                expect,
            } => {
                let patch = StatusPatch {
                    name: name.into(),
                    position: look.position.map(Position).into(),
                    color: look.color.into(),
                    review: review.into(),
                    expect: expect.into(),
                };
                input::changes(&patch, "--name or --position")?;
                session.show(Status::update(&team, &status, &patch)).await
            }
            Self::Delete {
                status,
                team,
                move_to,
                confirm,
            } => {
                let what = format!("This deletes the status \"{status}\" of team {team}.");
                confirm.check(session.dry_run(), what)?;
                let call = Status::delete(&team, &status, &StatusDelete { move_to });
                session
                    .done(call, "Deleted", "status", status.as_str())
                    .await
            }
        }
    }
}

impl Text for Status {
    fn text(&self) -> String {
        let category = serde_json::json!(self.category);
        let review = if self.review { "  tells a person" } else { "" };
        let category = category.as_str().unwrap_or_default();
        format!("{}  {category}{review}", self.name)
    }
}
