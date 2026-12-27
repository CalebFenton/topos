use clap::Subcommand;
use jiff::civil::Date;
use topos_api::{Milestone, MilestonePatch, Name, NewMilestone, Position, Ref};

use crate::input::{self, Expected, OrNone, Sure};
use crate::output::Text;
use crate::topos::{Done, Topos};

/// The milestones of a project. To plan an issue use issue update --project NAME --milestone NAME.
#[derive(Subcommand)]
pub enum Command {
    /// List a project's milestones in their order.
    List {
        /// Project.
        #[arg(value_parser = input::name)]
        project: Ref,
    },
    /// Add a milestone to a project.
    #[command(
        after_help = "  toposctl milestone create \"Login rewrite\" Beta --target 2027-03-01"
    )]
    Create {
        /// Project.
        #[arg(value_parser = input::name)]
        project: Ref,
        /// Name.
        name: Name,
        /// Day: YYYY-MM-DD.
        #[arg(long, value_name = "DATE", value_parser = input::date)]
        target: Option<Date>,
        /// Place in the order; 0 is first (default: last).
        #[arg(long, value_name = "N", value_parser = input::number::<u32>)]
        position: Option<u32>,
    },
    /// Change a milestone of a project.
    Update {
        /// Project.
        #[arg(value_parser = input::name)]
        project: Ref,
        /// Milestone.
        #[arg(value_name = "NAME", value_parser = input::name)]
        milestone: Ref,
        /// New name.
        #[arg(long = "name", value_name = "NEW")]
        name: Option<Name>,
        /// Day: YYYY-MM-DD or none.
        #[arg(long, value_name = "DATE", value_parser = input::or_none(input::date))]
        target: Option<OrNone<Date>>,
        /// Place in the order; 0 is first.
        #[arg(long, value_name = "N", value_parser = input::number::<u32>)]
        position: Option<u32>,
        #[command(flatten)]
        expect: Expected,
    },
    /// Delete a milestone. Its issues stay in the project. This cannot be undone.
    Delete {
        /// Project.
        #[arg(value_parser = input::name)]
        project: Ref,
        /// Milestone.
        #[arg(value_name = "NAME", value_parser = input::name)]
        milestone: Ref,
        #[command(flatten)]
        sure: Sure,
    },
}

impl Command {
    pub async fn run(self, topos: &Topos) -> Done {
        match self {
            Self::List { project } => topos.show(Milestone::list(&project)).await,
            Self::Create {
                project,
                name,
                target,
                position,
            } => {
                let milestone = NewMilestone {
                    id: None.into(),
                    name,
                    target_date: target.map(Some).into(),
                    position: position.map(Position).into(),
                };
                topos.show(Milestone::create(&project, &milestone)).await
            }
            Self::Update {
                project,
                milestone,
                name,
                target,
                position,
                expect,
            } => {
                let patch = MilestonePatch {
                    name: name.into(),
                    target_date: input::field(target),
                    position: position.map(Position).into(),
                    expect: expect.into(),
                };
                input::changes(&patch, "--name or --target")?;
                let call = Milestone::update(&project, &milestone, &patch);
                topos.show(call).await
            }
            Self::Delete {
                project,
                milestone,
                sure,
            } => {
                let what = format!("This deletes the milestone \"{milestone}\" of \"{project}\".");
                sure.check(topos.dry_run(), what)?;
                let call = Milestone::delete(&project, &milestone);
                topos
                    .done(call, "Deleted", "milestone", milestone.as_str())
                    .await
            }
        }
    }
}

impl Text for Milestone {
    fn text(&self) -> String {
        let target = self.target_date.map(|day| format!("  target: {day}"));
        format!(
            "{}  {}{}",
            self.position,
            self.name,
            target.unwrap_or_default()
        )
    }
}
