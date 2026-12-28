use crate::*;

#[test]
fn a_list_is_grouped_and_sorted() {
    let mut world = world();
    let mut rows = [(1, 1), (2, 2), (3, 3), (4, 1), (5, 0)].map(|(n, s)| world.issue(n, s));
    rows[0].priority = Priority::High;
    rows[2].updated_at = "2026-12-08T00:00:00Z".parse().unwrap();
    world.arrive(11, &rows.each_ref());

    let keys = world.keys(&Listing::default()).join(" ");
    assert_eq!(
        keys,
        "In Progress ENG-2 Todo ENG-1 ENG-4 Backlog ENG-5 Done ENG-3"
    );
    let steps = Listing {
        group_by: GroupBy::Workflow,
        sort: Sort::CreatedDown,
        ..Listing::default()
    };
    // Ties on equal timestamps sort descending by UUIDv7 id.
    let keys = world.keys(&steps).join(" ");
    assert_eq!(
        keys,
        "Backlog ENG-5 Todo ENG-4 ENG-1 In Progress ENG-2 Done ENG-3"
    );
    let updated = Listing {
        group_by: GroupBy::None,
        sort: Sort::UpdatedDown,
        filter: "-priority:urgent".to_owned(),
        ..Listing::default()
    };
    let keys = world.keys(&updated).join(" ");
    assert_eq!(keys, "ENG-3 ENG-5 ENG-4 ENG-2 ENG-1");
}

#[test]
fn statuses_with_one_name_are_one_group_across_teams() {
    let mut world = world();
    let mut other = world.team.clone();
    other.id = TeamId::new();
    other.key = "OPS".to_owned();
    for status in &mut other.statuses {
        status.id = StatusId::new();
    }
    let here = world.issue(1, 1);
    let mut there = world.issue(7, 1);
    there.team_id = other.id;
    there.status_id = other.statuses[1].id;
    let rows = SyncRows {
        names: Some(teams(&[&world.team, &other])),
        issues: vec![here, there],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 11, rows });
    assert_eq!(world.keys(&Listing::default()), ["Todo", "ENG-1", "OPS-7"]);
}

#[test]
fn an_issue_is_found_by_its_present_key() {
    let mut world = world();
    let mut issue = world.issue(7, 1);
    world.arrive(11, &[&issue]);
    let found =
        |world: &World, key: &str| world.replica.issue_by_key(&key.into()).map(|row| row.id);
    assert_eq!(found(&world, "eng-7"), Some(issue.id));
    assert_eq!(found(&world, "ENG-8"), None);
    issue.number = 8;
    world.arrive(12, &[&issue]);
    assert_eq!(found(&world, "ENG-8"), Some(issue.id));
    assert_eq!(found(&world, "ENG-7"), None);
}

#[test]
fn an_issue_is_found_by_the_keys_it_had() {
    let mut world = world();
    let (moved, gone) = (world.issue(7, 1), world.issue(9, 1));
    world.arrive(11, &[&moved, &gone]);

    // The team takes another key, and one of its issues is merged into the other.
    let id = world.team.id;
    world.team.key = "CORE".to_owned();
    let mut names = teams(&[&world.team]);
    names.team_keys = vec![(id, "ENG".to_owned()), (id, "CORE".to_owned())];
    let rows = SyncRows {
        names: Some(names),
        issues: vec![moved.clone()],
        gone: vec![gone.id],
        other_numbers: vec![(id, 9, moved.id)],
        ..SyncRows::default()
    };
    world.replica.apply(Event::Changed { seq: 12, rows });
    for key in ["CORE-7", "ENG-7", "eng-9", &moved.id.to_string()] {
        let found = world.replica.issue_by_key(&key.into());
        assert_eq!(found, Some(&moved), "{key}");
        assert_eq!(world.replica.find(key, 9), [moved.id], "{key}");
    }
    assert_eq!(world.replica.issue_by_key(&"ENG-8".into()), None);
}

#[test]
fn a_search_reads_keys_and_titles_and_puts_open_issues_first() {
    let mut world = world();
    let mut rows = [(1, 3), (2, 1), (3, 1), (12, 1)].map(|(n, s)| world.issue(n, s));
    rows[0].title = "Login fails after a reset".to_owned();
    rows[0].times.completed_at = Some(Timestamp::UNIX_EPOCH);
    rows[1].title = "Reset the LOGIN counter".to_owned();
    rows[2].title = "ÜBER uns".to_owned();
    world.arrive(11, &rows.each_ref());
    let found = |words: &str| {
        let found = world.replica.find(words, 9).into_iter();
        let key = |id| world.replica.key_of(world.replica.issue(id).unwrap());
        found.map(key).collect::<Vec<_>>()
    };
    assert_eq!(found("reset login"), ["ENG-2", "ENG-1"]);
    assert_eq!(found("eng-2 counter"), ["ENG-2"]);
    assert_eq!(found("über"), ["ENG-3"]);
    // Exact key match ranks before open substring matches.
    assert_eq!(found("eng-1"), ["ENG-1", "ENG-12"]);
    assert_eq!(found("nothing like it"), [""; 0]);
    assert_eq!(found("counter"), ["ENG-2"]);
    assert_eq!(found("counters"), [""; 0]);
    assert_eq!(world.replica.find("", 2).len(), 2);
}

