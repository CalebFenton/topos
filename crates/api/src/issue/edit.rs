use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::description::Rewrite;
use super::plan::Plan;
use super::{
    Issue, IssuePatch, IssueRow, NewIssue, Parts, Priority, ReadBy, ReadMark, RelationType,
    SubIssues,
};
use crate::{
    Actor, Category, Field, IssueId, LabelId, Names, Problem, Ref, Status, StatusId, Team, TeamId,
    Title, UnresolvedRef, UnresolvedRefs, UserId,
};

impl IssueRow {
    /// Converts the stored row into the handle-based API `Issue`; returns `None` if `names` lacks a referenced object.
    pub fn shown(
        &self,
        names: &Names,
        number: impl Fn(IssueId) -> Option<(TeamId, i32)>,
        sub_issues: SubIssues,
        base: &str,
    ) -> Option<Issue> {
        let key = |(team, number): (TeamId, i32)| {
            let team = names.team_of(team)?;
            Some(format!("{}-{number}", team.key))
        };
        // `Some(None)` = unset field; `None` = user ID missing from `names`.
        let username = |user: Option<UserId>| match user {
            Some(user) => Some(Some(names.user_of(user)?.username.clone())),
            None => Some(None),
        };
        let other = |issue| key(number(issue)?);
        let related = |how| self.parts.related(how).filter_map(other);
        let has = |label: LabelId| self.parts.label_ids.contains(&label);
        let labels = names.labels.iter().filter(|label| has(label.id));
        let status = names.status_of(self.status_id)?;
        let own_key = key((self.team_id, self.number))?;
        Some(Issue {
            id: self.id,
            url: format!("{base}/{own_key}"),
            team: names.team_of(self.team_id)?.key.clone(),
            key: own_key,
            title: self.title.clone(),
            description: self.description.clone(),
            description_version: self.description_version,
            status: status.name.clone(),
            category: status.category,
            priority: self.priority,
            assignee: username(self.assignee_id)?,
            labels: labels.map(|label| label.name.clone()).collect(),
            parent: self.parent_id.and_then(other),
            sub_issues,
            project: match self.project_id {
                Some(project) => Some(names.project_of(project)?.name.clone()),
                None => None,
            },
            milestone: match self.milestone_id {
                Some(milestone) => Some(names.milestone_of(milestone)?.name.clone()),
                None => None,
            },
            cycle: match self.cycle_id {
                Some(cycle) => Some(names.cycle_of(cycle)?.number.to_string()),
                None => None,
            },
            blocks: related(RelationType::Blocks).collect(),
            blocked_by: related(RelationType::BlockedBy).collect(),
            duplicate_of: related(RelationType::DuplicateOf).next(),
            duplicated_by: related(RelationType::DuplicatedBy).collect(),
            related: related(RelationType::Related).collect(),
            due_date: self.due_date,
            estimate: self.estimate,
            rank: self.rank,
            read: match (self.read.read_version, self.read.read_at) {
                (Some(version), Some(at)) => Some(ReadBy {
                    user: username(self.read.read_by_user_id)??,
                    version,
                    at,
                    current: self.read.read_current,
                }),
                _ => None,
            },
            created_by: Actor {
                user: username(self.created_by_user_id)?,
                agent: self.created_by_is_agent,
                client: self.created_by_client.clone(),
            },
            created_at: self.created_at,
            updated_at: self.updated_at,
            started_at: self.times.started_at,
            completed_at: self.times.completed_at,
            canceled_at: self.times.canceled_at,
            trashed_at: self.trashed_at,
            similar: Vec::new(),
        })
    }

    pub fn enter(&mut self, names: &Names, status: &Status, now: Timestamp) {
        if let Some(from) = names.status_of(self.status_id) {
            self.times = self.times.moved(from.category, status.category, now);
        }
        self.status_id = status.id;
        if status.category.is_open() {
            self.leave_completed_cycle(names);
        }
    }
}

