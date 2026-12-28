//! Writes of every kind from many sides at once, for the tests of what follows the log.

use std::sync::Arc;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use topos_api::{Method, Problem};

use crate::acme::field;
use crate::github::{GitHub, tell_at_random};
use crate::inbox::mark_what_is_read;
use crate::parts::link_to;
use crate::world::{Agent, Browser, Server, randomly};

async fn plan_at_random(
    agent: &Agent,
    issue: &str,
    choice: usize,
    random: &mut (dyn FnMut(usize) -> usize + Send),
) -> Result<Value, Problem> {
    let project = format!("project {}", random(3));
    let projects = format!("/projects/{}", project.replace(' ', "%20"));
    let milestone = format!("stage {}", random(3));
    let milestones = format!("{projects}/milestones");
    let of_project = format!("{milestones}/{}", milestone.replace(' ', "%20"));
    match choice {
        26 => {
            let new = json!({ "name": project, "teams": ["ENG"], "lead": "me" });
            agent.request(Method::Post, "/projects", new).await
        }
        27 => {
            let name = format!("project {}", random(3));
            let text = json!({ "name": name, "description": "Text", "status": "started" });
            agent.patch(&projects, text).await
        }
        28 => agent.delete(&projects).await,
        29 => {
            let new = json!({ "name": milestone, "position": random(3) });
            agent.request(Method::Post, &milestones, new).await
        }
        30 => {
            let name = format!("stage {}", random(3));
            let moved = json!({ "name": name, "position": random(3) });
            agent.patch(&of_project, moved).await
        }
        31 => agent.delete(&of_project).await,
        32 | 33 => {
            let planned = json!({ "project": project, "milestone": milestone });
            agent.patch(issue, planned).await
        }
        34 => {
            let cycle = ["active", "next", "3"][random(3)];
            agent.patch(issue, json!({ "cycle": cycle })).await
        }
        35 => {
            let today = jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC);
            let days = i64::try_from(random(20)).unwrap() - 10;
            let from = today.date() + jiff::Span::new().days(days);
            let cycles = json!({ "weeks": random(2) + 1, "startsOn": from, "timeZone": "UTC" });
            agent.patch("/teams/ENG", json!({ "cycles": cycles })).await
        }
        _ => agent.patch("/teams/ENG", json!({ "cycles": null })).await,
    }
}

pub fn some_key(random: &mut impl FnMut(usize) -> usize) -> String {
    format!("{}-{}", ["ENG", "OPS"][random(2)], random(30) + 1)
}

async fn write_a_part(
    agent: &Agent,
    random: &mut impl FnMut(usize) -> usize,
    issue: &str,
    text: &str,
) {
    let kinds = [
        "blocks",
        "blocked_by",
        "duplicate_of",
        "duplicated_by",
        "related",
    ];
    let (kind, other) = (kinds[random(kinds.len())], some_key(random));
    let relation = format!("{issue}/relations/{kind}/{other}");
    let labels = json!([format!("label {}", random(5))]);
    let url = format!(
        "https://github.com/Codertocat/Hello-World/pull/{}",
        random(4)
    );
    // Many ids: a comment in the trash keeps its own.
    let number = random(90);
    let id = format!("0193a7c2-0000-7000-8000-{number:012}");
    let text = &format!("@caleb{} {text}", number % 3);
    let comment = format!("/comments/{id}");
    let _ = match random(15) {
        0..=2 => {
            let new = json!({ "id": id, "body": text });
            let path = format!("{issue}/comments");
            agent.request(Method::Post, &path, new).await
        }
        3 => agent.patch(&comment, json!({ "body": text })).await,
        4 => agent.delete(&comment).await,
        5 | 6 => {
            let title = (random(2) == 0).then_some(text);
            let link = json!({ "url": url, "title": title });
            let path = format!("{issue}/links");
            agent.request(Method::Post, &path, link).await
        }
        7 => {
            let key = issue.rsplit('/').next().unwrap();
            let link = link_to(agent, key, &url).await;
            agent.delete(&link.unwrap_or_default()).await
        }
        8 | 9 => agent.put(&relation, Value::Null).await,
        10 => agent.delete(&relation).await,
        11 => agent.patch(issue, json!({ "addLabels": labels })).await,
        12 | 13 => {
            let path = format!("{comment}/restore");
            agent.request(Method::Post, &path, Value::Null).await
        }
        _ => {
            let field = ["labels", "removeLabels"][random(2)];
            agent.patch(issue, json!({ field: labels })).await
        }
    };
}

