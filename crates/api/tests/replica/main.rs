mod inbox;
mod lists;
mod send;
mod undo;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use topos_api::filter::Clock;
use topos_api::replica::{
    Address, Edit, EditKind, Event, Link, List, Listing, Replica, Row, Rows, Undone,
};
use topos_api::{
    Category, Color, Field, Filter, GroupBy, IssueId, IssuePatch, IssueRow, Layout, Names, Parts,
    Priority, ReadMark, Role, Sort, Status, StatusId, SyncRows, Team, TeamId, Times, User, UserId,
    View, ViewId,
};
use uuid::Uuid;

fn teams(teams: &[&Team]) -> Box<Names> {
    Box::new(Names {
        teams: teams.iter().map(|team| (*team).clone()).collect(),
        ..Names::default()
    })
}

fn status(status: StatusId) -> IssuePatch {
    IssuePatch {
        status: Some(status.to_string().into()).into(),
        ..IssuePatch::default()
    }
}

fn priority(priority: Priority) -> IssuePatch {
    IssuePatch {
        priority: Some(priority).into(),
        ..IssuePatch::default()
    }
}

fn assignee(user: Option<UserId>) -> IssuePatch {
    IssuePatch {
        assignee: Some(user.map(|user| user.to_string().into())).into(),
        ..IssuePatch::default()
    }
}

struct World {
    replica: Replica,
    team: Team,
    me: UserId,
}

fn world() -> World {
    let categories = [
        ("Backlog", Category::Backlog),
        ("Todo", Category::Unstarted),
        ("In Progress", Category::Started),
        ("Done", Category::Completed),
    ];
    let statuses = (0..)
        .zip(categories)
        .map(|(position, (name, category))| Status {
            id: StatusId::new(),
            name: name.to_owned(),
            category,
            position,
            color: Color("#000000".to_owned()),
            review: false,
        });
    let team = Team {
        id: TeamId::new(),
        key: "ENG".to_owned(),
        name: "Engineering".to_owned(),
        default_status: "Todo".to_owned(),
        cycles: None,
        statuses: statuses.collect(),
    };
    let me = UserId::new();
    let mut rows = Rows::default();
    rows.merge(SyncRows {
        names: Some(Box::new(Names {
            teams: vec![team.clone()],
            users: vec![User {
                id: me,
                username: "ann".to_owned(),
                name: "Ann".to_owned(),
                email: "ann@example.com".to_owned(),
                role: Role::Member,
                active: true,
                mail: true,
            }],
            ..Names::default()
        })),
        ..SyncRows::default()
    });
    let mut replica = Replica::default();
    replica.apply(Event::Loaded {
        seq: 10,
        me: Some(me),
        rows: Box::new(rows),
    });
    World { replica, team, me }
}

impl World {
    fn issue(&self, number: i32, status: usize) -> IssueRow {
        let now = Timestamp::UNIX_EPOCH;
        IssueRow {
            id: IssueId::new(),
            team_id: self.team.id,
            number,
            title: format!("Issue {number}"),
            status_id: self.team.statuses[status].id,
            priority: Priority::None,
            assignee_id: None,
            description: None,
            description_version: 1,
            created_by_user_id: None,
            created_by_is_agent: false,
            created_by_client: "web".to_owned(),
            parent_id: None,
            project_id: None,
            milestone_id: None,
            cycle_id: None,
            due_date: None,
            estimate: None,
            rank: i64::from(number) * 1000,
            created_at: now,
            updated_at: now,
            trashed_at: None,
            times: Times::default(),
            read: ReadMark::default(),
            parts: Parts::default(),
        }
    }

    fn arrive(&mut self, seq: i64, issues: &[&IssueRow]) {
        let issues = issues.iter().map(|issue| (*issue).clone()).collect();
        let rows = SyncRows {
            issues,
            ..SyncRows::default()
        };
        self.replica.apply(Event::Changed { seq, rows });
    }

    fn edit(&mut self, issue: &IssueRow, change: &IssuePatch) -> Edit {
        let mut edits = self.replica.edit(&[issue.id], change);
        edits.pop().expect("a change")
    }

