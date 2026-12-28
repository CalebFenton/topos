use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use sqlx::PgPool;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use topos_api::replica::{Event, Link, Rows, follow};
use topos_api::{Client, Parts, SyncEvent};
use topos_server::store::workspace;

use crate::acme::two_teams;
use crate::random_writes::{are_done, assert_all_happened, write_from_every_side};
use crate::world::{self, Agent, Server};

#[derive(Default)]
struct Copy {
    seq: i64,
    rows: Rows,
    loads: usize,
    losses: usize,
    refused: Option<String>,
}

impl Copy {
    fn take(&mut self, event: Event) {
        match event {
            Event::Loaded { seq, rows, .. } => {
                (self.seq, self.rows) = (seq, *rows);
                self.loads += 1;
            }
            Event::Changed { seq, rows } => {
                assert!(seq >= self.seq, "the stream went back");
                self.seq = seq;
                self.rows.merge(rows);
            }
            Event::Link(Link::Lost) => self.losses += 1,
            Event::Link(Link::Refused(detail)) => self.refused = Some(detail),
            Event::Link(Link::Outdated) => panic!("the server speaks another version"),
            Event::Link(_) | Event::Saved { .. } | Event::Refused { .. } => {}
        }
    }
}

fn keep(url: &str, agent: &Agent) -> Arc<Mutex<Copy>> {
    let copy = Arc::new(Mutex::new(Copy::default()));
    let client = Client::new(url, Some(agent.token.clone()));
    let taking = copy.clone();
    tokio::spawn(follow(client, std::future::pending, move |event| {
        taking.lock().unwrap().take(event);
    }));
    copy
}

async fn until(copy: &Mutex<Copy>, what: impl Fn(&Copy) -> bool) {
    let mut left = world::TRIES;
    while !what(&copy.lock().unwrap()) {
        left -= 1;
        assert!(left > 0, "waited two minutes");
        tokio::time::sleep(world::LOOK).await;
    }
}