async fn write_a_view(agent: &Agent, random: &mut impl FnMut(usize) -> usize) {
    let view = format!("/views/view%20{}", random(4));
    let name = format!("view {}", random(4));
    let _ = match random(6) {
        0 => {
            let new = json!({ "name": name, "filter": "login" });
            agent.request(Method::Post, "/views", new).await
        }
        1 => {
            let change = json!({ "name": name, "filter": "priority:high" });
            agent.patch(&view, change).await
        }
        2 => agent.delete(&view).await,
        _ => {
            let favorite = match random(3) {
                0 => format!("/favorites{view}"),
                1 => format!("/favorites/projects/project%20{}", random(3)),
                _ => format!("/favorites/issues/{}", some_key(random)),
            };
            if random(4) == 0 {
                agent.delete(&favorite).await
            } else {
                agent.put(&favorite, Value::Null).await
            }
        }
    };
}

pub async fn write_at_random(agent: &Agent, seed: u64, count: u32) {
    let mut random = randomly(seed);
    let statuses = [
        "Backlog",
        "Todo",
        "In Progress",
        "In Review",
        "Done",
        "Canceled",
        "Extra",
        "More",
    ];
    for number in 0..count {
        let issue = format!("/issues/{}", some_key(&mut random));
        let status = statuses[random(statuses.len())];
        let named = format!("/teams/ENG/statuses/{}", status.replace(' ', "%20"));
        let label = format!("/labels/label%20{}", random(5));
        if random(2) == 0 {
            write_a_part(agent, &mut random, &issue, &format!("{seed}-{number}")).await;
            continue;
        }
        if random(8) == 0 {
            write_a_view(agent, &mut random).await;
            continue;
        }
        let _ = match random(37) {
            12 | 15 => {
                let new = json!({ "name": format!("label {}", random(5)) });
                agent.request(Method::Post, "/labels", new).await
            }
            13 => {
                let renamed = json!({ "name": format!("label {}", random(5)), "color": "#123456" });
                agent.patch(&label, renamed).await
            }
            14 => agent.delete(&label).await,
            16..=25 => write_one(agent, &issue, &mut random).await,
            choice @ 26.. => plan_at_random(agent, &issue, choice, &mut random).await,
            0..=2 => {
                let team = ["ENG", "OPS"][random(2)];
                let new = json!({ "team": team, "title": format!("{seed}-{number}") });
                agent.request(Method::Post, "/issues", new).await
            }
            3..=5 => agent.patch(&issue, json!({ "status": status })).await,
            6 => {
                agent
                    .patch(&issue, json!({ "priority": "high", "assignee": "me" }))
                    .await
            }
            7 => {
                agent
                    .patch(&issue, json!({ "assignee": null, "title": "Again" }))
                    .await
            }
            8 => {
                let new = json!({ "name": status, "category": "started" });
                let path = "/teams/ENG/statuses";
                agent.request(Method::Post, path, new).await
            }
            9 => {
                let to = statuses[random(statuses.len())].replace(' ', "%20");
                agent.delete(&format!("{named}?moveTo={to}")).await
            }
            10 => agent.patch(&named, json!({ "position": random(6) })).await,
            _ => {
                agent
                    .patch(&named, json!({ "name": format!("{status} {number}") }))
                    .await
            }
        };
    }
}