    fn drawn(&self, issue: &IssueRow) -> &IssueRow {
        self.replica.issue(issue.id).expect("the issue is there")
    }

    fn list(&self, listing: &Listing) -> List {
        List::new(&self.replica, listing, &self.filter(&listing.filter))
    }

    fn filter(&self, text: &str) -> Filter {
        let start = |day: jiff::civil::Date| day.to_zoned(TimeZone::UTC).unwrap().timestamp();
        let clock = Clock {
            today: Timestamp::now().to_zoned(TimeZone::UTC).date(),
            day_start: &start,
        };
        self.replica.filter(text, clock).unwrap()
    }

    fn keys(&self, listing: &Listing) -> Vec<String> {
        let list = self.list(listing);
        let name = |row: &Row| match row {
            Row::Heading(group) => list.groups[*group].name.clone(),
            Row::Issue(issue) => self.replica.key_of(self.replica.issue(*issue).unwrap()),
        };
        list.rows.iter().map(name).collect()
    }
}

#[test]
fn an_edit_shows_at_once_and_stays_until_its_own_change_arrives() {
    let mut world = world();
    let old = world.issue(1, 1);
    world.arrive(11, &[&old]);
    let done = world.team.statuses[3].id;
    let edit = world.edit(&old, &status(done));
    assert_eq!(world.drawn(&old).status_id, done);

    let key = edit.key;
    world.replica.apply(Event::Saved { key, seq: 13 });
    assert_eq!(world.replica.unsaved().count(), 0);
    let mut renamed = old.clone();
    renamed.title = "Someone else's title".to_owned();
    world.arrive(12, &[&renamed]);
    assert_eq!(world.drawn(&old).status_id, done);
    assert_eq!(world.drawn(&old).title, renamed.title);

    renamed.status_id = world.team.statuses[2].id;
    world.arrive(13, &[&renamed]);
    assert_eq!(world.drawn(&old), &renamed);
}

#[test]
fn an_edit_shows_the_times_that_the_server_will_set() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    let edit = world.edit(&issue, &status(world.team.statuses[3].id));
    assert_eq!(world.drawn(&issue).times.completed_at, Some(edit.at));
    assert_eq!(world.drawn(&issue).updated_at, edit.at);
    world.edit(&issue, &status(world.team.statuses[0].id));
    assert_eq!(world.drawn(&issue).times.completed_at, None);
}

#[test]
fn a_refused_edit_falls_back_alone() {
    let mut world = world();
    let (first, second) = (world.issue(1, 1), world.issue(2, 1));
    world.arrive(11, &[&first, &second]);
    let done = world.team.statuses[3].id;
    let refused = world.edit(&first, &status(done));
    world.edit(&first, &priority(Priority::High));
    world.edit(&second, &status(done));
    let mut meanwhile = first.clone();
    meanwhile.title = "Renamed by an agent".to_owned();
    world.arrive(12, &[&meanwhile]);

    let detail = "The status is gone.".to_owned();
    let key = refused.key;
    world.replica.apply(Event::Refused { key, detail });

    let now = world.drawn(&first);
    assert_eq!(now.status_id, first.status_id);
    assert_eq!(now.priority, Priority::High);
    assert_eq!(now.title, meanwhile.title);
    assert_eq!(world.drawn(&second).status_id, done);
    assert_eq!(world.replica.refusals().len(), 1);
    assert_eq!(world.replica.refusals()[0].issues, [first.id]);
}

#[test]
fn an_edit_that_changes_nothing_is_not_sent() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    assert_eq!(world.replica.edit(&[issue.id], &assignee(None)), []);
    let mine = assignee(Some(world.me));
    assert_eq!(world.replica.edit(&[issue.id], &mine).len(), 1);
    assert_eq!(world.replica.edit(&[issue.id], &mine), []);
}

