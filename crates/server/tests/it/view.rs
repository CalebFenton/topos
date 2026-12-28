use serde_json::json;
use sqlx::PgPool;
use topos_api::Method;

use crate::world::Server;

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_view_lists_what_its_filter_and_another_one_match(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent
        .issues(["Login fails", "Login is slow", "Search"])
        .await;
    let set = |key: &str, change| {
        let path = format!("/issues/{key}");
        let agent = &agent;
        async move { agent.patch(&path, change).await.unwrap() }
    };
    set("ENG-1", json!({ "priority": "low" })).await;
    set("ENG-2", json!({ "priority": "urgent" })).await;
    let view = agent
        .post(
            "/views",
            json!({ "name": "Entry", "filter": "login or key:ENG-3" }),
        )
        .await;
    assert_eq!(view["sort"], "priority");
    assert_eq!(view["layout"], "list");

    let keys = |path: &'static str| {
        let agent = &agent;
        async move {
            let page = agent.get(path).await;
            let keys = page["items"].as_array().unwrap().iter();
            keys.map(|issue| issue["key"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        keys("/issues?view=entry").await,
        ["ENG-2", "ENG-1", "ENG-3"]
    );
    let sorted = keys("/issues?view=Entry&sort=created").await;
    assert_eq!(sorted, ["ENG-1", "ENG-2", "ENG-3"]);
    // View's `or` must stay grouped when combined with `filter`.
    let both = keys("/issues?view=Entry&filter=-priority:urgent").await;
    assert_eq!(both, ["ENG-1", "ENG-3"]);
    agent.delete("/issues/ENG-1").await.unwrap();
    assert_eq!(keys("/issues?view=entry").await, ["ENG-2", "ENG-3"]);
    let trashed = keys("/issues?view=Entry&filter=trashed:yes").await;
    assert_eq!(trashed, ["ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_view_that_nobody_can_read_is_refused_and_one_that_broke_can_be_mended(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let create = |name: &str, filter: &str| {
        let new = json!({ "name": name, "filter": filter });
        agent.request(Method::Post, "/views", new)
    };
    let problem = create("Bad", "status:Dunno").await.unwrap_err();
    assert_eq!(problem.violations[0].field, "filter");
    create("Queue", "status:\"In Review\"").await.unwrap();
    let taken = create("queue", "").await.unwrap_err();
    assert_eq!(taken.existing.as_deref(), Some("Queue"));

    let renamed = json!({ "name": "Review" });
    let status = "/teams/ENG/statuses/In%20Review";
    agent.patch(status, renamed).await.unwrap();
    let problem = agent
        .request(Method::Get, "/issues?view=Queue", json!(null))
        .await;
    assert_eq!(problem.unwrap_err().violations[0].candidates[0], "Review");
    let view = "/views/Queue";
    agent
        .patch(view, json!({ "name": "Reviews" }))
        .await
        .unwrap();
    let mended = json!({ "filter": "status:Review", "expect": { "name": "Reviews" } });
    agent.patch("/views/Reviews", mended).await.unwrap();
    agent.get("/issues?view=Reviews").await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_favorite_is_one_persons_and_goes_with_what_it_names(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Kept", "The same"]).await;
    let view = agent.post("/views", json!({ "name": "Mine" })).await;
    let put = |path: &'static str| agent.request(Method::Put, path, json!(null));
    let of_view = put("/favorites/views/mine").await.unwrap();
    assert_eq!(of_view, json!({ "object": "view", "id": view["id"] }));
    let project = json!({ "name": "Login rewrite", "teams": ["ENG"] });
    let project = agent.post("/projects", project).await;
    let of_project = put("/favorites/projects/login%20rewrite").await.unwrap();
    assert_eq!(
        of_project,
        json!({ "object": "project", "id": project["id"] })
    );
    let head = agent.head().await;
    let of_issue = put("/favorites/issues/eng-1").await.unwrap();
    put("/favorites/views/mine").await.unwrap();
    let all = agent.get("/favorites").await;
    assert_eq!(all["items"], json!([of_view, of_project, of_issue]));
    let since = agent.get(&format!("/changes?after={head}")).await;
    assert_eq!(since["items"], json!([]), "nobody else hears of it");
    assert_eq!(
        since["head"],
        json!(head + 1),
        "one that is there takes none"
    );

    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ben = caleb.invite(&server, "ben@example.com", "member").await;
    assert_eq!(ben.get("/favorites").await["items"], json!([]));
    let theirs = "/favorites/issues/ENG-1";
    let gone = ben.request(Method::Delete, theirs, json!(null)).await;
    gone.unwrap();
    assert_eq!(agent.get("/favorites").await["items"], all["items"]);

    agent.delete("/views/Mine").await.unwrap();
    agent.delete("/projects/Login%20rewrite").await.unwrap();
    let left = agent.get("/favorites").await;
    assert_eq!(left["items"], json!([of_issue]));
    agent
        .post("/issues/ENG-1/merge", json!({ "into": "ENG-2" }))
        .await;
    let other = agent.get("/issues/ENG-2").await["id"].clone();
    let merged = agent.get("/favorites").await;
    assert_eq!(merged["items"], json!([{ "object": "issue", "id": other }]));
    agent.delete("/favorites/issues/ENG-2").await.unwrap();
    assert_eq!(agent.get("/favorites").await["items"], json!([]));
}
