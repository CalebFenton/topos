use serde_json::json;
use topos_api::{
    Cycle, CycleId, CycleState, Label, LabelId, MilestoneId, NotificationsPatch, ProjectId,
};

use crate::*;

#[test]
fn one_undo_takes_back_one_change_of_many_issues() {
    let mut world = world();
    let mut rows = [(1, 0), (2, 1), (3, 1), (4, 3)].map(|(n, s)| world.issue(n, s));
    rows[2].priority = Priority::High;
    world.arrive(11, &rows.each_ref());
    let ids = rows.each_ref().map(|row| row.id);
    let done = status(world.team.statuses[3].id);
    let sent = world.replica.edit(&ids, &done);
    let changed: Vec<_> = sent.iter().flat_map(|edit| &edit.issues).collect();
    assert_eq!(changed, [&ids[0], &ids[1], &ids[2]]);
    world.edit(&rows[2], &priority(Priority::Low));

    let (_, issues, _) = undone(&mut world);
    assert_eq!(issues, [ids[2]]);
    assert_eq!(world.drawn(&rows[2]).priority, Priority::High);

    for edit in sent {
        let (key, seq) = (edit.key, 12);
        world.replica.apply(Event::Saved { key, seq });
    }
    let mut now = rows.clone();
    now[0].status_id = world.team.statuses[3].id;
    now[1].status_id = world.team.statuses[2].id;
    now[2].status_id = world.team.statuses[3].id;
    world.arrive(13, &now.each_ref());
    let (edits, issues, kept) = undone(&mut world);
    assert_eq!((issues, kept), (vec![ids[0], ids[2]], 1));
    assert_eq!(edits.len(), 2);
    for (place, status) in [(0, 0), (1, 2), (2, 1), (3, 3)] {
        let drawn = world.drawn(&rows[place]).status_id;
        assert_eq!(drawn, world.team.statuses[status].id, "issue {place}");
    }
    assert!(world.replica.undo().is_none());
}

#[test]
fn an_undo_clears_what_was_empty() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    world.edit(&issue, &assignee(Some(world.me)));
    world.replica.undo();
    assert_eq!(world.drawn(&issue).assignee_id, None);
}

#[test]
fn issues_go_beside_another_before_the_server_answers_and_undo_puts_them_back() {
    let mut world = world();
    let rows = [1, 2, 3, 4].map(|number| world.issue(number, 0));
    world.arrive(11, &rows.each_ref());
    let [one, two, three, four] = rows.each_ref();
    let beside = |issue: &IssueRow| Field(Some(Some(issue.id.to_string().into())));
    let order = |world: &World| {
        world.keys(&Listing {
            sort: Sort::Rank,
            group_by: GroupBy::None,
            ..Listing::default()
        })
    };
    let after = |issue: &IssueRow| IssuePatch {
        rank_after: beside(issue),
        ..IssuePatch::default()
    };
    let edits = world.replica.edit(&[four.id, three.id], &after(one));
    assert_eq!(edits.len(), 1);
    assert_eq!(order(&world), ["ENG-1", "ENG-4", "ENG-3", "ENG-2"]);
    assert_eq!(world.replica.edit(&[four.id], &after(one)), []);
    world.edit(two, &after(four));
    assert_eq!(order(&world), ["ENG-1", "ENG-4", "ENG-2", "ENG-3"]);
    world.replica.undo();
    assert_eq!(order(&world), ["ENG-1", "ENG-4", "ENG-3", "ENG-2"]);
    world.replica.undo();
    assert_eq!(order(&world), ["ENG-1", "ENG-2", "ENG-3", "ENG-4"]);
    let first = IssuePatch {
        rank_before: beside(one),
        ..IssuePatch::default()
    };
    world.edit(two, &first);
    assert_eq!(order(&world), ["ENG-2", "ENG-1", "ENG-3", "ENG-4"]);
}

#[test]
fn a_place_without_room_is_asked_of_the_server() {
    let mut world = world();
    let mut rows = [1, 2, 3].map(|number| world.issue(number, 0));
    rows[1].rank = rows[0].rank + 1;
    world.arrive(11, &rows.each_ref());
    let between = IssuePatch {
        rank_after: Field(Some(Some(rows[0].id.to_string().into()))),
        ..IssuePatch::default()
    };
    assert_eq!(world.replica.edit(&[rows[2].id], &between).len(), 1);
}