async fn move_people(server: &Server, admin: &Browser, count: u32) {
    let ann = admin.invite(server, "ann@example.com", "member").await;
    let member = "/users/ann@example.com";
    for number in 0..count {
        let username = json!({ "username": format!("caleb{}", number % 3), "name": "C" });
        let renamed = admin.request(Method::Patch, "/users/me", username);
        renamed.await.unwrap();
        mark_what_is_read(admin, number).await;
        let role = json!({ "role": if number % 2 == 0 { "admin" } else { "member" } });
        let changed = admin.request(Method::Patch, member, role);
        changed.await.unwrap();
        if number % 4 == 1 {
            let gone = admin.request(Method::Delete, member, Value::Null);
            gone.await.unwrap();
            let new = json!({ "emails": ["ann@example.com"], "role": "member" });
            admin.post("/invitations", new).await;
            ann.join("acme").await;
        }
    }
}

/// Batches, moves, merges, the trash and descriptions.
async fn write_one(
    agent: &Agent,
    issue: &str,
    random: &mut impl FnMut(usize) -> usize,
) -> Result<Value, Problem> {
    match random(12) {
        0 => {
            let new = json!({ "issues": [
                { "ref": "a", "team": "ENG", "title": "above", "estimate": random(9) },
                { "team": "OPS", "title": "under", "parent": "ref:a" },
            ] });
            let path = "/issues/batch";
            agent.request(Method::Post, path, new).await
        }
        1 | 2 => agent.delete(issue).await,
        3 | 10 => {
            // Query trashed issues directly so restores actually hit trashed rows.
            let trashed = agent.get("/issues?filter=trashed:yes").await;
            let trashed = field(&trashed, "key");
            let Some(key) = trashed.get(random(trashed.len().max(1))) else {
                return Ok(Value::Null);
            };
            let path = format!("/issues/{key}/restore");
            agent.request(Method::Post, &path, Value::Null).await
        }
        4 | 5 => {
            let other = if issue.contains("ENG") { "OPS" } else { "ENG" };
            let to = json!({ "team": other });
            agent.patch(issue, to).await
        }
        6 => {
            agent
                .patch(issue, json!({ "parent": some_key(random) }))
                .await
        }
        7 => {
            let [one, two, three] = [(); 3].map(|()| some_key(random));
            let ranked = json!({ "issues": [one, two], "set": { "rankAfter": three } });
            agent.patch("/issues/batch", ranked).await
        }
        8 | 9 => {
            let path = format!("{issue}/merge");
            let into = json!({ "into": some_key(random) });
            agent.request(Method::Post, &path, into).await
        }
        _ => {
            let read = agent.request(Method::Get, issue, Value::Null).await;
            let version = read.map_or(Value::Null, |issue| issue["descriptionVersion"].clone());
            let text =
                json!({ "description": random(1000).to_string(), "descriptionVersion": version });
            agent.patch(issue, text).await
        }
    }
}

/// Starts agents, GitHub and an admin, who all write to acme at once.
pub async fn write_from_every_side(
    server: &Arc<Server>,
    agent: &Arc<Agent>,
    seed: u64,
) -> JoinSet<()> {
    let mut writers = JoinSet::new();
    for seed in seed..seed + 4 {
        let agent = agent.clone();
        writers.spawn(async move { write_at_random(&agent, seed, 300).await });
    }
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let github = GitHub::connect(server, &caleb).await;
    writers.spawn(async move { tell_at_random(&github, seed + 4, 60).await });
    let server = server.clone();
    writers.spawn(async move { move_people(&server, &caleb, 20).await });
    writers
}

pub fn are_done(writers: &mut JoinSet<()>) -> bool {
    while let Some(done) = writers.try_join_next() {
        done.unwrap();
    }
    writers.is_empty()
}

/// Whether the random writes did each of the rare things at least once.
pub async fn assert_all_happened(owner: &PgPool) {
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "select object || ' ' || op, count(*) from changes where op in ('trash', 'restore') group by 1
         union all select 'move', count(*) from changes
           where object = 'issue' and op = 'update' and changed -> 'team' is not null
         union all select 'merge', count(*) from comments
           where body like '% was merged into this issue.%'",
    )
    .fetch_all(owner)
    .await
    .unwrap();
    assert_eq!(counts.len(), 6, "{counts:?}");
    assert!(counts.iter().all(|(_, count)| *count > 0), "{counts:?}");
}
