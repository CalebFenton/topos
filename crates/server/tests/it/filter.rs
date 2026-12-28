use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use sqlx::PgPool;
use strum::VariantArray as _;
use topos_api::filter::{Clock, FIELDS};
use topos_api::replica::{Link, List, Listing, Replica, Row, follow};
use topos_api::{GroupBy, Issue, IssueQuery, Layout, Method, Sort};

use crate::world::{self, Agent, Server};

async fn held(agent: &Agent) -> Replica {
    let copy = Arc::new(Mutex::new(Replica::default()));
    let taking = copy.clone();
    let following = tokio::spawn(follow(
        agent.client.clone(),
        std::future::pending,
        move |event| {
            taking.lock().unwrap().apply(event);
        },
    ));
    let mut left = world::TRIES;
    while *copy.lock().unwrap().link() != Link::Live {
        left -= 1;
        assert!(left > 0, "waited two minutes");
        tokio::time::sleep(world::LOOK).await;
    }
    following.abort();
    let copy = copy.lock().unwrap();
    copy.clone()
}

fn listed(replica: &Replica, filter: &str, sort: Sort) -> Vec<String> {
    let zone = TimeZone::get("Asia/Kolkata").unwrap();
    let clock = Clock {
        today: Timestamp::now().to_zoned(zone.clone()).date(),
        day_start: &|day| day.to_zoned(zone.clone()).unwrap().timestamp(),
    };
    let listing = Listing {
        filter: filter.to_owned(),
        sort,
        group_by: GroupBy::None,
        layout: Layout::List,
    };
    let filter = replica.filter(filter, clock);
    let filter = filter.unwrap_or_else(|errors| panic!("{}: {errors:?}", listing.filter));
    let list = List::new(replica, &listing, &filter);
    let keys = list.rows.iter().map(|row| match row {
        Row::Issue(issue) => replica.key_of(replica.issue(*issue).unwrap()),
        Row::Heading(_) => panic!("a list without groups has no heading"),
    });
    keys.collect()
}

async fn seed(server: &Server, agent: &Agent, owner: &PgPool) {
    agent
        .post("/teams", json!({ "key": "OPS", "name": "Ops" }))
        .await;
    for name in ["Big one", "Other"] {
        let new = json!({ "name": name, "teams": ["ENG", "OPS"] });
        agent.post("/projects", new).await;
        let milestones = format!("/projects/{}/milestones", name.replace(' ', "%20"));
        for stage in ["Beta", "Launch"] {
            agent.post(&milestones, json!({ "name": stage })).await;
        }
    }
    let today = Timestamp::now().to_zoned(TimeZone::UTC).date();
    let cycles = json!({ "weeks": 1, "startsOn": today, "timeZone": "UTC" });
    for team in ["/teams/ENG", "/teams/OPS"] {
        agent
            .patch(team, json!({ "cycles": cycles }))
            .await
            .unwrap();
    }
    let titles = [
        "Straße 100%",
        "LOGIN İstanbul",
        "under_score",
        "ΣΊΣΥΦΟΣ login",
        "a \"quoted\" word",
    ];
    let statuses = [
        "Backlog",
        "Todo",
        "In Progress",
        "In Review",
        "Done",
        "Canceled",
    ];
    let priorities = ["none", "urgent", "high", "medium", "low"];
    for n in 0..60_usize {
        let team = if n % 3 == 0 { "OPS" } else { "ENG" };
        let due = (n % 4 != 0).then(|| format!("2026-12-{:02}", n % 27 + 1));
        let project = [Some("Big one"), Some("Other"), None][n / 2 % 3];
        let milestone =
            [Some("Beta"), Some("Launch"), None][n / 4 % 3].filter(|_| project.is_some());
        let cycle = [Some("active"), Some("next"), Some("3"), None][n / 3 % 4];
        let new = json!({
            "team": team, "title": titles[n % titles.len()], "status": statuses[n % 6],
            "priority": priorities[n % 5], "assignee": (n % 2 == 0).then_some("me"),
            "parent": match n % 7 { 6 => Some("ENG-1"), 5 => Some("ENG-2"), _ => None },
            "dueDate": due, "estimate": (n % 5 != 2).then_some(n % 6),
            "project": project, "milestone": milestone, "cycle": cycle,
        });
        agent.post("/issues", new).await;
    }
    seed_parts(agent).await;
    for key in ["ENG-2", "ENG-9", "OPS-4"] {
        agent.delete(&format!("/issues/{key}")).await.unwrap();
    }
    for (key, before) in [("ENG-7", "ENG-1"), ("OPS-9", "ENG-3"), ("ENG-5", "OPS-1")] {
        let place = json!({ "rankBefore": before });
        agent.patch(&format!("/issues/{key}"), place).await.unwrap();
    }
    rename(server, agent).await;
    set_times(owner).await;
}

