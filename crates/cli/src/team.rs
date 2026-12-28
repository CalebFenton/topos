use clap::{Args, Subcommand};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use topos_api::{CycleSchedule, Field, Name, NewTeam, Ref, Team, TeamKey, TeamPatch};

use crate::input::{self, Expected, OrNone};
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// Teams own issue keys, statuses and cycles.
#[derive(Subcommand)]
pub enum Command {
    /// List the teams.
    List,
    /// Show a team with its statuses.
    Get {
        /// Team key.
        #[arg(value_name = "KEY", value_parser = input::name)]
        team: Ref,
    },
    /// Create a team. Its key starts the keys of its issues.
    #[command(after_help = "  toposctl team create OPS Operations")]
    Create {
        /// Up to 10 letters and digits.
        key: TeamKey,
        /// Name.
        name: Name,
    },
    /// Change a team.
    Update(Update),
}

#[derive(Args)]
pub struct Update {
    /// Team key.
    #[arg(value_name = "KEY", value_parser = input::name)]
    team: Ref,
    /// New name.
    #[arg(long)]
    name: Option<Name>,
    /// New key; the old one still works.
    #[arg(long)]
    key: Option<TeamKey>,
    /// Status of new issues.
    #[arg(long, value_name = "NAME", value_parser = input::name)]
    default_status: Option<Ref>,
    /// Plan in cycles of 1 to 8 weeks; none stops that.
    #[arg(
        long, alias = "cycles", value_name = "N",
        value_parser = input::or_none(input::number::<u8>)
    )]
    cycle_weeks: Option<OrNone<u8>>,
    /// First day of a cycle (default: today).
    #[arg(long, value_name = "DATE", value_parser = input::date, requires = "cycle_weeks")]
    cycle_start: Option<Date>,
    /// Time zone of the days, such as Europe/Berlin (default: UTC).
    #[arg(long, value_name = "ZONE", requires = "cycle_weeks")]
    cycle_zone: Option<String>,
    #[command(flatten)]
    expect: Expected,
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List => session.show(Team::list()).await,
            Self::Get { team } => session.view(Team::get(&team)).await,
            Self::Create { key, name } => {
                let id = Field(None);
                session.show(Team::create(&NewTeam { id, key, name })).await
            }
            Self::Update(update) => update.run(session).await,
        }
    }
}

impl Update {
    async fn run(self, session: &ApiSession) -> CommandResult {
        let Self {
            team,
            name,
            key,
            default_status,
            cycle_weeks,
            cycle_start,
            cycle_zone,
            expect,
        } = self;
        let schedule = |weeks| CycleSchedule {
            weeks,
            starts_on: cycle_start
                .unwrap_or_else(|| Timestamp::now().to_zoned(TimeZone::UTC).date()),
            time_zone: cycle_zone.unwrap_or_else(|| "UTC".to_owned()),
        };
        let patch = TeamPatch {
            key: key.into(),
            name: name.into(),
            default_status: default_status.into(),
            cycles: cycle_weeks.map(|OrNone(weeks)| weeks.map(schedule)).into(),
            expect: expect.into(),
        };
        input::changes(&patch, "--name or --default-status")?;
        session.show(Team::update(&team, &patch)).await
    }
}

impl Text for Team {
    fn text(&self) -> String {
        let cycles = self.cycles.as_ref();
        let cycles = cycles.map(|cycles| format!("  cycles of {} weeks", cycles.weeks));
        format!(
            "{}  {}  new issues: {}{}",
            self.key,
            self.name,
            self.default_status,
            cycles.unwrap_or_default()
        )
    }

    fn whole(&self) -> String {
        let statuses = self.statuses.iter();
        let statuses = statuses.map(|status| format!("status: {}", status.text()));
        std::iter::once(self.text())
            .chain(statuses)
            .collect::<Vec<_>>()
            .join("\n")
    }
}
