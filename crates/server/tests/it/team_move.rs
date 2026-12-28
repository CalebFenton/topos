//! An issue goes to another team, by `team` in a change of it.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::acme::{field, two_teams};
use crate::world::Agent;

async fn to(agent: &Agent, issue: &str, team: &str) -> Value {
    let path = format!("/issues/{issue}");
    agent.patch(&path, json!({ "team": team })).await.unwrap()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_that_moved_is_found_by_every_key_it_had(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["moved", "child"]).await;
    let under = json!({ "parent": "ENG-1" });
    agent.patch("/issues/ENG-2", under).await.unwrap();
    let there = to(&agent, "ENG-1", "ops").await;
    assert_eq!(there["key"], "OPS-1");
    assert_eq!(agent.get("/issues/ENG-1").await, there);
    let core = json!({ "key": "CORE" });
    agent.patch("/teams/ENG", core).await.unwrap();
    assert_eq!(agent.get("/issues/ENG-1").await["key"], "OPS-1");
    assert_eq!(agent.get("/issues/core-2").await["parent"], "OPS-1");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_that_comes_back_has_its_first_key_again(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["moved"]).await;
    to(&agent, "ENG-1", "OPS").await;
    assert_eq!(to(&agent, "OPS-1", "ENG").await["key"], "ENG-1");
    assert_eq!(to(&agent, "ENG-1", "OPS").await["key"], "OPS-1");
    assert_eq!(
        agent.issues(["new"]).await,
        ["ENG-2"],
        "nobody else gets its number"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_finished_issue_stays_finished_when_it_moves(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    // The same name in the other team is a status for work.
    for (team, category) in [("ENG", "completed"), ("OPS", "started")] {
        let status = json!({ "name": "Shipped", "category": category });
        agent.post(&format!("/teams/{team}/statuses"), status).await;
    }
    agent.issues(["moved"]).await;
    let shipped = json!({ "status": "Shipped" });
    let done = agent.patch("/issues/ENG-1", shipped).await.unwrap();
    let there = to(&agent, "ENG-1", "OPS").await;
    assert_eq!(there["status"], "Done");
    assert_eq!(there["completedAt"], done["completedAt"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_move_is_one_change_that_both_teams_see(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["moved"]).await;
    let head = agent.head().await;
    to(&agent, "ENG-1", "OPS").await;
    assert_eq!(agent.count_after(head).await, 1);
    for team in ["ENG", "OPS"] {
        let log = agent
            .get(&format!("/changes?after={head}&team={team}"))
            .await;
        let moved = json!({ "from": "ENG", "to": "OPS" });
        assert_eq!(log["items"][0]["changed"]["team"], moved, "{team}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_move_takes_a_status_of_the_team_where_the_issue_goes(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let later = json!({ "name": "Later", "category": "backlog" });
    agent.post("/teams/OPS/statuses", later).await;
    agent.issues(["moved"]).await;
    let there = json!({ "team": "OPS", "status": "Later" });
    let there = agent.patch("/issues/ENG-1", there).await.unwrap();
    assert_eq!(
        (&there["key"], &there["status"]),
        (&json!("OPS-1"), &json!("Later"))
    );
    let back = json!({ "team": "ENG", "status": "Later" });
    let problem = agent.patch("/issues/ENG-1", back).await.unwrap_err();
    assert_eq!(problem.violations[0].field, "status");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_moves_issues_in_its_order(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one", "two"]).await;
    let both = json!({ "issues": ["ENG-2", "ENG-1"], "set": { "team": "OPS" } });
    let both = agent.patch("/issues/batch", both).await.unwrap();
    assert_eq!(field(&both, "key"), ["OPS-1", "OPS-2"]);
    assert_eq!(field(&both, "title"), ["two", "one"]);
}