async fn rename(server: &Server, agent: &Agent) {
    let into = json!({ "into": "ENG-20" });
    agent.post("/issues/OPS-20/merge", into).await;
    let team = json!({ "team": "OPS" });
    agent.patch("/issues/ENG-30", team).await.unwrap();
    let key = json!({ "key": "RUN" });
    agent.patch("/teams/OPS", key).await.unwrap();
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let name = json!({ "username": "cal" });
    caleb
        .request(Method::Patch, "/users/me", name)
        .await
        .unwrap();
}

/// Bypass triggers with `session_replication_role = replica` to backdate timestamps across midnight boundaries.
async fn set_times(owner: &PgPool) {
    let mut tx = owner.begin().await.unwrap();
    sqlx::query("set local session_replication_role = replica")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "update issues set
           created_by_is_agent = number % 4 <> 1,
           read_version = case when number % 3 > 0 then number % 2 + 1 end,
           read_by_user_id = case when number % 3 > 0 then created_by_user_id end,
           read_at = case when number % 3 > 0 then now() end,
           read_current = number % 6 in (1, 2),
           created_at = date_trunc('day', now(), 'Asia/Kolkata') - make_interval(days => number % 9)
                        - make_interval(secs => case number % 3 when 0 then 0 when 1 then 0.000001 else 40000 end),
           updated_at = now() - make_interval(days => number % 5, hours => number),
           completed_at = completed_at - make_interval(days => number % 8),
           canceled_at = canceled_at - make_interval(days => number % 6)",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn seed_parts(agent: &Agent) {
    for label in ["bug", "flaky"] {
        agent.post("/labels", json!({ "name": label })).await;
    }
    let urls = [
        "https://GitHub.com/acme/api/pull/7",
        "https://gist.github.com/1",
        "https://notgithub.com/github.com",
        "http://ann@example.com:8443?q=github.com",
        "https://[::1]:80/x",
    ];
    for n in 1..40_usize {
        let issue = format!("/issues/ENG-{n}");
        let labels = [&["bug"][..], &["bug", "flaky"], &["flaky"], &[]][n % 4];
        agent
            .patch(&issue, json!({ "labels": labels }))
            .await
            .unwrap();
        if n % 3 == 0 {
            let link = json!({ "url": urls[n / 3 % urls.len()] });
            agent.post(&format!("{issue}/links"), link).await;
        }
        // Link only to higher issue numbers to avoid cycles.
        if n % 2 == 0 && n < 36 {
            let blocked = format!("{issue}/relations/blocks/ENG-{}", n + n % 5);
            let _ = agent.put(&blocked, Value::Null).await;
        }
    }
}

const TERMS: &[&str] = &[
    "label:bug",
    "label:BUG,flaky",
    "label:none",
    "label:flaky,none",
    "blocked:yes",
    "blocked:no",
    "blocking:yes",
    "blocking:no,yes",
    "link:none",
    "link:github.com",
    "link:GIST.github.com,none",
    "link:https://github.com/acme/api/pull/7",
    "link:https://github.com/acme/api/pull/8,example.com",
    "team:OPS",
    "team:RUN",
    "team:eng,OPS",
    "status:Todo",
    "status:\"In Progress\",done",
    "category:started",
    "category:completed,canceled",
    "priority:none",
    "priority:URGENT,low",
    "assignee:me",
    "assignee:none",
    "assignee:caleb,none",
    "assignee:cal",
    "creator:me",
    "by:agent",
    "by:person",
    "by:Person,agent",
    "read:yes",
    "read:no",
    "read:no,yes",
    "parent:none",
    "parent:ENG-1",
    "parent:none,eng-1",
    "parent:ENG-2",
    "trashed:yes",
    "trashed:no",
    "trashed:yes,no",
    "estimate:none",
    "estimate:3",
    "estimate:>2,none",
    "estimate:<=1",
    "key:ENG-3,OPS-2",
    "key:OPS-20",
    "key:ENG-30,RUN-5",
    "key:ENG-2,ENG-4",
    "parent:RUN-4,none",
    "project:\"big one\"",
    "project:Other,none",
    "milestone:Beta",
    "milestone:none,launch",
    "cycle:active",
    "cycle:next,none",
    "cycle:3",
    "created:today",
    "created:-3d",
    "created:>-4d",
    "created:<=-2d",
    "updated:>=-2d",
    "updated:<today",
    "updated:-1d,-3d",
    "completed:>-3d",
    "closed:<-2d",
    "closed:>=-30d",
    "due:none",
    "due:2026-12-05,none",
    "due:>2026-12-10",
    "due:<=2026-12-20",
    "due:<today",
    "login",
    "strasse",
    "straße",
    "100%",
    "_",
    "\"a \\\"quoted\"",
    "σίσυφος",
    "\"login i\"",
];