#[test]
fn an_issue_that_is_gone_leaves_with_its_edits() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    let key = world.edit(&issue, &priority(Priority::Low)).key;
    let rows = SyncRows {
        gone: vec![issue.id],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 12, rows });
    assert_eq!(world.replica.issue(issue.id), None);
    assert_eq!(world.keys(&Listing::default()).join(" "), "");
    let detail = "In the trash.".to_owned();
    world.replica.apply(Event::Refused { key, detail });
    assert_eq!(world.replica.refusals().len(), 1);
}

#[test]
fn a_new_load_replaces_the_rows_and_keeps_unsaved_edits() {
    let mut world = world();
    let (kept, gone) = (world.issue(1, 1), world.issue(2, 1));
    world.arrive(11, &[&kept, &gone]);
    world.edit(&kept, &priority(Priority::Urgent));
    let mut rows = Rows::default();
    rows.merge(SyncRows {
        names: Some(teams(&[&world.team])),
        issues: vec![kept.clone()],
        ..SyncRows::default()
    });
    let me = Some(world.me);
    let rows = Box::new(rows);
    world.replica.apply(Event::Loaded { seq: 900, me, rows });
    assert_eq!(world.drawn(&kept).priority, Priority::Urgent);
    assert_eq!(world.replica.issue(gone.id), None);
}

#[test]
fn a_restored_backup_takes_a_saved_edit_along() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(5000, &[&issue]);
    let key = world.edit(&issue, &priority(Priority::Urgent)).key;
    world.replica.apply(Event::Saved { key, seq: 5001 });
    assert_eq!(world.drawn(&issue).priority, Priority::Urgent);

    let mut rows = Rows::default();
    rows.merge(SyncRows {
        names: Some(teams(&[&world.team])),
        issues: vec![issue.clone()],
        ..SyncRows::default()
    });
    let me = Some(world.me);
    let rows = Box::new(rows);
    world.replica.apply(Event::Loaded { seq: 900, me, rows });
    assert_eq!(world.drawn(&issue), &issue);
}

#[test]
fn the_trash_changes_when_an_issue_goes_there_or_leaves_it() {
    let mut world = world();
    let (issue, new) = (world.issue(1, 1), world.issue(2, 1));
    world.arrive(11, &[&issue]);
    let rows = SyncRows {
        gone: vec![issue.id],
        other_numbers: vec![(issue.team_id, issue.number, issue.id)],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 12, rows });
    assert_eq!(
        world.replica.trashed().into_iter().collect::<Vec<_>>(),
        [issue.id]
    );
    world.arrive(13, &[&new]);
    assert_eq!(world.replica.trashed().len(), 1);
    world.arrive(14, &[&issue]);
    assert!(world.replica.trashed().is_empty());
}

#[test]
fn a_sign_of_life_moves_nothing_unless_an_edit_waits_for_it() {
    let mut world = world();
    let quiet = |seq| Event::Changed {
        seq,
        rows: SyncRows::default(),
    };
    assert!(!world.replica.is_unmoved_by(&quiet(10)), "it goes live");
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    assert!(world.replica.is_unmoved_by(&quiet(12)));
    let rows = SyncRows {
        gone: vec![issue.id],
        ..SyncRows::default()
    };
    let gone = Event::Changed { seq: 12, rows };
    assert!(!world.replica.is_unmoved_by(&gone));

    let key = world.edit(&issue, &priority(Priority::Low)).key;
    world.replica.apply(Event::Saved { key, seq: 13 });
    assert!(!world.replica.is_unmoved_by(&quiet(13)));
    world.replica.apply(quiet(13));
    assert!(world.replica.is_unmoved_by(&quiet(14)));
    assert_eq!(world.drawn(&issue).priority, issue.priority);
    world.replica.apply(Event::Link(Link::Lost));
    assert!(!world.replica.is_unmoved_by(&quiet(15)));
}

#[test]
fn the_link_is_live_again_with_the_first_rows() {
    let mut world = world();
    world.replica.apply(Event::Link(Link::Lost));
    assert_eq!(world.replica.link(), &Link::Lost);
    world.arrive(11, &[]);
    assert_eq!(world.replica.link(), &Link::Live);
}
