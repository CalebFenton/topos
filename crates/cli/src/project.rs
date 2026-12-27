use clap::{Args, Subcommand};
use jiff::civil::Date;
use topos_api::{Name, NewProject, Progress, Project, ProjectPatch, ProjectStatus, Ref};

use crate::input::{self, Description, Expected, OrNone, Rewrite, Sure, markdown};
use crate::output::Text;
use crate::topos::{Done, Topos};

/// Projects group issues of several teams. Their issues: issue list --project NAME.
#[derive(Subcommand)]
pub enum Command {
    /// List the projects: name, status, teams, lead, progress.
    List,
    /// Show a project with its description and milestones.
    Get {
        /// Project.
        #[arg(value_name = "NAME", value_parser = input::name)]
        project: Ref,
    },
    /// Create a project.
    #[command(
        after_help = "  toposctl project create \"Login rewrite\" --team ENG --lead me --target 2027-03-01"
    )]
    Create {
        /// Name.
        name: Name,
        /// Team keys (required).
        #[arg(
            short = 'T', long, value_name = "KEY,...", value_delimiter = ',', required = true,
            value_parser = input::name
        )]
        team: Vec<Ref>,
        #[command(flatten)]
        description: Description,
        #[command(flatten)]
        fields: Fields,
    },
    /// Change a project.
    Update(Box<Update>),
    /// Delete a project that has no issues. This cannot be undone.
    Delete {
        /// Project.
        #[arg(value_name = "NAME", value_parser = input::name)]
        project: Ref,
        #[command(flatten)]
        sure: Sure,
    },
    /// List the replaced descriptions of a project, or print the text of version N.
    Versions {
        /// Project.
        #[arg(value_name = "NAME", value_parser = input::name)]
        project: Ref,
        /// Version to print.
        #[arg(value_name = "N")]
        version: Option<Ref>,
    },
}

#[derive(Args)]
pub struct Update {
    /// Project.
    #[arg(value_name = "PROJECT", value_parser = input::name)]
    project: Ref,
    /// New name.
    #[arg(long)]
    name: Option<Name>,
    /// All its teams, in place of the present ones.
    #[arg(short = 'T', long, value_name = "KEY,...", value_delimiter = ',', value_parser = input::name)]
    team: Vec<Ref>,
    #[command(flatten)]
    fields: Fields,
    #[command(flatten)]
    text: Rewrite,
    #[command(flatten)]
    expect: Expected,
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten `Fields`.
#[derive(Args)]
pub struct Fields {
    /// backlog, planned, started, paused, completed or canceled.
    #[arg(short, long, value_name = "NAME", value_parser = input::word::<ProjectStatus>)]
    status: Option<ProjectStatus>,
    /// Username, me or none.
    #[arg(long, value_name = "USER", value_parser = input::or_none(input::name))]
    lead: Option<OrNone<Ref>>,
    /// First day: YYYY-MM-DD or none.
    #[arg(long, value_name = "DATE", value_parser = input::or_none(input::date))]
    start: Option<OrNone<Date>>,
    /// Last day: YYYY-MM-DD or none.
    #[arg(long, value_name = "DATE", value_parser = input::or_none(input::date))]
    target: Option<OrNone<Date>>,
}

impl Command {
    pub async fn run(self, topos: &Topos) -> Done {
        match self {
            Self::List => topos.show(Project::list()).await,
            Self::Get { project } => topos.view(Project::get(&project)).await,
            Self::Create {
                name,
                team,
                description,
                fields,
            } => {
                let project = NewProject {
                    id: None.into(),
                    name,
                    teams: team,
                    status: fields.status.into(),
                    lead: input::field(fields.lead),
                    start_date: input::field(fields.start),
                    target_date: input::field(fields.target),
                    description: markdown(description.text()),
                };
                topos.show(Project::create(&project)).await
            }
            Self::Update(update) => update.run(topos).await,
            Self::Delete { project, sure } => {
                sure.check(
                    topos.dry_run(),
                    format!("This deletes the project \"{project}\"."),
                )?;
                let call = Project::delete(&project);
                topos
                    .done(call, "Deleted", "project", project.as_str())
                    .await
            }
            Self::Versions { project, version } => match version {
                None => topos.show(Project::description_versions(&project)).await,
                Some(version) => {
                    let call = Project::description_version(&project, &version);
                    topos.view(call).await
                }
            },
        }
    }
}

impl Update {
    async fn run(self, topos: &Topos) -> Done {
        let Self {
            project,
            name,
            team,
            fields,
            text,
            expect,
        } = self;
        let patch = ProjectPatch {
            name: name.into(),
            teams: input::some(team),
            status: fields.status.into(),
            lead: input::field(fields.lead),
            start_date: input::field(fields.start),
            target_date: input::field(fields.target),
            description: markdown(text.description.text()),
            description_edits: input::edits(text.replace),
            description_version: text.description_version.into(),
            expect: expect.into(),
        };
        input::changes(&patch, "--status or --target")?;
        topos.show(Project::update(&project, &patch)).await
    }
}

impl Text for Project {
    fn text(&self) -> String {
        let status = serde_json::json!(self.status);
        let mut parts = vec![
            self.name.clone(),
            status.as_str().unwrap_or_default().to_owned(),
            self.teams.join(","),
            self.lead.clone().unwrap_or_else(|| "-".to_owned()),
        ];
        parts.extend(self.progress.map(|progress| progress.text()));
        parts.extend(self.target_date.map(|day| format!("target: {day}")));
        parts.join("  ")
    }

    fn whole(&self) -> String {
        let by = self.created_by.user.as_deref().unwrap_or("-");
        let client = &self.created_by.client;
        let mut lines = vec![self.text()];
        lines.extend(self.start_date.map(|day| format!("start: {day}")));
        lines.extend(
            self.milestones
                .iter()
                .map(|one| format!("milestone: {}", one.text())),
        );
        lines.push(format!("created: {} by {by} ({client})", self.created_at));
        lines.push(format!("updated: {}", self.updated_at));
        lines.push(format!("id: {}", self.id));
        lines.extend(self.description.as_ref().map(|text| {
            format!(
                "description_version: {}\n\n{text}",
                self.description_version
            )
        }));
        lines.join("\n")
    }
}

impl Text for Progress {
    fn text(&self) -> String {
        format!("{} of {} done", self.completed, self.total())
    }
}
