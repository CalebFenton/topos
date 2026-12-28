use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    Cycle, CycleId, CycleState, FieldCode, FieldViolation, Label, Milestone, MilestoneId, Problem,
    ProblemType, Project, ProjectId, Ref, Status, StatusId, Team, TeamId, User, UserId, View,
    Workspace,
};

/// All non-issue workspace metadata, loaded in one query and synced whole to browsers.
/// Resolves every handle except issue keys.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Names {
    #[serde(skip)]
    pub me: Option<UserId>,
    pub workspace: Workspace,
    /// Sorted by key; each team's statuses are sorted by position.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<Team>,
    /// Current and historical team keys.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub team_keys: Vec<(TeamId, String)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<Label>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<View>,
    /// Sorted by name; omits `description` and `progress`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<Project>,
    /// Sorted by team and number; only completed cycles carry `progress`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cycles: Vec<Cycle>,
    /// Active and former members, sorted by username.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub users: Vec<User>,
    /// Current and historical usernames.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub usernames: Vec<(UserId, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedRef {
    message: String,
    candidates: Vec<String>,
}

impl Names {
    pub fn team(&self, team: &Ref) -> Result<&Team, UnresolvedRef> {
        let mut now = self.teams.iter();
        let mut before = self.team_keys.iter();
        now.find(|found| team.names(found.id.0, &found.key))
            .or_else(|| {
                let (id, _) = before.find(|(id, key)| team.names(id.0, key))?;
                self.team_of(*id)
            })
            .ok_or_else(|| {
                let keys = self.teams.iter().map(|found| found.key.as_str());
                UnresolvedRef::new("team", team, keys)
            })
    }