#[test]
fn an_issue_in_the_trash_is_gone_until_undo_restores_it() {
    let mut world = world();
    let rows = [1, 2].map(|number| world.issue(number, 0));
    world.arrive(11, &rows.each_ref());
    let sent = world.replica.trash(&[rows[0].id]);
    assert_eq!(sent.len(), 1);
    assert_eq!(world.replica.issues().count(), 1);
    assert_eq!(world.replica.issue(rows[0].id), None);
    let (edits, issues, _) = undone(&mut world);
    assert_eq!(
        (edits[0].kind.clone(), issues),
        (EditKind::Restore, vec![rows[0].id])
    );
    assert_eq!(world.replica.issues().count(), 2);
}

#[test]
fn a_mark_in_the_inbox_goes_back_in_its_turn() {
    let mut world = world();
    let row = world.issue(1, 0);
    world.arrive(11, &[&row]);
    world.edit(&row, &priority(Priority::Low));
    let read = NotificationsPatch {
        read: true,
        issues: Some(vec![row.id.to_string().into()]).into(),
        until: Some(Timestamp::from_second(90).unwrap()).into(),
    };
    world.replica.marks_read(&read);
    let Some(Undone::Notifications(back)) = world.replica.undo() else {
        panic!("the mark came last");
    };
    assert_eq!(
        back,
        NotificationsPatch {
            read: false,
            ..read
        }
    );
    assert_eq!(undone(&mut world).1, [row.id]);
}

fn undone(world: &mut World) -> (Vec<Edit>, Vec<IssueId>, usize) {
    match world.replica.undo() {
        Some(Undone::Edits {
            edits,
            issues,
            kept,
        }) => (edits, issues, kept),
        other => panic!("an edit comes back, and not {other:?}"),
    }
}

#[test]
fn an_undo_takes_off_the_label_that_the_edit_put_on() {
    let mut world = world();
    let label = |name: &str| Label {
        id: LabelId::new(),
        name: name.to_owned(),
        color: Color("#000000".to_owned()),
    };
    let (bug, slow) = (label("bug"), label("slow"));
    let mut names = teams(&[&world.team]);
    names.labels = vec![bug.clone(), slow.clone()];
    let mut issue = world.issue(1, 1);
    issue.parts.label_ids = vec![bug.id];
    let rows = SyncRows {
        names: Some(names),
        issues: vec![issue.clone()],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 11, rows });
    let more = IssuePatch {
        add_labels: Some(vec![slow.id.to_string().into()]).into(),
        ..IssuePatch::default()
    };
    world.edit(&issue, &more);
    assert_eq!(world.drawn(&issue).parts.label_ids.len(), 2);
    assert_eq!(undone(&mut world).1, [issue.id]);
    assert_eq!(world.drawn(&issue).parts.label_ids, [bug.id]);
}

#[test]
fn an_undo_brings_an_issue_back_to_its_team_and_status() {
    let mut world = world();
    let mut ops = world.team.clone();
    ops.id = TeamId::new();
    ops.key = "OPS".to_owned();
    for status in &mut ops.statuses {
        status.id = StatusId::new();
    }
    let issue = world.issue(1, 2);
    let rows = SyncRows {
        names: Some(teams(&[&world.team, &ops])),
        issues: vec![issue.clone()],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 11, rows });
    let moved = IssuePatch {
        team: Some("OPS".into()).into(),
        ..IssuePatch::default()
    };
    world.edit(&issue, &moved);
    let there = world.drawn(&issue);
    assert_eq!(
        (there.team_id, there.status_id),
        (ops.id, ops.statuses[2].id)
    );
    undone(&mut world);
    let here = world.drawn(&issue);
    assert_eq!(
        (here.team_id, here.status_id),
        (issue.team_id, issue.status_id)
    );
}

