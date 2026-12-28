//! The row of an issue that is not created yet, and the request that creates it.

use jiff::Timestamp;
use topos_api::replica::Replica;
use topos_api::{
    CycleState, Field as Given, IssueId, IssuePatch, IssueRow, Markdown, Names, NewIssue, Parts,
    Priority, ReadMark, Ref, StatusId, Team, TeamId, Times, Title,
};
use uuid::Uuid;

/// The issue that a person writes is a row like any other, so that the pickers and the rules of an
/// edit serve it too. Its `id` is also the `Idempotency-Key`: a create that is sent again after a
/// lost answer makes no second issue. [`fitted`] gives it a team and a status.
fn blank(team: Option<TeamId>) -> IssueRow {
    let now = Timestamp::now();
    IssueRow {
        id: IssueId::new(),
        team_id: team.unwrap_or(TeamId(Uuid::nil())),
        number: 0,
        title: String::new(),
        description: None,
        description_version: 0,
        status_id: StatusId(Uuid::nil()),
        priority: Priority::None,
        assignee_id: None,
        parent_id: None,
        project_id: None,
        milestone_id: None,
        cycle_id: None,
        due_date: None,
        estimate: None,
        rank: 0,
        created_by_user_id: None,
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

fn default_status(team: &Team) -> Option<StatusId> {
    let mut statuses = team.statuses.iter();
    let default = statuses.find(|status| status.name == team.default_status);
    default.map(|status| status.id)
}

/// The draft as the workspace takes it now: what it names can be gone since it was written. The
/// form does not show such a thing, and the server refuses it.
pub(super) fn fitted(mut row: IssueRow, replica: &Replica) -> IssueRow {
    let names = replica.names();
    if names.me.is_none() {
        // Nothing is known before the workspace is loaded.
        return row;
    }
    let known = names.team_of(row.team_id);
    if let Some(team) = known.or_else(|| names.teams.first()) {
        row.team_id = team.id;
        if team
            .statuses
            .iter()
            .all(|status| status.id != row.status_id)
        {
            row.status_id = default_status(team).unwrap_or(row.status_id);
        }
    }
    let known = &names.labels;
    let label_ids = &mut row.parts.label_ids;
    label_ids.retain(|id| known.iter().any(|label| label.id == *id));
    let is_active = |id| names.user_of(id).is_some_and(|user| user.active);
    row.assignee_id = row.assignee_id.filter(|id| is_active(*id));
    row.parent_id = row.parent_id.filter(|id| replica.issue(*id).is_some());
    let project = row.project_id.and_then(|id| names.project_of(id));
    row.project_id = project.map(|project| project.id);
    let milestones = project.map_or(&[][..], |project| &project.milestones);
    let has = |id| milestones.iter().any(|milestone| milestone.id == id);
    row.milestone_id = row.milestone_id.filter(|id| has(*id));
    let team = names.team_of(row.team_id).map(|team| &team.key);
    let cycle = row.cycle_id.and_then(|id| names.cycle_of(id));
    let cycle =
        cycle.filter(|cycle| Some(&cycle.team) == team && cycle.state != CycleState::Completed);
    row.cycle_id = cycle.map(|cycle| cycle.id);
    row
}

/// Follows the rules of an edit: another team maps the status, another project drops the
/// milestone. A status that nobody chose stays the default of whichever team.
pub(super) fn changed(row: &IssueRow, patch: IssuePatch, names: &Names) -> Option<IssueRow> {
    let chooses_status = !patch.status.is_absent();
    let before = names.team_of(row.team_id).and_then(default_status);
    let mut after = patch
        .apply(row, names, |_| None, None, row.created_at)
        .ok()?;
    if after.team_id != row.team_id && before == Some(row.status_id) && !chooses_status {
        let default = names.team_of(after.team_id).and_then(default_status);
        after.status_id = default.unwrap_or(after.status_id);
    }
    Some(after)
}

/// A draft keeps its words under another parent, and takes that one's team and project.
pub(super) fn begin(
    draft: Option<IssueRow>,
    parent: Option<&IssueRow>,
    team: Option<TeamId>,
) -> IssueRow {
    let start = draft.unwrap_or_else(|| blank(team));
    match parent {
        Some(parent) if start.parent_id != Some(parent.id) => IssueRow {
            parent_id: Some(parent.id),
            team_id: parent.team_id,
            status_id: StatusId(Uuid::nil()),
            project_id: parent.project_id,
            milestone_id: None,
            cycle_id: None,
            ..start
        },
        _ => start,
    }
}

/// Another issue with the same fields.
pub(super) fn next(row: IssueRow) -> IssueRow {
    IssueRow {
        id: IssueId::new(),
        title: String::new(),
        description: None,
        ..row
    }
}

pub(super) fn request(row: IssueRow, title: Title) -> NewIssue {
    fn named(id: Option<impl ToString>) -> Given<Option<Ref>> {
        Some(id.map(|id| id.to_string().into())).into()
    }
    let labels = row.parts.label_ids.iter();
    NewIssue {
        r#ref: None.into(),
        id: Some(row.id).into(),
        team: row.team_id.to_string().into(),
        number: None.into(),
        title,
        description: Some(row.description.map(Markdown)).into(),
        status: Some(row.status_id.to_string().into()).into(),
        priority: Some(row.priority).into(),
        assignee: named(row.assignee_id),
        project: named(row.project_id),
        milestone: named(row.milestone_id),
        cycle: named(row.cycle_id),
        parent: named(row.parent_id),
        due_date: Some(row.due_date).into(),
        estimate: Some(row.estimate).into(),
        labels: Some(labels.map(|id| id.to_string().into()).collect()).into(),
        blocks: None.into(),
        blocked_by: None.into(),
    }
}

#[cfg(test)]
mod tests {
    use topos_api::replica::{Event, Rows};
    use topos_api::{
        Category, Color, Cycle, CycleId, MilestoneId, ProjectId, Status, SyncRows, UserId,
    };

    use serde_json::json;

    use super::*;

    fn replica(names: Names, issues: Vec<IssueRow>) -> Replica {
        let mut rows = Rows::default();
        rows.merge(SyncRows {
            names: Some(Box::new(names)),
            issues,
            ..SyncRows::default()
        });
        let mut replica = Replica::default();
        replica.apply(Event::Loaded {
            seq: 1,
            me: Some(UserId::new()),
            rows: Box::new(rows),
        });
        replica
    }

    fn team(key: &str, default_status: &str) -> Team {
        let status = |(position, name): (i32, &str)| Status {
            id: StatusId::new(),
            name: name.to_owned(),
            category: Category::Unstarted,
            position,
            color: Color(String::new()),
            review: false,
        };
        Team {
            id: TeamId::new(),
            key: key.to_owned(),
            name: key.to_owned(),
            default_status: default_status.to_owned(),
            cycles: None,
            statuses: (0..).zip(["Todo", "Ready"]).map(status).collect(),
        }
    }

    #[test]
    fn a_draft_takes_the_default_status_of_its_team_until_a_person_chooses_one() {
        let names = Names {
            teams: vec![team("ENG", "Todo"), team("OPS", "Ready")],
            ..Names::default()
        };
        let [eng, ops] = &names.teams[..] else {
            panic!("two teams");
        };
        let gone = IssueRow {
            team_id: TeamId::new(),
            status_id: StatusId::new(),
            ..begin(None, None, None)
        };
        let row = fitted(gone, &replica(names.clone(), Vec::new()));
        assert_eq!((row.team_id, row.status_id), (eng.id, eng.statuses[0].id));

        let to_ops = || IssuePatch {
            team: Some("OPS".into()).into(),
            ..IssuePatch::default()
        };
        let moved = changed(&row, to_ops(), &names).unwrap();
        assert_eq!(
            (moved.team_id, moved.status_id),
            (ops.id, ops.statuses[1].id)
        );

        let chosen = IssuePatch {
            status: Some("Ready".into()).into(),
            ..IssuePatch::default()
        };
        let chosen = changed(&row, chosen, &names).unwrap();
        let moved = changed(&chosen, to_ops(), &names).unwrap();
        assert_eq!(moved.status_id, ops.statuses[1].id);
        let back = IssuePatch {
            team: Some("ENG".into()).into(),
            status: Some("Ready".into()).into(),
            ..IssuePatch::default()
        };
        let back = changed(&moved, back, &names).unwrap();
        assert_eq!(back.status_id, eng.statuses[1].id);
    }

    #[test]
    fn a_draft_leaves_out_what_is_gone_from_the_workspace() {
        let at = Timestamp::UNIX_EPOCH;
        let project = |milestone: MilestoneId| {
            let id = ProjectId::new();
            let milestones = json!([{
                "id": milestone, "project": id, "name": "Beta", "targetDate": null, "position": 0,
            }]);
            serde_json::from_value(json!({
                "id": id, "name": id, "status": "started", "lead": null, "teams": ["ENG"],
                "startDate": null, "targetDate": null, "milestones": milestones,
                "descriptionVersion": 1, "progress": null, "createdAt": at, "updatedAt": at,
                "createdBy": { "user": "ann", "agent": false, "client": "web" },
            }))
            .unwrap()
        };
        let user = |active: bool| {
            let user = json!({
                "id": UserId::new(), "username": "ann", "name": "Ann", "email": "ann@example.com",
                "role": "member", "active": active, "mail": true,
            });
            serde_json::from_value(user).unwrap()
        };
        let cycle = |team: &str, state| Cycle {
            id: CycleId::new(),
            team: team.to_owned(),
            number: 1,
            state,
            starts_on: "2027-01-04".parse().unwrap(),
            ends_on: "2027-01-10".parse().unwrap(),
            progress: None,
        };
        let (beta, other) = (MilestoneId::new(), MilestoneId::new());
        let names = Names {
            teams: vec![team("ENG", "Todo"), team("OPS", "Todo")],
            projects: vec![project(beta), project(other)],
            users: vec![user(true), user(false)],
            cycles: vec![
                cycle("ENG", CycleState::Active),
                cycle("ENG", CycleState::Completed),
                cycle("OPS", CycleState::Active),
            ],
            ..Names::default()
        };
        let parent = blank(Some(names.teams[0].id));
        let there = IssueRow {
            status_id: names.teams[0].statuses[0].id,
            parent_id: Some(parent.id),
            assignee_id: Some(names.users[0].id),
            project_id: Some(names.projects[0].id),
            milestone_id: Some(beta),
            cycle_id: Some(names.cycles[0].id),
            ..blank(Some(names.teams[0].id))
        };
        let here = replica(names.clone(), vec![parent]);
        assert_eq!(fitted(there.clone(), &here), there);
        assert_eq!(
            fitted(there.clone(), &Replica::default()),
            there,
            "nothing is gone before the workspace is loaded"
        );

        let gone = |change: fn(&mut IssueRow, &Names)| {
            let mut row = there.clone();
            change(&mut row, &names);
            fitted(row, &here)
        };
        let row = gone(|row, _| row.parent_id = Some(IssueId::new()));
        assert_eq!(row.parent_id, None);
        let row = gone(|row, names| row.assignee_id = Some(names.users[1].id));
        assert_eq!(row.assignee_id, None);
        let row = gone(|row, _| row.project_id = Some(ProjectId::new()));
        assert_eq!((row.project_id, row.milestone_id), (None, None));
        let row = gone(|row, names| row.project_id = Some(names.projects[1].id));
        assert_eq!(row.milestone_id, None, "it is of the other project");
        for place in [1, 2] {
            let mut row = there.clone();
            row.cycle_id = Some(names.cycles[place].id);
            assert_eq!(fitted(row, &here).cycle_id, None);
        }
        let row = gone(|row, _| row.team_id = TeamId::new());
        assert_eq!(row.team_id, names.teams[0].id);
        assert_eq!(row.cycle_id, there.cycle_id, "the cycle is of this team");
    }
}