impl IssueRow {
    /// Placeholder row in `team`'s default status; `team: None` is used only to continue validating remaining fields.
    fn blank(team: Option<&Team>, names: &Names, now: Timestamp) -> Self {
        let default = team.and_then(|team| {
            let mut statuses = team.statuses.iter();
            statuses.find(|status| status.name == team.default_status)
        });
        let nil = uuid::Uuid::nil();
        Self {
            id: IssueId::new(),
            team_id: team.map_or(TeamId(nil), |team| team.id),
            number: 0,
            title: String::new(),
            description: None,
            description_version: 0,
            status_id: default.map_or(StatusId(nil), |status| status.id),
            priority: Priority::default(),
            assignee_id: None,
            parent_id: None,
            project_id: None,
            milestone_id: None,
            cycle_id: None,
            due_date: None,
            estimate: None,
            rank: 0,
            created_by_user_id: names.me,
            created_by_is_agent: false,
            created_by_client: String::new(),
            created_at: now,
            updated_at: now,
            trashed_at: None,
            times: Times::default(),
            read: ReadMark::default(),
            parts: Parts::default(),
        }
    }

    fn relabel(&mut self, all: Option<Vec<LabelId>>, more: Vec<LabelId>, gone: &[LabelId]) {
        let mine = &mut self.parts.label_ids;
        if let Some(all) = all {
            *mine = all;
        }
        mine.extend(more);
        mine.retain(|label| !gone.contains(label));
        mine.sort_unstable();
        mine.dedup();
    }

    fn reword(&mut self, title: Option<String>, text: Rewrite) -> Result<(), Problem> {
        let version = self.description_version;
        text.apply(&mut self.description, &mut self.description_version)?;
        let title = title.filter(|title| *title != self.title);
        self.read.read_current &= title.is_none() && self.description_version == version;
        if let Some(title) = title {
            self.title = title;
        }
        Ok(())
    }

    /// Moves the issue to `team`, preserving status category so closed issues do not reopen.
    fn join(&mut self, names: &Names, team: &Team, now: Timestamp) {
        if let Some(from) = names.status_of(self.status_id) {
            let same = team
                .statuses
                .iter()
                .filter(|to| to.category == from.category);
            // Statuses are pre-ordered by position, so `min_by_key` picks exact name match else first.
            let name = from.name.to_lowercase();
            if let Some(to) = same.min_by_key(|to| to.name.to_lowercase() != name) {
                self.enter(names, to, now);
            }
        }
        self.team_id = team.id;
        self.number = 0;
        self.cycle_id = None;
    }
}

impl NewIssue {
    /// Builds a new row (rank unassigned, `number` 0 unless given) by applying the patch logic to
    /// a blank row.
    pub fn row(
        self,
        names: &Names,
        issue: impl Fn(&Ref) -> Option<IssueId>,
        agent: bool,
        client: &str,
        now: Timestamp,
    ) -> Result<IssueRow, Problem> {
        let Self {
            r#ref: _,
            id,
            team,
            number,
            title,
            description,
            status,
            priority,
            assignee,
            parent,
            project,
            milestone,
            cycle,
            due_date,
            estimate,
            labels,
            blocks,
            blocked_by,
        } = self;
        let patch = IssuePatch {
            title: Field(Some(title)),
            description,
            status,
            priority,
            assignee,
            parent,
            project,
            milestone,
            cycle,
            due_date,
            estimate,
            labels,
            ..IssuePatch::default()
        };
        let mut unresolved = UnresolvedRefs::default();
        let team = unresolved.check("team", names.team(&team));
        let mut blank = IssueRow::blank(team, names, now);
        blank.id = id.0.unwrap_or(blank.id);
        blank.number = number.or(0);
        blank.created_by_is_agent = agent;
        client.clone_into(&mut blank.created_by_client);
        let row = patch.change(blank, team, names, &issue, now, &mut unresolved);
        let mut relations = Vec::new();
        for (field, how, others) in [
            ("blocks", RelationType::Blocks, blocks),
            ("blocked_by", RelationType::BlockedBy, blocked_by),
        ] {
            let find = |other: &Ref| issue(other).ok_or_else(|| UnresolvedRef::issue(other));
            let found = unresolved.check_all(field, &others.or(Vec::new()), find);
            relations.extend(found.into_iter().map(|other| (how, other)));
        }
        unresolved.done()?;
        let mut row = row?;
        relations.sort_unstable();
        relations.dedup();
        row.parts.relations = relations;
        // New issues start at version 1 with times computed as an initial entry into their status.
        row.description_version = 1;
        if let Some(status) = names.status_of(row.status_id) {
            row.times = Times::default().entered(status.category, now);
        }
        Ok(row)
    }
}