#[test]
fn an_undo_of_another_project_brings_the_milestone_back_too() {
    let mut world = world();
    let (search, beta) = (ProjectId::new(), MilestoneId::new());
    let project = |id: ProjectId, name: &str, milestones| {
        let project = json!({
            "id": id, "name": name, "status": "started", "lead": null, "teams": ["ENG"],
            "startDate": null, "targetDate": null, "milestones": milestones,
            "descriptionVersion": 1, "progress": null,
            "createdBy": { "user": "ann", "agent": false, "client": "web" },
            "createdAt": Timestamp::UNIX_EPOCH, "updatedAt": Timestamp::UNIX_EPOCH,
        });
        serde_json::from_value(project).unwrap()
    };
    let milestone = json!({
        "id": beta, "project": "Search", "name": "Beta", "targetDate": null, "position": 0,
    });
    let mut names = teams(&[&world.team]);
    names.projects = vec![
        project(ProjectId::new(), "Login", json!([])),
        project(search, "Search", json!([milestone])),
    ];
    let mut issue = world.issue(1, 1);
    (issue.project_id, issue.milestone_id) = (Some(search), Some(beta));
    let rows = SyncRows {
        names: Some(names),
        issues: vec![issue.clone()],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 11, rows });
    let moved = IssuePatch {
        project: Some(Some("Login".into())).into(),
        ..IssuePatch::default()
    };
    world.edit(&issue, &moved);
    assert_eq!(world.drawn(&issue).milestone_id, None);
    undone(&mut world);
    let back = world.drawn(&issue);
    assert_eq!(
        (back.project_id, back.milestone_id),
        (Some(search), Some(beta))
    );
}

#[test]
fn one_undo_takes_back_more_issues_than_one_request_holds() {
    let mut world = world();
    let rows: Vec<_> = (1..=120).map(|number| world.issue(number, 1)).collect();
    world.arrive(11, &rows.iter().collect::<Vec<_>>());
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    let done = world.team.statuses[3].id;
    world.replica.edit(&ids, &status(done));
    let is_done = |world: &World| rows.iter().all(|row| world.drawn(row).status_id == done);
    assert!(is_done(&world));
    let (edits, issues, kept) = undone(&mut world);
    let sizes: Vec<_> = edits.iter().map(|edit| edit.issues.len()).collect();
    assert_eq!(sizes, [50, 50, 20]);
    assert_eq!((issues, kept), (ids, 0));
    for row in &rows {
        assert_eq!(world.drawn(row).status_id, row.status_id);
    }
}

fn refuse(world: &mut World, edit: &Edit) {
    world.replica.apply(Event::Refused {
        key: edit.key,
        detail: "No.".to_owned(),
    });
}

#[test]
fn an_undo_passes_over_what_the_server_refused() {
    let mut world = world();
    let rows = [1, 2].map(|number| world.issue(number, 0));
    let [one, two] = rows.each_ref();
    world.arrive(11, &[one, two]);
    world.edit(one, &priority(Priority::Low));
    let refused = world.edit(two, &priority(Priority::High));
    let trashed = world.replica.trash(&[one.id, two.id]);
    refuse(&mut world, &refused);
    refuse(&mut world, &trashed[0]);

    let (edits, issues, _) = undone(&mut world);
    assert_eq!(edits.len(), 1, "the other one is not in the trash");
    assert_eq!(issues, [two.id]);
    assert_eq!(undone(&mut world).1, [one.id]);
    assert_eq!(world.drawn(one).priority, Priority::None);
    assert!(world.replica.undo().is_none());
}

/// Cycle 1 of ENG is over, and cycle 2 is the active one.
fn cycles(world: &mut World) -> [CycleId; 2] {
    let cycle = |number, state| Cycle {
        id: CycleId::new(),
        team: "ENG".to_owned(),
        number,
        state,
        starts_on: "2027-01-04".parse().unwrap(),
        ends_on: "2027-01-10".parse().unwrap(),
        progress: None,
    };
    let cycles = vec![
        cycle(1, CycleState::Completed),
        cycle(2, CycleState::Active),
    ];
    let ids = [cycles[0].id, cycles[1].id];
    let mut names = teams(&[&world.team]);
    names.cycles = cycles;
    let rows = SyncRows {
        names: Some(names),
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 10, rows });
    ids
}

