use topos_api::{NotificationId, NotificationReason, NotificationRow, TrashedIssue};

use super::*;

fn told(issue: &IssueRow, second: i64, read: bool) -> NotificationRow {
    let at = |second| Timestamp::from_second(second).unwrap();
    NotificationRow {
        id: NotificationId::new(),
        issue_id: issue.id,
        reason: NotificationReason::Commented,
        comment_id: None,
        text: None,
        created_by_user_id: None,
        created_by_is_agent: false,
        created_by_client: "web".to_owned(),
        created_at: at(second),
        read_at: read.then(|| at(second + 1)),
        trashed: None,
    }
}

#[test]
fn an_inbox_has_each_issue_once_and_leads_from_one_to_the_next() {
    let mut world = world();
    let [a, b, c, gone] = [1, 2, 3, 4].map(|number| world.issue(number, 0));
    world.arrive(11, &[&a, &b, &c]);
    let mut take = |seq, inbox: Vec<NotificationRow>| {
        let rows = SyncRows {
            inbox: Some(inbox),
            ..SyncRows::default()
        };
        world.replica.apply(Event::Changed { seq, rows });
        let inbox = world.replica.inbox().into_iter();
        let lines = inbox.map(|told| (told.issue, told.notifications.len(), told.is_unread));
        (lines.collect::<Vec<_>>(), world.replica.clone())
    };
    let unread = [
        told(&gone, 90, false),
        told(&b, 80, false),
        told(&a, 70, false),
        told(&b, 60, false),
        told(&c, 50, false),
    ];
    let old = [told(&a, 95, true)];
    let (lines, replica) = take(12, [&unread[..], &old].concat());
    assert_eq!(lines, [(b.id, 2, true), (a.id, 1, true), (c.id, 1, true)]);
    assert_eq!(replica.unread_beside(b.id, true), Some(a.id));
    assert_eq!(replica.unread_beside(c.id, false), Some(a.id));
    assert_eq!(replica.unread_beside(b.id, false), None);
    assert_eq!(replica.unread_since(b.id), Some(unread[1].created_at));

    let rest = [&unread[1], &unread[3], &unread[4]].map(Clone::clone);
    let (lines, replica) = take(13, [&rest[..], &[told(&a, 70, true)]].concat());
    assert_eq!(lines, [(b.id, 2, true), (c.id, 1, true), (a.id, 1, false)]);
    assert_eq!(replica.unread_since(a.id), None);
    assert_eq!(replica.unread_beside(a.id, true), Some(c.id));
    assert_eq!(replica.unread_beside(a.id, false), Some(b.id));
}

#[test]
fn news_that_an_issue_went_to_the_trash_shows_without_the_issue() {
    let mut world = world();
    let [here, gone] = [1, 4].map(|number| world.issue(number, 0));
    world.arrive(11, &[&here]);
    let trashed = TrashedIssue {
        team_id: gone.team_id,
        number: gone.number,
        title: gone.title.clone(),
    };
    let news = NotificationRow {
        trashed: Some(trashed.clone()),
        ..told(&gone, 90, false)
    };
    let rows = SyncRows {
        inbox: Some(vec![news, told(&gone, 80, false), told(&here, 70, false)]),
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 12, rows });
    let inbox = world.replica.inbox();
    let lines: Vec<_> = inbox
        .iter()
        .map(|told| (told.issue, told.notifications.len(), told.trashed()))
        .collect();
    assert_eq!(lines, [(gone.id, 1, Some(&trashed)), (here.id, 1, None)]);
    let key = world.replica.key_in_inbox(gone.id).unwrap();
    assert!(key.ends_with("-4"), "{key}");
}
