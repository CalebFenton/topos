use super::{Address, Filter, Span, Test};
use crate::link::site_of;
use crate::{Category, IssueId, IssueRow, RelationType, Status, StatusId, TeamId};

struct Around<'a> {
    category: &'a dyn Fn(StatusId) -> Category,
    status: &'a dyn Fn(IssueId) -> Option<StatusId>,
}

impl Around<'_> {
    fn waits(&self, issue: &IssueRow, how: RelationType) -> bool {
        let open = |status| (self.category)(status).is_open();
        let mut others = issue.parts.related(how).filter_map(self.status);
        open(issue.status_id) && others.any(open)
    }
}

impl Filter {
    /// Evaluates the filter in memory; `status` returns `None` for trashed issues.
    /// Parity with the store's SQL translation is tested in `crates/server/tests/it/filter.rs`.
    pub fn matches(
        &self,
        issue: &IssueRow,
        category: impl Fn(StatusId) -> Category,
        status: impl Fn(IssueId) -> Option<StatusId>,
    ) -> bool {
        let around = Around {
            category: &category,
            status: &status,
        };
        self.holds(issue, &around)
    }

    fn holds(&self, issue: &IssueRow, around: &Around<'_>) -> bool {
        self.terms
            .iter()
            .all(|term| term.test.matches(issue, around) != term.negated)
    }

    /// Reports whether any issue with `(team, status)` can satisfy this filter (used to pick board columns).
    pub fn admits(&self, team: TeamId, status: &Status) -> bool {
        self.terms.iter().all(|term| match &term.test {
            Test::Team(teams) => teams.contains(&team) != term.negated,
            Test::Status(statuses) => statuses.contains(&status.id) != term.negated,
            Test::Category(all) => all.contains(&status.category) != term.negated,
            Test::Any(any) => term.negated || any.iter().any(|one| one.admits(team, status)),
            _ => true,
        })
    }
}

impl Test {
    fn matches(&self, issue: &IssueRow, around: &Around<'_>) -> bool {
        let parts = &issue.parts;
        match self {
            Self::Key(ids) => ids.contains(&issue.id),
            Self::Team(teams) => teams.contains(&issue.team_id),
            Self::Status(statuses) => statuses.contains(&issue.status_id),
            Self::Category(all) => all.contains(&(around.category)(issue.status_id)),
            Self::Priority(priorities) => priorities.contains(&issue.priority),
            Self::Assignee(users) => users.contains(&issue.assignee_id),
            Self::Creator(users) => issue
                .created_by_user_id
                .is_some_and(|user| users.contains(&user)),
            Self::Label(labels) => labels.iter().any(|label| match label {
                Some(label) => parts.label_ids.contains(label),
                None => parts.label_ids.is_empty(),
            }),
            Self::ByAgent(agent) => agent.contains(&issue.created_by_is_agent),
            Self::Read(answers) => answers.contains(&issue.is_read()),
            Self::Parent(parents) => {
                // Issues with a trashed parent match `parent:none`.
                let trashed = |parent| (around.status)(parent).is_none();
                parents.contains(&issue.parent_id)
                    || parents.contains(&None) && issue.parent_id.is_some_and(trashed)
            }
            Self::Project(projects) => projects.contains(&issue.project_id),
            Self::Milestone(milestones) => milestones.contains(&issue.milestone_id),
            Self::Cycle(cycles) => cycles.contains(&issue.cycle_id),
            Self::Blocked(is) => is.contains(&around.waits(issue, RelationType::BlockedBy)),
            Self::Blocking(is) => is.contains(&around.waits(issue, RelationType::Blocks)),
            Self::Link(addresses) => addresses.iter().any(|address| match address {
                Some(address) => parts.links.iter().any(|url| address.has(url)),
                None => parts.links.is_empty(),
            }),
            Self::Created(spans) => spans.iter().any(|span| span.contains(issue.created_at)),
            Self::Updated(spans) => spans.iter().any(|span| span.contains(issue.updated_at)),
            Self::Completed(spans) => issue
                .times
                .completed_at
                .is_some_and(|at| spans.iter().any(|span| span.contains(at))),
            Self::Closed(spans) => issue
                .times
                .completed_at
                .or(issue.times.canceled_at)
                .is_some_and(|at| spans.iter().any(|span| span.contains(at))),
            Self::Due(days) => within(days, issue.due_date),
            Self::Estimate(sizes) => within(sizes, issue.estimate),
            Self::Trashed(answers) => answers.contains(&issue.trashed_at.is_some()),
            Self::Title(text) => issue.title.to_lowercase().contains(text),
            Self::Any(filters) => filters.iter().any(|filter| filter.holds(issue, around)),
        }
    }
}

impl Address {
    fn has(&self, url: &str) -> bool {
        match self {
            Self::Url(mine) => mine.as_str() == url,
            Self::Site(site) => {
                let below = site_of(url).strip_suffix(site.as_str());
                below.is_some_and(|below| below.is_empty() || below.ends_with('.'))
            }
        }
    }
}

fn within<T: PartialOrd + Copy>(spans: &[Option<Span<T>>], value: Option<T>) -> bool {
    spans.iter().any(|span| match (span, value) {
        (Some(span), Some(value)) => span.contains(value),
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    })
}
