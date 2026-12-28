use topos_api::NotificationsPatch;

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

    let Some(Undone::Edits { issues, .. }) = world.replica.undo() else {
        panic!("the priority comes back first");
    };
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
    let Some(Undone::Edits {
        edits,
        issues,
        kept,
    }) = world.replica.undo()
    else {
        panic!("the statuses come back");
    };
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
    let Some(Undone::Edits { edits, issues, .. }) = world.replica.undo() else {
        panic!("the issue comes back");
    };
    assert_eq!(
        (edits[0].what.clone(), issues),
        (What::Restore, vec![rows[0].id])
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
    world.replica.marks_told(&read);
    let Some(Undone::Told(back)) = world.replica.undo() else {
        panic!("the mark came last");
    };
    assert_eq!(
        back,
        NotificationsPatch {
            read: false,
            ..read
        }
    );
    assert!(matches!(world.replica.undo(), Some(Undone::Edits { .. })));
}
