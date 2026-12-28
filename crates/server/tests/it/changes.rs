use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use topos_api::{ObjectKind, Op, Problem};

use crate::github::{GitHub, tell_at_random};
use crate::inbox::mark_what_is_read;
use crate::lifecycle;
use crate::world::{Agent, Browser, Server, randomly};

#[derive(Default)]
struct Follower {
    after: i64,
    objects: BTreeMap<(String, String), Value>,
    seen: BTreeSet<String>,
}

impl Follower {
    async fn read(&mut self, agent: &Agent, limit: u32, wait: u32) -> usize {
        let path = format!("/changes?after={}&limit={limit}&wait={wait}", self.after);
        let page = agent.get(&path).await;
        let items = page["items"].as_array().unwrap();
        for change in items {
            assert!(change["seq"].as_i64().unwrap() > self.after, "out of order");
            self.after = change["seq"].as_i64().unwrap();
            self.apply(change);
        }
        self.after = page["next_after"].as_i64().unwrap();
        items.len()
    }

    fn apply(&mut self, change: &Value) {
        let text = |name: &str| change[name].as_str().unwrap().to_owned();
        let of = (text("object"), text("id"));
        self.seen.insert(of.0.clone());
        if change["op"] == "delete" {
            self.objects.remove(&of).unwrap();
            return;
        }
        let changed = change["changed"].as_object().unwrap();
        let object = self.objects.entry(of.clone()).or_insert_with(|| json!({}));
        for (field, sides) in changed {
            let known = object.get(field).unwrap_or(&Value::Null);
            assert_eq!(
                known, &sides["from"],
                "{field} of {of:?} changed with no row"
            );
            object[field] = sides["to"].clone();
        }
        let project = object["project"].clone();
        // Propagate handle renames across referencing objects because the log emits only the renamed row.
        if let ("user", Some(name)) = (of.0.as_str(), changed.get("username")) {
            for object in self.objects.values_mut() {
                for place in [
                    "/assignee",
                    "/lead",
                    "/created_by/user",
                    "/author/user",
                    "/read/user",
                ] {
                    if let Some(user) = object.pointer_mut(place).filter(|u| **u == name["from"]) {
                        *user = name["to"].clone();
                    }
                }
            }
        }
        if let ("issue", Some(key)) = (of.0.as_str(), changed.get("key")) {
            for object in self.objects.values_mut().filter(|_| !key["from"].is_null()) {
                for (_, value) in object.as_object_mut().unwrap() {
                    let one = std::slice::from_mut(value);
                    let all = match one {
                        [Value::Array(all)] => all.as_mut_slice(),
                        one => one,
                    };
                    let old = all.iter_mut().filter(|value| **value == key["from"]);
                    old.for_each(|value| *value = key["to"].clone());
                }
            }
        }
        if let ("label", Some(name)) = (of.0.as_str(), changed.get("name")) {
            for object in self.objects.values_mut() {
                let labels = object.get_mut("labels").and_then(Value::as_array_mut);
                let Some(labels) = labels else { continue };
                if let Some(label) = labels.iter_mut().find(|label| **label == name["from"]) {
                    *label = name["to"].clone();
                    labels.sort_by_key(ToString::to_string);
                }
            }
        }
        if let ("update", Some(name)) = (text("op").as_str(), changed.get("name")) {
            for ((kind, _), object) in &mut self.objects {
                // Scope status renames by team and milestone renames by project.
                let (field, there) = match (of.0.as_str(), kind.as_str()) {
                    ("status", "team") => ("default_status", object["key"] == change["team"]),
                    ("status", "issue") => ("status", object["team"] == change["team"]),
                    ("project", "issue" | "milestone") => ("project", true),
                    ("milestone", "issue") => ("milestone", object["project"] == project),
                    _ => continue,
                };
                if there && object.get(field) == Some(&name["from"]) {
                    object[field] = name["to"].clone();
                }
            }
        }
    }

    fn of_kind(&self, kind: &str) -> BTreeMap<&str, &Value> {
        let objects = self.objects.iter().filter(|((of, _), _)| of == kind);
        objects
            .map(|((_, id), object)| (id.as_str(), object))
            .collect()
    }
}

async fn listed(agent: &Agent, path: &str) -> BTreeMap<String, Value> {
    let page = agent.get(path).await;
    assert_eq!(page["next_cursor"], Value::Null, "one page is enough here");
    logged(page["items"].as_array().unwrap(), &[])
}

fn logged(rows: &[Value], left_out: &[&str]) -> BTreeMap<String, Value> {
    let rows = rows.iter().cloned();
    rows.map(|mut row| {
        let fields = row.as_object_mut().unwrap();
        fields.retain(|name, value| {
            !["updated_at", "progress"].contains(&name.as_str())
                && !left_out.contains(&name.as_str())
                && !value.is_null()
        });
        (fields["id"].as_str().unwrap().to_owned(), row)
    })
    .collect()
}

struct Whole {
    issues: Vec<Value>,
    links: Vec<Value>,
    comments: Vec<Value>,
}