    pub fn status<'a>(&self, team: &'a Team, status: &Ref) -> Result<&'a Status, UnresolvedRef> {
        let mut statuses = team.statuses.iter();
        statuses
            .find(|found| status.names(found.id.0, &found.name))
            .ok_or_else(|| UnresolvedRef {
                message: format!("Team {} has no status \"{status}\".", team.key),
                candidates: nearest(
                    status.as_str(),
                    team.statuses.iter().map(|s| s.name.as_str()),
                ),
            })
    }

    /// All statuses matching `status` across every team.
    pub fn statuses(&self, status: &Ref) -> Result<Vec<StatusId>, UnresolvedRef> {
        let all = || self.teams.iter().flat_map(|team| &team.statuses);
        let found: Vec<_> = all()
            .filter(|found| status.names(found.id.0, &found.name))
            .map(|found| found.id)
            .collect();
        if found.is_empty() {
            let names = all().map(|found| found.name.as_str());
            return Err(UnresolvedRef::new("status", status, names));
        }
        Ok(found)
    }

    pub fn label(&self, label: &Ref) -> Result<&Label, UnresolvedRef> {
        let mut labels = self.labels.iter();
        labels
            .find(|found| label.names(found.id.0, &found.name))
            .ok_or_else(|| {
                let names = self.labels.iter().map(|found| found.name.as_str());
                UnresolvedRef::new("label", label, names)
            })
    }

    pub fn view(&self, view: &Ref) -> Result<&View, UnresolvedRef> {
        let mut views = self.views.iter();
        views
            .find(|found| view.names(found.id.0, &found.name))
            .ok_or_else(|| {
                let names = self.views.iter().map(|found| found.name.as_str());
                UnresolvedRef::new("view", view, names)
            })
    }

    pub fn project(&self, project: &Ref) -> Result<&Project, UnresolvedRef> {
        let mut projects = self.projects.iter();
        projects
            .find(|found| project.names(found.id.0, &found.name))
            .ok_or_else(|| {
                let names = self.projects.iter().map(|found| found.name.as_str());
                UnresolvedRef::new("project", project, names)
            })
    }

    pub fn milestone(
        &self,
        project: Option<ProjectId>,
        milestone: &Ref,
    ) -> Result<&Milestone, UnresolvedRef> {
        let Some(project) = project.and_then(|id| self.project_of(id)) else {
            return Err(UnresolvedRef {
                message: "An issue without a project has no milestone. Name its `project` too."
                    .to_owned(),
                candidates: Vec::new(),
            });
        };
        let mut milestones = project.milestones.iter();
        milestones
            .find(|found| milestone.names(found.id.0, &found.name))
            .ok_or_else(|| UnresolvedRef {
                message: format!(
                    "Project \"{}\" has no milestone \"{milestone}\".",
                    project.name
                ),
                candidates: nearest(
                    milestone.as_str(),
                    project.milestones.iter().map(|one| one.name.as_str()),
                ),
            })
    }

    /// All milestones matching `milestone` across every project.
    pub fn milestones(&self, milestone: &Ref) -> Result<Vec<MilestoneId>, UnresolvedRef> {
        let all = || self.projects.iter().flat_map(|project| &project.milestones);
        let found: Vec<_> = all()
            .filter(|found| milestone.names(found.id.0, &found.name))
            .map(|found| found.id)
            .collect();
        if found.is_empty() {
            let names = all().map(|found| found.name.as_str());
            return Err(UnresolvedRef::new("milestone", milestone, names));
        }
        Ok(found)
    }

    pub fn cycles_of(&self, team: &Team) -> impl Iterator<Item = &Cycle> {
        self.cycles.iter().filter(|cycle| cycle.team == team.key)
    }

    /// First non-completed cycle for `team` (active if one exists, otherwise next upcoming).
    pub fn open_cycle(&self, team: &str) -> Option<&Cycle> {
        let mut cycles = self.cycles.iter().filter(|cycle| cycle.team == team);
        cycles.find(|cycle| cycle.state != CycleState::Completed)
    }

    pub fn cycle(&self, team: &Team, cycle: &Ref) -> Result<&Cycle, UnresolvedRef> {
        let mut cycles = self.cycles_of(team);
        cycles
            .find(|found| self.is_cycle(cycle, found))
            .ok_or_else(|| {
                let message = format!("Team {} has no cycle \"{cycle}\".", team.key);
                self.no_cycle(message, &team.key)
            })
    }

    /// Resolves a cycle for issue assignment, rejecting completed cycles.
    pub fn cycle_to_fill(&self, team: &Team, cycle: &Ref) -> Result<&Cycle, UnresolvedRef> {
        let found = self.cycle(team, cycle)?;
        if found.state == CycleState::Completed {
            let Cycle { team, number, .. } = found;
            let message = format!("Cycle {number} of {team} is completed.");
            return Err(self.no_cycle(message, team));
        }
        Ok(found)
    }

    /// Matching cycles across every team. `active` and `next` return empty instead of erroring when none exist.
    pub fn cycles(&self, cycle: &Ref) -> Result<Vec<CycleId>, UnresolvedRef> {
        let found = self.cycles.iter().filter(|one| self.is_cycle(cycle, one));
        let found: Vec<_> = found.map(|cycle| cycle.id).collect();
        let word = cycle.as_str().to_lowercase();
        if found.is_empty() && !matches!(word.as_str(), "active" | "next") {
            let message = format!("No team has a cycle \"{cycle}\".");
            let candidates = vec!["active".to_owned(), "next".to_owned()];
            return Err(UnresolvedRef {
                message,
                candidates,
            });
        }
        Ok(found)
    }

    fn is_cycle(&self, named: &Ref, cycle: &Cycle) -> bool {
        match named.as_str().to_lowercase().as_str() {
            "active" => cycle.state == CycleState::Active,
            "next" => {
                let mut ahead = self.cycles.iter().filter(|other| {
                    other.team == cycle.team && other.state == CycleState::Upcoming
                });
                ahead.next().is_some_and(|next| next.id == cycle.id)
            }
            _ => named.names(cycle.id.0, &cycle.number.to_string()),
        }
    }

    fn no_cycle(&self, message: String, team: &str) -> UnresolvedRef {
        let open = self
            .cycles
            .iter()
            .filter(|cycle| cycle.team == team && cycle.state != CycleState::Completed);
        UnresolvedRef {
            message,
            candidates: open.map(|cycle| cycle.number.to_string()).collect(),
        }
    }

    /// Resolves any member (including former members) by ID, email, or current/historical username.
    pub fn user(&self, user: &Ref) -> Result<&User, UnresolvedRef> {
        self.find_user(user, |_| true)
    }

    pub fn active_user(&self, user: &Ref) -> Result<&User, UnresolvedRef> {
        self.find_user(user, |found| found.active)
    }

    fn find_user(&self, user: &Ref, allowed: fn(&User) -> bool) -> Result<&User, UnresolvedRef> {
        let me = self.me.filter(|_| user.as_str().eq_ignore_ascii_case("me"));
        let mut users = self.users.iter().filter(|found| allowed(found));
        users
            .clone()
            .find(|found| {
                me == Some(found.id)
                    || user.names(found.id.0, &found.username)
                    || user.names(found.id.0, &found.email)
            })
            .or_else(|| {
                let mut before = self.usernames.iter();
                let (id, _) = before.find(|(_, name)| user.names(Uuid::nil(), name))?;
                users.clone().find(|found| found.id == *id)
            })
            .ok_or_else(|| {
                let names: Vec<_> = users.by_ref().map(|u| u.username.as_str()).collect();
                UnresolvedRef::new("active user", user, names.into_iter())
            })
    }

    /// ID lookups return `None` when a browser receives an issue row ahead of updated `Names`.
    pub fn team_of(&self, id: TeamId) -> Option<&Team> {
        self.teams.iter().find(|team| team.id == id)
    }

    pub fn status_of(&self, id: StatusId) -> Option<&Status> {
        let mut statuses = self.teams.iter().flat_map(|team| &team.statuses);
        statuses.find(|status| status.id == id)
    }

    pub fn project_of(&self, id: ProjectId) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn milestone_of(&self, id: MilestoneId) -> Option<&Milestone> {
        let mut milestones = self.projects.iter().flat_map(|project| &project.milestones);
        milestones.find(|milestone| milestone.id == id)
    }

    pub fn cycle_of(&self, id: CycleId) -> Option<&Cycle> {
        self.cycles.iter().find(|cycle| cycle.id == id)
    }

    pub fn user_of(&self, id: UserId) -> Option<&User> {
        self.users.iter().find(|user| user.id == id)
    }
}

