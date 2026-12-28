use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use serde_json::{Value, json};

use crate::world::{Agent, Browser};

/// Seed objects matching `PATH_PARAMETERS` in `src/document/components.rs`, and return the
/// parameters whose value only the server chooses.
pub async fn seed(
    agent: &Agent,
    caleb: &Browser,
    ann: &Browser,
    slug: &str,
) -> [(&'static str, String); 2] {
    let new = json!({ "emails": ["ann@example.com", "ben@example.com"], "role": "member" });
    caleb.post("/invitations", new).await;
    ann.join(slug).await;
    agent.post("/labels", json!({ "name": "bug" })).await;
    agent
        .post("/teams", json!({ "key": "ENG", "name": "Eng" }))
        .await;
    agent.post("/views", json!({ "name": "In review" })).await;
    agent
        .issues(["Login by email", "Rotate the mail key"])
        .await;
    let id = "0193a7c2-9d14-7c55-8e21-4f0b6a7c8d9e";
    let comment = json!({ "id": id, "body": "Seen on Safari too." });
    agent.post("/issues/ENG-1/comments", comment).await;
    for text in ["Seen on Safari 18 too.", "Seen on Safari 19 too."] {
        let text = json!({ "body": text });
        agent.patch(&format!("/comments/{id}"), text).await.unwrap();
    }
    for (version, text) in [(1, "First."), (2, "Second.")] {
        let text = json!({ "description": text, "descriptionVersion": version });
        agent.patch("/issues/ENG-1", text).await.unwrap();
    }
    let project = json!({ "name": "Login rewrite", "teams": ["ENG"], "description": "First." });
    agent.post("/projects", project).await;
    let project = "/projects/Login%20rewrite";
    for (version, text) in [(1, "Second."), (2, "Third.")] {
        let text = json!({ "description": text, "descriptionVersion": version });
        agent.patch(project, text).await.unwrap();
    }
    let milestones = format!("{project}/milestones");
    agent.post(&milestones, json!({ "name": "Beta" })).await;
    run_cycles(agent, "ENG").await;
    let link = json!({ "url": "https://github.com/acme/api/pull/9" });
    let link = agent.post("/issues/ENG-1/links", link).await;
    let link = link["id"].as_str().unwrap().to_owned();
    let file = agent.upload("shot.png", b"\x89PNG\r\n\x1a\n").await;
    let file = file.unwrap();
    let shown = json!({ "body": file.markdown });
    agent.post("/issues/ENG-1/comments", shown).await;
    [("file", file.id.to_string()), ("link", link)]
}

async fn run_cycles(agent: &Agent, team: &str) {
    let today = jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date();
    let cycles = json!({ "weeks": 2, "startsOn": today, "timeZone": "UTC" });
    let path = format!("/teams/{team}");
    agent
        .patch(&path, json!({ "cycles": cycles }))
        .await
        .unwrap();
}

/// The names and ids of one object of every kind that a path can name.
pub async fn seed_foreign(agent: &Agent, owner: &Browser) -> Vec<String> {
    let mut made = BTreeMap::new();
    for (kind, path, new) in [
        ("label", "/labels", json!({ "name": "zebra label" })),
        (
            "team",
            "/teams",
            json!({ "key": "ZEBRA", "name": "zebra team" }),
        ),
        (
            "status",
            "/teams/ZEBRA/statuses",
            json!({ "name": "zebra status", "category": "started" }),
        ),
        (
            "issue",
            "/issues",
            json!({ "team": "ZEBRA", "title": "zebra issue" }),
        ),
        ("view", "/views", json!({ "name": "zebra view" })),
        (
            "project",
            "/projects",
            json!({ "name": "zebra project", "teams": ["ZEBRA"] }),
        ),
        (
            "milestone",
            "/projects/zebra%20project/milestones",
            json!({ "name": "zebra milestone" }),
        ),
        (
            "comment",
            "/issues/ZEBRA-1/comments",
            json!({ "body": "zebra text" }),
        ),
        (
            "link",
            "/issues/ZEBRA-1/links",
            json!({ "url": "https://zebra.test/pull/1" }),
        ),
    ] {
        made.insert(kind, agent.post(path, new).await);
    }
    let file = agent.upload("zebra.log", b"zebra bytes").await.unwrap();
    made.insert("file", json!(file));
    made.insert("user", agent.get("/users/me").await);
    made.insert("workspace", agent.get("/workspace").await);
    let guest = json!({ "emails": ["zebra-guest@example.com"], "role": "member" });
    let guest = owner.post("/invitations", guest).await["items"][0].take();
    made.insert("invitation", guest);
    // Its name is no secret, and tokens of other people have the same.
    let token = agent.get("/tokens").await["items"][0]["id"].take();
    made.insert("token", json!({ "id": token }));
    run_cycles(agent, "ZEBRA").await;
    // Every team with cycles has the numbers 1 to N.
    let cycle = agent.get("/teams/ZEBRA/cycles/active").await["id"].take();
    made.insert("cycle", json!({ "id": cycle }));
    let kinds: BTreeSet<_> = made.keys().copied().collect();
    assert_eq!(
        kinds,
        kinds_in_paths(),
        "a kind of object has no foreign one"
    );

    let mut handles = Vec::new();
    for object in made.values() {
        let named = ["id", "key", "slug", "username", "email", "name"];
        let named = named.iter().filter_map(|field| object[field].as_str());
        // The id, and the first of its names, which is its handle.
        handles.extend(named.take(2).map(str::to_owned));
    }
    handles
}

/// What the path parameters of the document name. A `version` is a number, and of a text.
fn kinds_in_paths() -> BTreeSet<&'static str> {
    static DOCUMENT: LazyLock<Value> = LazyLock::new(topos_server::document);
    let parameters = DOCUMENT["components"]["parameters"].as_object().unwrap();
    let handles = parameters.values().filter(|parameter| {
        parameter["in"] == "path" && parameter["schema"]["$ref"] == "#/components/schemas/Ref"
    });
    let names = handles.map(|parameter| parameter["name"].as_str().unwrap());
    let kinds = names.filter(|name| *name != "version");
    let kinds = kinds.map(|name| match name {
        "relatedIssue" => "issue",
        "workspaceSlug" => "workspace",
        other => other,
    });
    kinds.collect()
}
