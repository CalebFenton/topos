use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::Method;

use crate::world::{Agent, Server};

fn today() -> Date {
    Timestamp::now().to_zoned(TimeZone::UTC).date()
}

fn in_days(days: i64) -> Timestamp {
    let day = today() + days.days();
    day.at(1, 0, 0, 0)
        .to_zoned(TimeZone::UTC)
        .unwrap()
        .timestamp()
}

async fn weekly(server: &Server) -> Agent {
    let agent = server.acme().await;
    let cycles = json!({ "weeks": 1, "startsOn": today(), "timeZone": "UTC" });
    let team = agent.patch("/teams/ENG", json!({ "cycles": cycles })).await;
    assert_eq!(team.unwrap()["cycles"], cycles);
    agent
}

async fn states(agent: &Agent) -> Vec<String> {
    let page = agent.get("/teams/ENG/cycles").await;
    let cycles = page["items"].as_array().unwrap().iter();
    cycles
        .map(|cycle| format!("{} {}", cycle["number"], cycle["state"].as_str().unwrap()))
        .collect()
}

async fn cycle_of(agent: &Agent, issue: &str) -> Value {
    agent.get(&format!("/issues/{issue}")).await["cycle"].clone()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_cycle_that_ends_hands_its_open_issues_on(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = weekly(&server).await;
    let upcoming = ["1 active", "2 upcoming", "3 upcoming", "4 upcoming"];
    assert_eq!(states(&agent).await, upcoming);
    let [open, started, done, planned] = agent.issues(["a", "b", "c", "d"]).await;
    for (issue, change) in [
        (&open, json!({ "cycle": "active" })),
        (&started, json!({ "cycle": "1", "status": "In Progress" })),
        (&done, json!({ "cycle": "active", "status": "Done" })),
        (&planned, json!({ "cycle": "next" })),
    ] {
        agent
            .patch(&format!("/issues/{issue}"), change)
            .await
            .unwrap();
    }

    let head = agent.head().await;
    server.store.turn_cycles(in_days(6)).await.unwrap();
    assert_eq!(agent.head().await, head);
    let before = agent.get(&format!("/issues/{open}")).await;

    let twin = Server::start(server.owner.clone()).await;
    let (one, two) = tokio::join!(
        server.store.turn_cycles(in_days(7)),
        twin.store.turn_cycles(in_days(7)),
    );
    one.unwrap();
    two.unwrap();
    let now = [
        "1 completed",
        "2 active",
        "3 upcoming",
        "4 upcoming",
        "5 upcoming",
    ];
    assert_eq!(states(&agent).await, now);
    for (issue, cycle) in [(&open, "2"), (&started, "2"), (&done, "1"), (&planned, "2")] {
        assert_eq!(cycle_of(&agent, issue).await, cycle, "{issue}");
    }
    let after = agent.get(&format!("/issues/{open}")).await;
    assert_eq!(after["updatedAt"], before["updatedAt"]);
    let closed = agent.get("/teams/ENG/cycles/1").await;
    let count =
        json!({ "backlog": 1, "unstarted": 0, "started": 1, "completed": 1, "canceled": 0 });
    assert_eq!(closed["progress"], count);
    let running = agent.get("/teams/ENG/cycles/active").await;
    assert_eq!(running["progress"]["backlog"], 2);

    let log = agent.get(&format!("/changes?after={head}")).await;
    let log = log["items"].as_array().unwrap();
    let rows: Vec<_> = log
        .iter()
        .map(|row| {
            let topos = json!({ "user": null, "agent": false, "client": "topos" });
            assert_eq!(row["actor"], topos);
            let text = |name: &str| row[name].as_str().unwrap().to_owned();
            [text("op"), text("object"), text("handle")].join(" ")
        })
        .collect();
    let expected = [
        "update cycle 1".to_owned(),
        "update cycle 2".to_owned(),
        "create cycle 5".to_owned(),
        format!("update issue {open}"),
        format!("update issue {started}"),
    ];
    assert_eq!(rows, expected);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn no_open_issue_is_in_a_cycle_that_is_over(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = weekly(&server).await;
    let [key, other] = agent.issues(["a", "b"]).await;
    let path = format!("/issues/{key}");
    let edit = |body: Value| agent.patch(&path, body);
    edit(json!({ "cycle": "active", "status": "Done" }))
        .await
        .unwrap();
    server.store.turn_cycles(in_days(7)).await.unwrap();
    assert_eq!(cycle_of(&agent, &key).await, "1");

    let other = format!("/issues/{other}");
    let late = agent.patch(&other, json!({ "cycle": "1" }));
    let problem = late.await.unwrap_err();
    assert_eq!(problem.violations[0].field, "cycle");
    assert_eq!(problem.violations[0].candidates, ["2", "3", "4", "5"]);
    edit(json!({ "cycle": "1" })).await.unwrap();
    let reopened = edit(json!({ "status": "Todo" })).await.unwrap();
    assert_eq!(reopened["cycle"], "2");
    assert_eq!(
        agent.get("/teams/ENG/cycles/1").await["progress"]["completed"],
        1
    );

    edit(json!({ "cycle": "4" })).await.unwrap();
    let planned = json!({ "cycle": "active" });
    agent.patch(&other, planned).await.unwrap();
    agent
        .patch("/teams/ENG", json!({ "cycles": null }))
        .await
        .unwrap();
    assert_eq!(states(&agent).await[..1], ["1 completed"]);
    assert!(
        !states(&agent)
            .await
            .iter()
            .any(|one| one.contains("upcoming"))
    );
    assert_eq!(cycle_of(&agent, &key).await, Value::Null);
    let none = agent.get("/issues?filter=cycle:active").await;
    assert_eq!(none["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_schedule_that_cannot_be_is_refused(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let schedule = |weeks: i32, from: Date, zone: &str| {
        let cycles = json!({ "weeks": weeks, "startsOn": from, "timeZone": zone });
        agent.patch("/teams/ENG", json!({ "cycles": cycles }))
    };
    let far = today() + 400.days();
    for (weeks, from, zone, field) in [
        (0, today(), "UTC", "cycles.weeks"),
        (9, today(), "UTC", "cycles.weeks"),
        (1, far, "UTC", "cycles.startsOn"),
        (1, today(), "Mars/Base", "cycles.timeZone"),
    ] {
        let problem = schedule(weeks, from, zone).await.unwrap_err();
        assert_eq!(problem.violations[0].field, field, "{problem:?}");
    }
    assert_eq!(states(&agent).await, Vec::<String>::new());

    // Extreme time zones (UTC+14 and UTC-12) bound local midnight.
    for (zone, hours) in [("Pacific/Kiritimati", 10), ("Etc/GMT+12", 36)] {
        let from = today() + 1.days();
        schedule(1, from, zone).await.unwrap();
        let start = today()
            .at(0, 0, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
            .timestamp()
            + hours.hours();
        server.store.turn_cycles(start - 1.second()).await.unwrap();
        assert!(
            states(&agent)
                .await
                .iter()
                .all(|one| !one.contains("active")),
            "{zone}"
        );
        server.store.turn_cycles(start).await.unwrap();
        assert!(
            states(&agent)
                .await
                .iter()
                .any(|one| one.contains("active")),
            "{zone}"
        );
        agent
            .patch("/teams/ENG", json!({ "cycles": null }))
            .await
            .unwrap();
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_cycle_is_of_one_team_and_counts_no_trash(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = weekly(&server).await;
    let ops = json!({ "key": "OPS", "name": "Ops" });
    agent.post("/teams", ops).await;
    let [moved, trashed, stays] = agent.issues(["a", "b", "c"]).await;
    for key in [&moved, &trashed, &stays] {
        let planned = json!({ "cycle": "active" });
        let path = format!("/issues/{key}");
        agent.patch(&path, planned).await.unwrap();
    }
    let path = format!("/issues/{moved}");
    let there = agent.patch(&path, json!({ "team": "OPS" }));
    assert_eq!(there.await.unwrap()["cycle"], Value::Null);
    agent.delete(&format!("/issues/{trashed}")).await.unwrap();
    server.store.turn_cycles(in_days(7)).await.unwrap();
    assert_eq!(
        agent.get("/teams/ENG/cycles/1").await["progress"]["backlog"],
        1
    );
    let path = format!("/issues/{trashed}/restore");
    let back = agent.request(Method::Post, &path, Value::Null).await;
    assert_eq!(back.unwrap()["cycle"], "2");
}