impl UnresolvedRef {
    fn new<'a>(what: &str, given: &Ref, handles: impl Iterator<Item = &'a str>) -> Self {
        let mut handles: Vec<_> = handles.collect();
        handles.sort_unstable();
        handles.dedup();
        let more = match handles.len() {
            0 => " There is none yet.".to_owned(),
            all if all > NEAREST => format!(" The nearest {NEAREST} of {all} follow."),
            _ => String::new(),
        };
        Self {
            message: format!("No {what} \"{given}\".{more}"),
            candidates: nearest(given.as_str(), handles.into_iter()),
        }
    }

    pub fn issue(given: &Ref) -> Self {
        let message = if given.issue_key().is_some() || given.id().is_some() {
            format!("No issue {given}.")
        } else {
            format!("\"{given}\" is not an issue key such as ENG-12.")
        };
        Self {
            message,
            candidates: Vec::new(),
        }
    }

    pub fn in_path(self) -> Problem {
        Problem {
            candidates: self.candidates,
            ..Problem::new(ProblemType::NotFound, self.message)
        }
    }

    pub fn in_field(self, field: impl Into<String>) -> FieldViolation {
        FieldViolation {
            candidates: self.candidates,
            ..FieldViolation::new(field, FieldCode::UnknownReference, self.message)
        }
    }
}

/// Accumulates reference-resolution errors across a request so one 422 reports all of them.
#[derive(Debug, Default)]
pub struct UnresolvedRefs(Vec<FieldViolation>);

impl UnresolvedRefs {
    pub fn check<T>(&mut self, field: &str, found: Result<T, UnresolvedRef>) -> Option<T> {
        found
            .map_err(|unresolved| self.0.push(unresolved.in_field(field)))
            .ok()
    }

    pub fn check_all<T>(
        &mut self,
        field: &str,
        given: &[Ref],
        find: impl Fn(&Ref) -> Result<T, UnresolvedRef>,
    ) -> Vec<T> {
        let places = given.iter().enumerate();
        places
            .filter_map(|(place, one)| self.check(&format!("{field}[{place}]"), find(one)))
            .collect()
    }

    pub fn done(self) -> Result<(), Problem> {
        if self.0.is_empty() {
            return Ok(());
        }
        Err(self.into_problem())
    }

    pub fn into_problem(self) -> Problem {
        Problem::invalid(self.0)
    }
}

/// How many candidates an error names.
const NEAREST: usize = 10;

fn nearest<'a>(given: &str, handles: impl Iterator<Item = &'a str>) -> Vec<String> {
    let given = given.to_lowercase();
    let mut scored: Vec<_> = handles
        .map(|handle| (strsim::jaro_winkler(&given, &handle.to_lowercase()), handle))
        .collect();
    scored.sort_by(|(a, x), (b, y)| b.total_cmp(a).then_with(|| x.cmp(y)));
    scored.dedup_by(|a, b| a.1 == b.1);
    scored
        .into_iter()
        .take(NEAREST)
        .map(|(_, handle)| handle.to_owned())
        .collect()
}