fn random_filter(random: &mut impl FnMut(usize) -> usize) -> String {
    let mut filter = String::new();
    let mut open = 0;
    for place in 0..=random(6) {
        if place > 0 {
            filter += [" ", " ", " or ", " OR ", " and "][random(5)];
        }
        if random(4) == 0 {
            filter += ["(", "-("][random(2)];
            open += 1;
        }
        filter += ["", "", "-"][random(3)];
        filter += TERMS[random(TERMS.len())];
        if open > 0 && random(2) == 0 {
            filter += ")";
            open -= 1;
        }
    }
    filter + &")".repeat(open)
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_database_and_the_browser_agree(owner: PgPool) {
    let server = Server::start(owner.clone()).await;
    let mut agent = server.acme().await;
    seed(&server, &agent, &owner).await;
    // Half-hour offset tests non-integer UTC day boundaries.
    agent.client = agent
        .client
        .clone()
        .time_zone(Some("Asia/Kolkata".to_owned()));
    let held = held(&agent).await;
    let mut state = 7_u64;
    let mut random = move |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap() % below
    };
    let mut matched = 0;
    let mut tried = BTreeSet::new();
    for _ in 0..400 {
        let filter = random_filter(&mut random);
        let words = filter.split([' ', '(', ')', '-']);
        let fields = words.filter_map(|word| word.split_once(':'));
        tried.extend(fields.map(|(field, _)| field.to_owned()));
        let sort = Sort::VARIANTS[random(Sort::VARIANTS.len())];
        let query = IssueQuery {
            filter: Some(filter.clone()),
            sort: Some(sort),
            view: None,
            limit: Some(200),
            cursor: None,
        };
        let page = agent.send(Issue::list(&query)).await.unwrap();
        // Browser replica excludes trashed issues (shown on a separate screen).
        let here = page.items.into_iter().filter(|i| i.trashed_at.is_none());
        let from_database: Vec<_> = here.map(|issue| issue.key).collect();
        let on_screen = listed(&held, &filter, sort);
        assert_eq!(from_database, on_screen, "{filter} by {sort:?}");
        matched += usize::from(!from_database.is_empty());
    }
    assert!(matched > 100, "only {matched} filters matched anything");
    let known = FIELDS.iter().map(ToString::to_string).collect();
    assert_eq!(tried, known, "a field that no filter had is not compared");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_term_that_cannot_be_read_is_named(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let other = server.workspace("other", "zebra").await;
    other
        .post("/teams", json!({ "key": "ZEBRA", "name": "z" }))
        .await;
    let foreign = other
        .post("/issues", json!({ "team": "ZEBRA", "title": "z" }))
        .await;
    let foreign = format!("key:{}", foreign["id"].as_str().unwrap());
    let refuse = |filter: &str| {
        let query = IssueQuery {
            filter: Some(filter.to_owned()),
            ..IssueQuery::default()
        };
        let path = Issue::list(&query).into_request().path;
        let agent = &agent;
        async move {
            agent
                .request(Method::Get, &path, Value::Null)
                .await
                .unwrap_err()
        }
    };
    for (filter, code) in [
        ("colour:red", "unknown_field"),
        ("status:Dunno", "unknown_reference"),
        ("key:ENG-7", "unknown_reference"),
        ("team:ZEBRA", "unknown_reference"),
        ("key:ZEBRA-1", "unknown_reference"),
        ("assignee:zebra", "unknown_reference"),
        (foreign.as_str(), "unknown_reference"),
        ("project:zebra", "unknown_reference"),
        ("milestone:zebra", "unknown_reference"),
        ("cycle:1", "unknown_reference"),
        ("priority:highest", "invalid_value"),
        ("created:yesterday", "invalid_value"),
        ("created:none", "invalid_value"),
        ("due:2026-02-30", "invalid_value"),
        ("label:bgu", "unknown_reference"),
        ("blocked:maybe", "invalid_value"),
        ("link:github.com/acme", "invalid_value"),
        ("link:ftp://example.com", "invalid_value"),
        ("estimate:big", "invalid_value"),
        ("estimate:>none", "invalid_value"),
        ("trashed:maybe", "invalid_value"),
        ("team:", "invalid_value"),
        ("team:ENG,,OPS", "invalid_value"),
        ("\"open", "invalid_value"),
        ("-", "invalid_value"),
        ("by:robot", "invalid_value"),
        ("a or", "invalid_value"),
        ("or a", "invalid_value"),
        ("a or or b", "invalid_value"),
        ("(a or) b", "invalid_value"),
        ("()", "invalid_value"),
        ("(a", "invalid_value"),
        ("main()", "invalid_value"),
        (
            &format!("{}a{}", "(".repeat(50), ")".repeat(50)),
            "invalid_value",
        ),
        (&"a ".repeat(51), "invalid_value"),
        (&"a".repeat(10_001), "too_long"),
    ] {
        let problem = refuse(filter).await;
        assert_eq!(problem.violations[0].field, "filter", "{filter}");
        assert_eq!(json!(problem.violations[0].code), code, "{filter}");
    }
    assert_eq!(
        refuse("status:x or (assignee:y priority:z)")
            .await
            .violations
            .len(),
        3
    );
    let zone = agent.client.clone().time_zone(Some("Mars/Base".to_owned()));
    assert!(
        zone.send(&Issue::list(&IssueQuery::default()))
            .await
            .is_err()
    );
}
