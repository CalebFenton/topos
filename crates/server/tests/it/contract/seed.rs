use serde_json::json;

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
    [("file", file.unwrap().id.to_string()), ("link", link)]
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

pub async fn seed_foreign(agent: &Agent) -> Vec<String> {
    let file = agent.upload("zebra.log", b"zebra bytes").await.unwrap();
    let created = [
        json!(file),
        agent
            .post("/labels", json!({ "name": "zebra label" }))
            .await,
        agent
            .post("/teams", json!({ "key": "ZEBRA", "name": "zebra team" }))
            .await,
        agent
            .post(
                "/teams/ZEBRA/statuses",
                json!({ "name": "zebra status", "category": "started" }),
            )
            .await,
        agent
            .post(
                "/issues",
                json!({ "team": "ZEBRA", "title": "zebra issue" }),
            )
            .await,
        agent.post("/views", json!({ "name": "zebra view" })).await,
        agent.get("/users/me").await,
        agent
            .post(
                "/projects",
                json!({ "name": "zebra project", "teams": ["ZEBRA"] }),
            )
            .await,
        agent
            .post(
                "/projects/zebra%20project/milestones",
                json!({ "name": "zebra milestone" }),
            )
            .await,
        agent
            .post("/issues/ZEBRA-1/comments", json!({ "body": "zebra text" }))
            .await,
        agent
            .post(
                "/issues/ZEBRA-1/links",
                json!({ "url": "https://zebra.test/pull/1" }),
            )
            .await,
    ];
    run_cycles(agent, "ZEBRA").await;
    // Omit cycle number because every team with cycles shares numbers 1..N.
    let cycle = agent.get("/teams/ZEBRA/cycles/active").await;
    let mut handles = vec![cycle["id"].as_str().unwrap().to_owned()];
    for object in &created {
        let handle = ["key", "username", "name"]
            .iter()
            .find_map(|field| object[field].as_str());
        handles.push(object["id"].as_str().unwrap().to_owned());
        handles.extend(handle.map(str::to_owned));
    }
    handles
}
