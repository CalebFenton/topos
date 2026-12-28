use clap::Subcommand;
use topos_api::{Cycle, CycleState, Ref};

use crate::input;
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// The cycles of a team. To plan an issue use issue update --cycle; team update --cycle-weeks turns
/// them on.
#[derive(Subcommand)]
pub enum Command {
    /// List a team's cycles.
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
    /// Show one cycle: its number, active or next. Its issues: issue list --team KEY --cycle active.
    Get {
        /// Number, active or next.
        #[arg(value_name = "N", value_parser = input::name)]
        cycle: Ref,
        /// Team key (required).
        #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
        team: Ref,
    },
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List { bare_team, team } => {
                let team = team.or(bare_team).expect("clap asks for one of them");
                session.show(Cycle::list(&team)).await
            }
            Self::Get { cycle, team } => session.show(Cycle::get(&team, &cycle)).await,
        }
    }
}

impl Text for Cycle {
    fn text(&self) -> String {
        let state = match self.state {
            CycleState::Upcoming => "upcoming",
            CycleState::Active => "active",
            CycleState::Completed => "completed",
        };
        let (team, number, from, to) = (&self.team, self.number, self.starts_on, self.ends_on);
        let progress = self
            .progress
            .map(|progress| format!("  {}", progress.text()));
        let progress = progress.unwrap_or_default();
        format!("{team} cycle {number}  {state}  {from} to {to}{progress}")
    }
}