/// Proxy to `to` that drops active TCP connections whenever `cut` changes.
async fn wire(to: &str, cut: watch::Receiver<u32>) -> String {
    let to = to.strip_prefix("http://").unwrap().to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut here, _)) = listener.accept().await {
            let (to, mut cut) = (to.clone(), cut.clone());
            cut.mark_unchanged();
            tokio::spawn(async move {
                let mut there = TcpStream::connect(to).await.unwrap();
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut here, &mut there) => {}
                    _ = cut.changed() => {}
                }
            });
        }
    });
    url
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_copy_that_is_cut_off_at_random_ends_with_what_the_server_has(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    let (server, agent) = (Arc::new(server), Arc::new(agent));
    let (cut, cuts) = watch::channel(0);
    let copy = keep(&wire(&server.url, cuts).await, &agent);
    until(&copy, |copy| copy.loads == 1).await;

    let mut writers = write_from_every_side(&server, &agent, 10).await;
    let mut pause = 1;
    while !are_done(&mut writers) {
        pause = pause * 7 % 1201;
        tokio::time::sleep(Duration::from_millis(pause)).await;
        cut.send_modify(|cut| *cut += 1);
    }
    assert_all_happened(&server.owner).await;
    agent
        .patch("/teams/ENG", json!({ "key": "CORE", "name": "Core" }))
        .await
        .unwrap();
    agent.post("/labels", json!({ "name": "gone" })).await;
    agent.delete("/labels/gone").await.unwrap();

    let head = agent.head().await;
    until(&copy, |copy| copy.seq == head).await;
    let fresh = keep(&server.url, &agent);
    until(&fresh, |copy| copy.loads == 1).await;
    let (copy, fresh) = (copy.lock().unwrap(), fresh.lock().unwrap());
    assert!(copy.losses > 0, "it was never cut");
    assert_eq!(copy.loads, 1, "it caught up without a second load");
    assert!(copy.rows.issues.len() > 30);
    let parts = |has: fn(&Parts) -> bool| {
        let with = copy.rows.issues.values().filter(|row| has(&row.parts));
        assert!(with.count() > 2, "the writers made too few of a part");
    };
    parts(|parts| !parts.label_ids.is_empty());
    parts(|parts| !parts.relations.is_empty());
    parts(|parts| !parts.links.is_empty());
    assert!(copy.rows.inbox.len() > 30, "too little was told");
    assert_eq!(copy.rows, fresh.rows);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_copy_holds_one_workspace(owner: PgPool) {
    let server = Server::start(owner).await;
    let acme = server.acme().await;
    acme.issues(["Ours"]).await;
    let other = server.workspace("initech", "peter").await;
    let copy = keep(&server.url, &other);
    until(&copy, |copy| copy.loads == 1).await;
    acme.issues(["Ours too"]).await;
    other
        .post("/teams", json!({ "key": "TPS", "name": "Reports" }))
        .await;
    let head = other.head().await;
    until(&copy, |copy| copy.seq == head).await;
    let copy = copy.lock().unwrap();
    assert_eq!(
        (copy.rows.issues.len(), copy.rows.names.users.len()),
        (0, 1)
    );
    assert_eq!(copy.rows.names.teams.len(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_members_own_rows_reach_every_copy_of_that_member_and_no_other(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Kept at hand", "Stays"]).await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ben = caleb.invite(&server, "ben@example.com", "member").await;
    let ben = ben.token("laptop", "person").await;
    let (one, two) = (keep(&server.url, &agent), keep(&server.url, &agent));
    let theirs = keep(&server.url, &ben);
    for copy in [&one, &two, &theirs] {
        until(copy, |copy| copy.loads == 1).await;
    }
    let favorites = |copy: &Mutex<Copy>| copy.lock().unwrap().rows.favorites.len();
    let reach = async |head: i64| {
        for copy in [&one, &two, &theirs] {
            until(copy, |copy| copy.seq == head).await;
        }
    };

    let put = |path: &'static str| agent.put(path, json!(null));
    put("/favorites/issues/ENG-1").await.unwrap();
    put("/favorites/issues/ENG-2").await.unwrap();
    reach(agent.head().await).await;
    assert_eq!((favorites(&one), favorites(&two)), (2, 2));
    assert_eq!(favorites(&theirs), 0, "a favorite is nobody else's");
    ben.put("/favorites/issues/ENG-2", json!(null))
        .await
        .unwrap();
    agent.delete("/favorites/issues/ENG-1").await.unwrap();
    reach(agent.head().await).await;
    assert_eq!((favorites(&one), favorites(&two)), (1, 1));
    assert_eq!(favorites(&theirs), 1);
    let merge = json!({ "into": "ENG-1" });
    agent.post("/issues/ENG-2/merge", merge).await;
    reach(agent.head().await).await;
    let fresh = keep(&server.url, &agent);
    until(&fresh, |copy| copy.loads == 1).await;
    let (one, fresh) = (one.lock().unwrap(), fresh.lock().unwrap());
    assert_eq!(one.rows, fresh.rows);
    assert_eq!(
        one.rows.favorites[0].id,
        one.rows.issues.keys().next().unwrap().0
    );
    assert_eq!(one.loads, 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_revoked_token_ends_the_stream(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let copy = keep(&server.url, &agent);
    until(&copy, |copy| copy.loads == 1).await;
    let change = agent.patch("/teams/ENG", json!({ "name": "Seen" }));
    change.await.unwrap();
    until(&copy, |copy| copy.seq > 0 && copy.losses == 0).await;
    sqlx::raw_sql("delete from tokens; select pg_notify('topos', id::text) from workspaces")
        .execute(&server.owner)
        .await
        .unwrap();
    until(&copy, |copy| copy.refused.is_some()).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_number_that_leads_nowhere_loads_again(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let head = agent.head().await;
    for (after, far) in [(head + 1, 0), (head, 1_000_000)] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "update workspaces set seq = seq + {far}"
        )))
        .execute(&server.owner)
        .await
        .unwrap();
        let answer = agent.client.open(&SyncEvent::stream(after)).await.unwrap();
        assert_eq!(answer.text().await.unwrap(), "\"reset\"\n");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_copy_loads_again_after_a_restore(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Kept"]).await;
    let copy = keep(&server.url, &agent);
    until(&copy, |copy| copy.loads == 1).await;
    workspace::after_restore(&server.owner).await.unwrap();
    agent.issues(["After it"]).await;
    let head = agent.head().await;
    until(&copy, |copy| copy.seq == head).await;
    let fresh = keep(&server.url, &agent);
    until(&fresh, |copy| copy.loads == 1).await;
    let (copy, fresh) = (copy.lock().unwrap(), fresh.lock().unwrap());
    assert_eq!(copy.loads, 2, "it went on from what was before the restore");
    assert_eq!(copy.rows.issues.len(), 2);
    assert_eq!(copy.rows, fresh.rows);
}
