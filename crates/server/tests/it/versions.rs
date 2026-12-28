use serde_json::json;
use sqlx::PgPool;

use crate::lifecycle::world;
use crate::world::{Agent, Server};

/// Saves each of `texts` as the description of what is at `path`.
async fn save_texts(agent: &Agent, path: &str, texts: &[&str]) {
    for text in texts {
        let version = agent.get(path).await["description_version"].clone();
        let new = json!({ "description": text, "description_version": version });
        let saved = agent.patch(path, new).await.unwrap();
        assert_eq!(
            saved["description_version"],
            version.as_i64().unwrap() + 1,
            "{path}: every save moves the version"
        );
        assert_eq!(agent.get(path).await["description"], *text, "{path}");
    }
}

async fn versions_kept(agent: &Agent, path: &str) -> Vec<i64> {
    let kept = agent.get(&format!("{path}/description-versions")).await;
    let kept = kept["items"].as_array().unwrap().iter();
    kept.map(|kept| kept["version"].as_i64().unwrap()).collect()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_saves_of_a_person_who_types_are_one_edit_and_those_of_an_agent_are_not(owner: PgPool) {
    let server = Server::start(owner).await;
    let person = server.in_person("acme", "caleb").await;
    let agent = server.workspace("agents", "ann").await;
    for (writer, steps) in [(&person, &[1][..]), (&agent, &[4, 3, 2, 1][..])] {
        let team = json!({ "key": "ENG", "name": "Eng" });
        writer.post("/teams", team).await;
        let new = json!({ "team": "ENG", "title": "t", "description": "first" });
        writer.post("/issues", new).await;
        let new = json!({ "name": "Login", "teams": ["ENG"], "description": "first" });
        writer.post("/projects", new).await;
        for path in ["/issues/ENG-1", "/projects/Login"] {
            save_texts(writer, path, &["a", "ab", "abc", "abcd"]).await;
            assert_eq!(versions_kept(writer, path).await, steps, "{path}");
            let first = writer.get(&format!("{path}/description-versions/1")).await;
            assert_eq!(first["description"], "first", "{path}");
        }
    }

    for path in ["/issues/ENG-1", "/projects/Login"] {
        // To bring back an earlier text loses nothing of the text that it replaces.
        save_texts(&person, path, &["first"]).await;
        assert_eq!(versions_kept(&person, path).await, [5, 1], "{path}");
    }
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update description_versions set created_at = created_at - interval '11 minutes';
         commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    for path in ["/issues/ENG-1", "/projects/Login"] {
        // After a pause it is a new edit.
        save_texts(&person, path, &["later", "later on"]).await;
        assert_eq!(versions_kept(&person, path).await, [6, 5, 1], "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_blank_text_is_not_kept(owner: PgPool) {
    let (_server, agent) = world(owner).await;
    let new = json!({ "team": "ENG", "title": "t", "description": " \n" });
    agent.post("/issues", new).await;
    save_texts(&agent, "/issues/ENG-1", &["a", "b"]).await;
    assert_eq!(versions_kept(&agent, "/issues/ENG-1").await, [2]);
}
