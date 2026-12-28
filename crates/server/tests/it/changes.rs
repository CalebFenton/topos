use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{ObjectKind, Op};

use crate::acme::two_teams;
use crate::random_writes::{are_done, assert_all_happened, write_from_every_side};
use crate::world::{Agent, Server};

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
        self.after = page["nextAfter"].as_i64().unwrap();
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
                    "/createdBy/user",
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
                    ("status", "team") => ("defaultStatus", object["key"] == change["team"]),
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
    assert_eq!(page["nextCursor"], Value::Null, "one page is enough here");
    logged(page["items"].as_array().unwrap(), &[])
}

fn logged(rows: &[Value], left_out: &[&str]) -> BTreeMap<String, Value> {
    let rows = rows.iter().cloned();
    rows.map(|mut row| {
        let fields = row.as_object_mut().unwrap();
        fields.retain(|name, value| {
            !["updatedAt", "progress"].contains(&name.as_str())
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
        assert_eq!(page["nextCursor"], Value::Null, "one page is enough here");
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
            if comment.get("trashedAt").is_some_and(|at| !at.is_null()) {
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

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_follower_ends_with_what_the_server_has(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    let (server, agent) = (Arc::new(server), Arc::new(agent));
    let mut writers = write_from_every_side(&server, &agent, 0).await;
    let mut follower = Follower::default();
    while !are_done(&mut writers) {
        // Use small pages to exercise pagination across concurrent writes.
        follower.read(&agent, 7, 1).await;
    }
    while follower.read(&agent, 200, 0).await > 0 {}
    assert_eq!(follower.after, agent.head().await);

    assert_all_happened(&server.owner).await;
    let mut whole = Whole::read(&agent).await;
    whole.add_trashed(&agent, &follower).await;
    let beside = [
        "url",
        "description",
        "subIssues",
        "issues",
        "links",
        "comments",
        "followers",
        "files",
    ];
    let mut server_has = BTreeMap::from([
        ("issue", logged(&whole.issues, &beside)),
        ("link", logged(&whole.links, &[])),
        (
            "comment",
            logged(&whole.comments, &["body", "mentions", "editedBy"]),
        ),
        ("cycle", listed(&agent, "/teams/ENG/cycles").await),
        ("workspace", logged(&[agent.get("/workspace").await], &[])),
    ]);
    for kind in ["link", "comment"] {
        let made = server_has[kind].len();
        assert!(made > 3, "the writers left {made} of {kind}");
    }
    for (kind, path) in [
        ("team", "/teams"),
        ("label", "/labels"),
        ("view", "/views"),
        ("user", "/users"),
        ("project", "/projects"),
    ] {
        server_has.insert(kind, listed(&agent, path).await);
    }
    let mut statuses = listed(&agent, "/teams/ENG/statuses").await;
    statuses.extend(listed(&agent, "/teams/OPS/statuses").await);
    server_has.insert("status", statuses);
    let mut milestones = BTreeMap::new();
    for id in server_has["project"].keys() {
        milestones.extend(listed(&agent, &format!("/projects/{id}/milestones")).await);
    }
    server_has.insert("milestone", milestones);

    // A kind that nobody writes, or that nobody compares, would prove nothing.
    let compared: BTreeSet<_> = server_has.keys().map(ToString::to_string).collect();
    assert_eq!(follower.seen, compared, "written, and compared");
    // Nobody here writes a file: the log has no row of one until it is trashed (`file.rs`).
    let document = topos_server::document();
    let kinds = &document["components"]["schemas"]["ObjectKind"]["enum"];
    let kinds = kinds.as_array().unwrap().iter();
    let kinds = kinds.map(|kind| kind.as_str().unwrap().to_owned());
    let kinds: BTreeSet<_> = kinds.filter(|kind| kind != "file").collect();
    assert_eq!(follower.seen, kinds, "written, and there are");
    for (kind, objects) in &server_has {
        assert_same(&follower, kind, objects);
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
    assert_eq!(empty["nextAfter"], head);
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
    assert_eq!(page["nextAfter"], head + 2);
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
    let same = json!({ "name": "Eng", "key": "eng", "defaultStatus": "Backlog" });
    agent.patch("/teams/ENG", same).await.unwrap();
    agent
        .patch("/teams/ENG/statuses/Todo", json!({ "position": 1 }))
        .await
        .unwrap();
    assert_eq!(agent.head().await, head);
    let problem = agent
        .request(topos_api::Method::Get, "/changes?after=9999", Value::Null)
        .await;
    assert_eq!(problem.unwrap_err().violations[0].field, "after");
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