#[test]
fn an_undo_closes_an_issue_again_that_left_a_completed_cycle() {
    let mut world = world();
    let [over, active] = cycles(&mut world);
    let mut issue = world.issue(1, 3);
    issue.cycle_id = Some(over);
    world.arrive(11, &[&issue]);
    world.edit(&issue, &status(world.team.statuses[1].id));
    assert_eq!(world.drawn(&issue).cycle_id, Some(active));

    let (edits, _, kept) = undone(&mut world);
    assert_eq!((edits.len(), kept), (1, 0));
    let back = world.drawn(&issue);
    // Nothing goes into a cycle that is over.
    assert_eq!((back.status_id, back.cycle_id), (issue.status_id, None));
}

#[test]
fn an_undo_of_a_status_leaves_the_cycle_that_someone_else_chose() {
    let mut world = world();
    let [_, active] = cycles(&mut world);
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    let edit = world.edit(&issue, &status(world.team.statuses[2].id));
    let key = edit.key;
    world.replica.apply(Event::Saved { key, seq: 12 });
    let mut now = world.drawn(&issue).clone();
    now.cycle_id = Some(active);
    world.arrive(13, &[&now]);
    assert_eq!(undone(&mut world).1, [issue.id]);
    let back = world.drawn(&issue);
    assert_eq!(
        (back.status_id, back.cycle_id),
        (issue.status_id, Some(active))
    );
}

/// Moves the third issue behind the first, and gives it the rank `rank` as the server does.
fn moved(world: &mut World, rank: i64) -> (IssueRow, IssueRow) {
    let rows = [1, 2, 3].map(|number| world.issue(number, 0));
    world.arrive(11, &rows.each_ref());
    let [one, _, three] = rows;
    let after = IssuePatch {
        rank_after: Field(Some(Some(one.id.to_string().into()))),
        ..IssuePatch::default()
    };
    let key = world.edit(&three, &after).key;
    world.replica.apply(Event::Saved { key, seq: 12 });
    let now = IssueRow {
        rank,
        ..three.clone()
    };
    world.arrive(12, &[&now]);
    (three, now)
}

#[test]
fn an_undo_leaves_an_issue_that_someone_else_moved_since() {
    let mut world = world();
    let (three, now) = moved(&mut world, 1500);
    world.arrive(13, &[&IssueRow { rank: 700, ..now }]);
    let (edits, _, kept) = undone(&mut world);
    assert_eq!((edits.len(), kept), (0, 1));
    assert_eq!(world.drawn(&three).rank, 700);
}

/// The server counts the issues in the trash too, which the browser does not have.
#[test]
fn an_undo_of_a_move_goes_by_the_rank_that_the_server_gave() {
    let mut world = world();
    let (three, _) = moved(&mut world, 1200);
    let (edits, issues, kept) = undone(&mut world);
    assert_eq!((edits.len(), issues, kept), (1, vec![three.id], 0));
    assert!(world.drawn(&three).rank > 2000);
}

#[test]
fn an_undo_finds_the_parent_whose_key_is_on_its_way() {
    let mut world = world();
    let mut ops = world.team.clone();
    ops.id = TeamId::new();
    ops.key = "OPS".to_owned();
    for status in &mut ops.statuses {
        status.id = StatusId::new();
    }
    let [mut child, parent, other] = [1, 2, 3].map(|number| world.issue(number, 0));
    child.parent_id = Some(parent.id);
    let rows = SyncRows {
        names: Some(teams(&[&world.team, &ops])),
        issues: vec![child.clone(), parent.clone(), other.clone()],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 11, rows });
    // Until the server gives it a number there, its key is `OPS-…`.
    let to_ops = IssuePatch {
        team: Some("OPS".into()).into(),
        ..IssuePatch::default()
    };
    world.edit(&parent, &to_ops);
    let under = IssuePatch {
        parent: Some(Some(other.id.to_string().into())).into(),
        ..IssuePatch::default()
    };
    world.edit(&child, &under);
    assert_eq!(undone(&mut world).1, [child.id]);
    assert_eq!(world.drawn(&child).parent_id, Some(parent.id));
}