impl Whole {
    async fn read(agent: &Agent) -> Self {
        let page = agent.get("/issues?limit=200&filter=trashed:yes,no").await;
        assert_eq!(page["next_cursor"], Value::Null, "one page is enough here");
        let mut whole = Self {
            issues: Vec::new(),
            links: Vec::new(),
            comments: Vec::new(),
        };
        for issue in page["items"].as_array().unwrap() {
            let path = format!("/issues/{}/context", issue["key"].as_str().unwrap());
            let context = agent.get(&path).await;
            for (parts, name) in [
                (&mut whole.links, "links"),
                (&mut whole.comments, "comments"),
            ] {
                parts.extend(context[name].as_array().unwrap().iter().cloned());
            }
            whole.issues.push(context);
        }
        whole
    }

    /// Adds the comments that `follower` knows to be in the trash, as the server has them.
    async fn add_trashed(&mut self, agent: &Agent, follower: &Follower) {
        for (id, comment) in follower.of_kind("comment") {
            if comment.get("trashed_at").is_some_and(|at| !at.is_null()) {
                self.comments
                    .push(agent.get(&format!("/comments/{id}")).await);
            }
        }
    }
}

fn assert_same(follower: &Follower, kind: &str, server: &BTreeMap<String, Value>) {
    let follower = follower.of_kind(kind);
    assert_eq!(follower.len(), server.len(), "{kind}");
    for (id, object) in follower {
        let mut object = object.clone();
        object
            .as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
        assert_eq!(object, server[id], "{kind}");
    }
}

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
            agent
                .request(topos_api::Method::Post, "/projects", new)
                .await
        }
        27 => {
            let name = format!("project {}", random(3));
            let text = json!({ "name": name, "description": "Text", "status": "started" });
            agent.patch(&projects, text).await
        }
        28 => agent.delete(&projects).await,
        29 => {
            let new = json!({ "name": milestone, "position": random(3) });
            agent
                .request(topos_api::Method::Post, &milestones, new)
                .await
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
            let cycles = json!({ "weeks": random(2) + 1, "starts_on": from, "time_zone": "UTC" });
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
            agent.request(topos_api::Method::Post, &path, new).await
        }
        3 => agent.patch(&comment, json!({ "body": text })).await,
        4 => agent.delete(&comment).await,
        5 | 6 => {
            let title = (random(2) == 0).then_some(text);
            let link = json!({ "url": url, "title": title });
            agent.put(&format!("{issue}/links"), link).await
        }
        7 => agent.delete(&format!("{issue}/links?url={url}")).await,
        8 | 9 => agent.put(&relation, Value::Null).await,
        10 => agent.delete(&relation).await,
        11 => agent.patch(issue, json!({ "add_labels": labels })).await,
        12 | 13 => {
            let path = format!("{comment}/restore");
            agent
                .request(topos_api::Method::Post, &path, Value::Null)
                .await
        }
        _ => {
            let field = ["labels", "remove_labels"][random(2)];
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
            agent.request(topos_api::Method::Post, "/views", new).await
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
                agent.request(topos_api::Method::Post, "/labels", new).await
            }
            13 => {
                let renamed = json!({ "name": format!("label {}", random(5)), "color": "#123456" });
                agent.patch(&label, renamed).await
            }
            14 => agent.delete(&label).await,
            16..=25 => lifecycle::write_one(agent, &issue, &mut random).await,
            choice @ 26.. => plan_at_random(agent, &issue, choice, &mut random).await,
            0..=2 => {
                let team = ["ENG", "OPS"][random(2)];
                let new = json!({ "team": team, "title": format!("{seed}-{number}") });
                agent.request(topos_api::Method::Post, "/issues", new).await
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
                agent.request(topos_api::Method::Post, path, new).await
            }
            9 => {
                let to = statuses[random(statuses.len())].replace(' ', "%20");
                agent.delete(&format!("{named}?move_to={to}")).await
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
        let renamed = admin.request(topos_api::Method::Patch, "/users/me", username);
        renamed.await.unwrap();
        mark_what_is_read(admin, number).await;
        let role = json!({ "role": if number % 2 == 0 { "admin" } else { "member" } });
        let changed = admin.request(topos_api::Method::Patch, member, role);
        changed.await.unwrap();
        if number % 4 == 1 {
            let gone = admin.request(topos_api::Method::Delete, member, Value::Null);
            gone.await.unwrap();
            let new = json!({ "emails": ["ann@example.com"], "role": "member" });
            admin.post("/invitations", new).await;
            ann.join("acme").await;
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

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_follower_ends_with_what_the_server_has(owner: PgPool) {
    let (server, agent) = lifecycle::world(owner).await;
    let (server, agent) = (Arc::new(server), Arc::new(agent));
    let mut writers = write_from_every_side(&server, &agent, 0).await;
    let mut follower = Follower::default();
    while !are_done(&mut writers) {
        // Use small pages to exercise pagination across concurrent writes.
        follower.read(&agent, 7, 1).await;
    }
    while follower.read(&agent, 200, 0).await > 0 {}
    assert_eq!(follower.after, agent.head().await);

    lifecycle::assert_all_happened(&server.owner).await;
    let mut whole = Whole::read(&agent).await;
    whole.add_trashed(&agent, &follower).await;
    let beside = [
        "url",
        "description",
        "sub_issues",
        "issues",
        "links",
        "comments",
        "followers",
        "files",
    ];
    assert_same(&follower, "issue", &logged(&whole.issues, &beside));
    assert_same(&follower, "link", &logged(&whole.links, &[]));
    assert_same(
        &follower,
        "comment",
        &logged(&whole.comments, &["body", "mentions", "edited_by"]),
    );
    for kind in [&whole.links, &whole.comments] {
        assert!(kind.len() > 3, "the writers made too few of a kind");
    }
    let mut statuses = listed(&agent, "/teams/ENG/statuses").await;
    statuses.extend(listed(&agent, "/teams/OPS/statuses").await);
    assert_same(&follower, "status", &statuses);
    assert_same(&follower, "team", &listed(&agent, "/teams").await);
    assert_same(&follower, "label", &listed(&agent, "/labels").await);
    assert_same(&follower, "view", &listed(&agent, "/views").await);
    assert_same(&follower, "user", &listed(&agent, "/users").await);
    let projects = listed(&agent, "/projects").await;
    assert_same(&follower, "project", &projects);
    let mut milestones = BTreeMap::new();
    for id in projects.keys() {
        milestones.extend(listed(&agent, &format!("/projects/{id}/milestones")).await);
    }
    assert_same(&follower, "milestone", &milestones);
    assert_same(
        &follower,
        "cycle",
        &listed(&agent, "/teams/ENG/cycles").await,
    );
    // Random deletes can leave zero projects or milestones; check the log saw both.
    for kind in ["project", "milestone"] {
        assert!(follower.seen.contains(kind), "the writers made no {kind}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_wait_ends_when_something_happens(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = Arc::new(server.acme().await);
    let [one, _] = agent.issues(["One", "Two"]).await;
    let head = agent.head().await;

    let started = Instant::now();
    let empty = agent.get(&format!("/changes?after={head}&wait=1")).await;
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["next_after"], head);
    assert!(started.elapsed() >= Duration::from_secs(1));

    let waiting = tokio::spawn({
        let (agent, path) = (
            agent.clone(),
            format!("/changes?after={head}&issue={one}&wait=20"),
        );
        async move { agent.get(&path).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    agent
        .patch("/issues/ENG-2", json!({ "priority": "low" }))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waiting.is_finished());
    agent
        .patch(&format!("/issues/{one}"), json!({ "status": "Done" }))
        .await
        .unwrap();
    let page = waiting.await.unwrap();
    let changes = page["items"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0]["changed"]["status"],
        json!({ "from": "Backlog", "to": "Done" })
    );
    assert_eq!(
        changes[0]["actor"],
        json!({ "user": "caleb", "agent": true, "client": "test" })
    );
    assert_eq!(page["next_after"], head + 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_write_that_changes_nothing_logs_nothing(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [key] = agent.issues(["Same"]).await;
    let path = format!("/issues/{key}");
    let before = agent.get(&path).await;
    let head = agent.head().await;
    let same =
        json!({ "title": " Same ", "status": "backlog", "assignee": null, "priority": "none" });
    assert_eq!(agent.patch(&path, same).await.unwrap(), before);
    let same = json!({ "name": "Eng", "key": "eng", "default_status": "Backlog" });
    agent.patch("/teams/ENG", same).await.unwrap();
    agent
        .patch("/teams/ENG/statuses/Todo", json!({ "position": 1 }))
        .await
        .unwrap();
    assert_eq!(agent.head().await, head);
    let problem = agent
        .request(topos_api::Method::Get, "/changes?after=9999", Value::Null)
        .await;
    assert_eq!(problem.unwrap_err().errors[0].field, "after");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_name_from_a_newer_server_reads_as_unknown_after_a_rollback(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let head = agent.head().await;
    agent.issues(["One", "Two"]).await;
    sqlx::query("update changes set object = 'board', op = 'archive' where seq = $1")
        .bind(head + 1)
        .execute(&server.owner)
        .await
        .unwrap();
    let page = agent.get(&format!("/changes?after={head}")).await;
    let rows = page["items"].as_array().unwrap().iter();
    let rows = rows.map(|row| [&row["object"], &row["op"]].map(|name| name.as_str().unwrap()));
    assert_eq!(
        rows.collect::<Vec<_>>(),
        [["unknown", "unknown"], ["issue", "create"]]
    );

    for (op, name) in [(Op::Create, "create"), (Op::Reset, "reset")] {
        let stored: (String, Op) = sqlx::query_as("select $1, $1")
            .bind(op)
            .fetch_one(&server.owner)
            .await
            .unwrap();
        assert_eq!(stored, (name.to_owned(), op));
    }
    let kinds = vec![ObjectKind::Workspace, ObjectKind::File];
    let stored: Vec<ObjectKind> = sqlx::query_scalar("select unnest($1)")
        .bind(&kinds)
        .fetch_all(&server.owner)
        .await
        .unwrap();
    assert_eq!(stored, kinds);
}