impl IssuePatch {
    /// Applies the patch to `row` for both server writes and optimistic browser edits.
    /// Callers must enforce `expect` and parent-cycle checks separately.
    pub fn apply(
        self,
        row: &IssueRow,
        names: &Names,
        issue: impl Fn(&Ref) -> Option<IssueId>,
        rank: Option<i64>,
        now: Timestamp,
    ) -> Result<IssueRow, Problem> {
        let mut unresolved = UnresolvedRefs::default();
        let team = names.team_of(row.team_id);
        let after = self.change(row.clone(), team, names, issue, now, &mut unresolved);
        unresolved.done()?;
        let mut after = after?;
        after.rank = rank.unwrap_or(row.rank);
        if after != *row {
            after.updated_at = now;
        }
        Ok(after)
    }

    /// Accumulates missing references in `unresolved`; skips team-scoped lookups when `team` is `None`.
    fn change(
        self,
        mut row: IssueRow,
        team: Option<&Team>,
        names: &Names,
        issue: impl Fn(&Ref) -> Option<IssueId>,
        now: Timestamp,
        unresolved: &mut UnresolvedRefs,
    ) -> Result<IssueRow, Problem> {
        let Self {
            team: to_team,
            title,
            description,
            description_edits,
            description_version,
            status,
            priority,
            assignee,
            parent,
            project,
            milestone,
            cycle,
            due_date,
            labels,
            add_labels,
            remove_labels,
            estimate,
            // Handled by `apply` (rank) and the store (`expect`).
            rank_after: _,
            rank_before: _,
            expect: _,
        } = self;
        // Resolve team before status and cycle, which are team-scoped.
        let team = match &to_team.0 {
            Some(to) => unresolved.check("team", names.team(to)),
            None => team,
        };
        if let Some(team) = team.filter(|team| team.id != row.team_id) {
            row.join(names, team, now);
        }
        if let (Some(team), Some(status)) = (team, &status.0)
            && let Some(status) = unresolved.check("status", names.status(team, status))
        {
            row.enter(names, status, now);
        }
        match &assignee.0 {
            Some(Some(user)) => {
                let found = unresolved.check("assignee", names.active_user(user));
                row.assignee_id = found.map(|user| user.id);
            }
            Some(None) => row.assignee_id = None,
            None => {}
        }
        match &parent.0 {
            Some(Some(parent)) => {
                let found = issue(parent).ok_or_else(|| UnresolvedRef::issue(parent));
                row.parent_id = unresolved.check("parent", found);
            }
            Some(None) => row.parent_id = None,
            None => {}
        }
        let plan = Plan {
            project,
            milestone,
            cycle,
        };
        plan.apply(&mut row, team, names, unresolved);
        let mut found = |field, labels: Field<Vec<Ref>>| {
            let find = |label: &Ref| names.label(label).map(|label| label.id);
            labels.0.map(|all| unresolved.check_all(field, &all, find))
        };
        row.relabel(
            found("labels", labels),
            found("add_labels", add_labels).unwrap_or_default(),
            &found("remove_labels", remove_labels).unwrap_or_default(),
        );
        row.priority = priority.or(row.priority);
        row.due_date = due_date.or(row.due_date);
        row.estimate = estimate.or(row.estimate);
        let text = Rewrite {
            whole: description.0,
            edits: description_edits.0,
            read: description_version.0,
        };
        row.reword(title.0.map(Title::into_inner), text)?;
        Ok(row)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Times {
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub canceled_at: Option<Timestamp>,
}

impl Times {
    /// Transitions timestamps across categories; stays unchanged when moving within the same category.
    #[must_use]
    pub fn moved(self, from: Category, to: Category, now: Timestamp) -> Self {
        if from == to {
            return self;
        }
        self.entered(to, now)
    }

    #[must_use]
    pub fn entered(self, category: Category, now: Timestamp) -> Self {
        let started_at = self.started_at;
        match category {
            Category::Backlog | Category::Unstarted => Self::default(),
            Category::Started => Self {
                started_at: started_at.or(Some(now)),
                ..Self::default()
            },
            Category::Completed => Self {
                started_at,
                completed_at: Some(now),
                canceled_at: None,
            },
            Category::Canceled => Self {
                started_at,
                completed_at: None,
                canceled_at: Some(now),
            },
        }
    }
}
