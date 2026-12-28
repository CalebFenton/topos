//! `rankBefore` and `rankAfter`: the order that people give the issues by hand.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{FieldCode, Problem};

use crate::acme::{keys, two_teams};
use crate::world::{Agent, Server, randomly};

async fn ranked(owner: PgPool, count: usize) -> (Server, Agent, Vec<String>) {
    let (server, agent) = two_teams(owner).await;
    let new: Vec<_> = (0..count)
        .map(|n| json!({ "team": "ENG", "title": n.to_string() }))
        .collect();
    let made = agent.send(crate::batch::create(&json!(new))).await.unwrap();
    let order = made.items.into_iter().map(|issue| issue.key).collect();
    (server, agent, order)
}

async fn place(
    agent: &Agent,
    issues: &[String],
    side: &str,
    beside: Option<&str>,
) -> Result<Value, Problem> {
    let body = json!({ "issues": issues, "set": { side: beside } });
    agent.patch("/issues/batch", body).await
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_is_where_it_was_put(owner: PgPool) {
    let (_server, agent, mut order) = ranked(owner, 12).await;
    let mut random = randomly(11);
    for _ in 0..150 {
        let mut moved: Vec<String> = Vec::new();
        for _ in 0..=random(3) {
            moved.push(order.remove(random(order.len())));
        }
        // Most go to one place, so that the ranks there run out and are dealt again.
        let at = if random(4) > 0 {
            1
        } else {
            random(order.len() + 1)
        };
        let (side, beside) = if random(2) == 0 {
            ("rankAfter", at.checked_sub(1).map(|at| &*order[at]))
        } else {
            ("rankBefore", order.get(at).map(|key| &**key))
        };
        place(&agent, &moved, side, beside).await.unwrap();
        order.splice(at..at, moved);
        assert_eq!(keys(&agent, "sort=rank").await, order);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_place_that_an_issue_has_already_is_no_change(owner: PgPool) {
    let (_server, agent, order) = ranked(owner, 3).await;
    let head = agent.head().await;
    place(&agent, &order[1..2], "rankAfter", Some(&order[0]))
        .await
        .unwrap();
    place(&agent, &order[..2], "rankAfter", None).await.unwrap();
    assert_eq!(agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_is_not_put_beside_itself(owner: PgPool) {
    let (_server, agent, order) = ranked(owner, 3).await;
    let itself = place(&agent, &order[..2], "rankBefore", Some(&order[1])).await;
    assert_eq!(itself.unwrap_err().violations[0].field, "set.rankBefore");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_is_not_put_beside_nothing(owner: PgPool) {
    let (_server, agent, order) = ranked(owner, 3).await;
    for side in ["rankAfter", "rankBefore"] {
        let nowhere = place(&agent, &order[1..], side, Some("NOPE-999")).await;
        let nowhere = nowhere.unwrap_err();
        assert_eq!(nowhere.violations[0].field, format!("set.{side}"));
        assert_eq!(nowhere.violations[0].code, FieldCode::UnknownReference);
    }
    assert_eq!(keys(&agent, "sort=rank").await, order);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_goes_before_or_after_and_not_both(owner: PgPool) {
    let (_server, agent, _) = ranked(owner, 1).await;
    let both = json!({ "rankBefore": null, "rankAfter": null });
    let both = agent.patch("/issues/ENG-1", both).await.unwrap_err();
    assert_eq!(both.violations[0].field, "rankBefore");
}