#[test]
fn a_board_has_a_column_for_each_status_that_the_filter_admits() {
    let mut world = world();
    let rows = [(1, 1), (2, 3), (3, 1)].map(|(n, s)| world.issue(n, s));
    world.arrive(11, &rows.each_ref());
    let columns = |filter: &str| {
        let list = world.list(&Listing {
            filter: filter.to_owned(),
            layout: Layout::Board,
            ..Listing::default()
        });
        let columns = list.groups.iter().zip(list.panes());
        let columns = columns.map(|(group, rows)| (group.name.clone(), rows));
        columns.collect::<Vec<_>>()
    };
    let named = |columns: &[(&str, std::ops::Range<usize>)]| {
        let columns = columns.iter().cloned();
        columns
            .map(|(name, rows)| (name.to_owned(), rows))
            .collect::<Vec<_>>()
    };
    let all = [
        ("Backlog", 0..0),
        ("Todo", 0..2),
        ("In Progress", 2..2),
        ("Done", 2..3),
    ];
    assert_eq!(columns("team:ENG"), named(&all));
    let active = [("Todo", 0..2), ("In Progress", 2..2)];
    assert_eq!(columns("category:started,unstarted"), named(&active));
    let either = [("Backlog", 0..0), ("Done", 0..1)];
    assert_eq!(columns("status:Done or category:backlog"), named(&either));
}

#[test]
fn a_board_shows_every_issue_of_the_list() {
    let mut world = world();
    let mut rows = [(1, 0), (2, 1), (3, 2), (4, 3), (5, 1)].map(|(n, s)| world.issue(n, s));
    rows[4].priority = Priority::Urgent;
    world.arrive(11, &rows.each_ref());
    for (filter, expected) in [
        ("-(status:Done or category:backlog)", "ENG-2 ENG-3 ENG-5"),
        ("-(status:Done or priority:urgent)", "ENG-1 ENG-2 ENG-3"),
        ("-(-status:Done or priority:urgent)", "ENG-4"),
        ("-(status:Todo priority:urgent)", "ENG-1 ENG-2 ENG-3 ENG-4"),
        (
            "status:Done or -(status:Todo or status:Done)",
            "ENG-1 ENG-3 ENG-4",
        ),
    ] {
        for layout in [Layout::List, Layout::Board] {
            let mut keys = world.keys(&Listing {
                filter: filter.to_owned(),
                group_by: GroupBy::None,
                layout,
                ..Listing::default()
            });
            keys.sort_unstable();
            assert_eq!(keys.join(" "), expected, "{filter} {layout:?}");
        }
    }
}

#[test]
fn a_list_survives_the_address() {
    // The browser splits the URL, and the router decodes the query once.
    let back = |address: &Address| {
        let url = format!("https://topos.test/acme/issues?{address}");
        let url = reqwest::Url::parse(&url).unwrap();
        assert_eq!(url.fragment(), None);
        let query = percent_encoding::percent_decode_str(url.query().unwrap());
        Address::from(&*query.decode_utf8().unwrap())
    };
    for filter in [
        "",
        "team:ENG -label:\"a,b\"",
        "100% a&b=c %26 %23 ?#+ \"fix #12\"",
    ] {
        for sort in [Sort::Priority, Sort::CreatedDown, Sort::Updated] {
            for (group_by, layout) in [
                (GroupBy::Status, Layout::List),
                (GroupBy::Workflow, Layout::Board),
                (GroupBy::None, Layout::List),
            ] {
                let listing = Listing {
                    filter: filter.to_owned(),
                    sort,
                    group_by,
                    layout,
                };
                let alone = Address::of(listing.clone());
                let names = Names::default();
                assert_eq!(back(&alone).listing(&names), listing);
                let changed = Address {
                    view: Some(ViewId::new()),
                    listing: Some(listing),
                };
                assert_eq!(back(&changed), changed);
            }
        }
    }
    let nonsense = Address::from("?group=nonsense&x&sort=-up");
    assert_eq!(nonsense.listing(&Names::default()), Listing::default());
}

#[test]
fn the_address_of_a_view_follows_the_view() {
    let view = View {
        id: ViewId::new(),
        name: "Review".to_owned(),
        filter: "status:Todo".to_owned(),
        sort: Sort::Updated,
        group_by: GroupBy::None,
        layout: Layout::Board,
    };
    let names = Names {
        views: vec![view.clone()],
        ..Names::default()
    };
    let address = Address::from(Address::saved(view.id).to_string().as_str());
    assert_eq!(address.listing(&names), Listing::from(&view));
    assert_eq!(address.view(&names), Some(&view));
    assert_eq!(address.view(&Names::default()), None);
}
