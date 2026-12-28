use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Call, FieldCode, Issues, Method, Problem, ProblemType};

use crate::random_writes::some_key;
use crate::world::{Agent, Server};

pub async fn write_one(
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

pub async fn world(owner: PgPool) -> (Server, Agent) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let ops = json!({ "key": "OPS", "name": "Ops" });
    agent.post("/teams", ops).await;
    (server, agent)
}

fn field(items: &Value, name: &str) -> Vec<String> {
    let items = items["items"].as_array().unwrap().iter();
    let texts = items.map(|item| item[name].as_str().unwrap_or_default().to_owned());
    texts.collect()
}

async fn keys(agent: &Agent, query: &str) -> Vec<String> {
    field(&agent.get(&format!("/issues?{query}")).await, "key")
}

fn batch(issues: &Value) -> Call<Issues> {
    let mut call = Call::new(Method::Post, ["issues", "batch"]);
    call.body = Some(json!({ "issues": issues }));
    call
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_is_created_whole_and_once(owner: PgPool) {
    let (_server, agent) = world(owner).await;
    agent.post("/labels", json!({ "name": "bug" })).await;
    let known = json!({ "team": "OPS", "title": "known" });
    agent.post("/issues", known).await;
    let before = agent.head().await;
    let entries: Vec<_> = (0..50)
        .map(|n| match n {
            0 => json!({ "team": "ENG", "title": "0", "parent": "ref:last" }),
            49 => json!({ "ref": "last", "team": "ENG", "title": "49", "estimate": 5,
                          "labels": ["bug"], "blockedBy": ["ref:one", "OPS-1"] }),
            1 => json!({ "ref": "one", "team": "ENG", "title": "1", "blocks": ["ref:last"] }),
            n if n % 2 == 0 => json!({ "team": "OPS", "title": n.to_string() }),
            n => json!({ "team": "ENG", "title": n.to_string(), "parent": "ref:last" }),
        })
        .collect();
    let call = batch(&json!(entries)).key("once");
    let first = agent.client.answer(&call).await.unwrap();
    let again = agent.client.answer(&call).await.unwrap();
    assert!(again.replayed && !first.replayed);
    assert_eq!(first.value, again.value);
    // 50 created issues + 1 update to OPS-1 for the new relation.
    assert_eq!(agent.head().await, before + 51);

    let titles: Vec<_> = (0..50).map(|n| n.to_string()).collect();
    assert_eq!(field(&first.value, "title"), titles);
    let made = field(&first.value, "key");
    assert_eq!(
        (&*made[0], &*made[1], &*made[2]),
        ("ENG-1", "ENG-2", "OPS-2")
    );
    assert_eq!(first.value["items"][0]["parent"], json!(made[49]));
    assert!(first.value["items"][0].get("description").is_none());
    let last = agent.get(&format!("/issues/{}", made[49])).await;
    assert_eq!(last["subIssues"]["total"], 24);
    assert_eq!(last["labels"], json!(["bug"]));
    assert_eq!(last["blockedBy"], json!(["OPS-1", "ENG-2"]));
    assert_eq!(keys(&agent, "sort=rank&limit=200").await[1..], made);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_with_a_fault_changes_nothing_and_names_it(owner: PgPool) {
    let (_server, agent) = world(owner).await;
    let [one, two] = agent.issues(["one", "two"]).await;
    let before = agent.head().await;
    let refuse = async |issues: Value| {
        let problem = agent.send(batch(&issues)).await.unwrap_err();
        let errors = problem.violations.iter();
        errors.map(|e| e.field.clone()).collect::<Vec<_>>()
    };
    let new = |more: Value| {
        let mut new = json!({ "team": "ENG", "title": "x" });
        let more = more.as_object().unwrap().clone();
        new.as_object_mut().unwrap().extend(more);
        new
    };
    let bad = json!([
        new(json!({ "status": "Dnoe" })),
        new(json!({})),
        new(json!({ "parent": "ENG-99", "assignee": "nobody" })),
        new(json!({ "parent": "ref:gone" })),
    ]);
    let expected = [
        "issues[0].status",
        "issues[2].assignee",
        "issues[2].parent",
        "issues[3].parent",
    ];
    let mut found = refuse(bad).await;
    found.sort();
    assert_eq!(found, expected);
    let twice = json!([new(json!({ "ref": "a" })), new(json!({ "ref": "a" }))]);
    assert_eq!(refuse(twice).await, ["issues[1].ref"]);
    let looped = json!([
        new(json!({ "ref": "a", "parent": "ref:c" })),
        new(json!({ "ref": "b", "parent": "ref:a" })),
        new(json!({ "ref": "c", "parent": "ref:b" })),
        new(json!({ "parent": "ref:a" })),
    ]);
    let parents = ["issues[0].parent", "issues[1].parent", "issues[2].parent"];
    assert_eq!(refuse(looped).await, parents);
    assert_eq!(
        refuse(json!([new(json!({ "colour": 1 }))])).await,
        ["issues[0].colour"]
    );
    assert_eq!(
        refuse(json!([new(json!({ "title": " " }))])).await,
        ["issues[0].title"]
    );
    assert_eq!(refuse(json!([])).await, ["issues"]);
    let many: Vec<_> = (0..51).map(|_| new(json!({}))).collect();
    assert_eq!(refuse(json!(many)).await, ["issues"]);
    let alone = agent.request(Method::Post, "/issues", new(json!({ "ref": "a" })));
    assert_eq!(alone.await.unwrap_err().violations[0].field, "ref");

    let change = |issues: Value, set: Value| {
        agent.patch("/issues/batch", json!({ "issues": issues, "set": set }))
    };
    let done = json!({ "status": "Done" });
    let gone = change(json!([one, "ENG-9"]), done.clone())
        .await
        .unwrap_err();
    assert_eq!(gone.violations[0].field, "issues[1]");
    let twice = change(json!([one, two, "eng-1"]), done).await.unwrap_err();
    assert_eq!(twice.violations[0].field, "issues[2]");
    let wrong = change(json!([one]), json!({ "status": "Dnoe" }))
        .await
        .unwrap_err();
    assert_eq!(wrong.violations[0].field, "set.status");
    let under = change(json!([one, two]), json!({ "parent": two }))
        .await
        .unwrap_err();
    assert_eq!(under.r#type, ProblemType::Cycle);
    let held = json!({ "assignee": "me", "expect": { "title": "one" } });
    let held = change(json!([one, two]), held).await.unwrap_err();
    assert_eq!(held.issue.as_ref(), Some(&two));
    assert_eq!(agent.head().await, before);

    let all = change(
        json!([two, one]),
        json!({ "status": "done", "estimate": 3 }),
    )
    .await
    .unwrap();
    assert_eq!(field(&all, "key"), [two, one]);
    assert_eq!(field(&all, "status"), ["Done", "Done"]);
    assert_eq!(agent.head().await, before + 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_trash_takes_one_issue_and_gives_it_back(owner: PgPool) {
    let (_server, agent) = world(owner).await;
    let [top, middle, low] = agent.issues(["top", "middle", "low"]).await;
    let path = |key: &str| format!("/issues/{key}");
    let under = |parent: &str| json!({ "parent": parent });
    agent.patch(&path(&middle), under(&top)).await.unwrap();
    agent.patch(&path(&low), under(&middle)).await.unwrap();
    let before = agent.get(&path(&middle)).await;

    let answer = agent.delete(&path(&middle)).await.unwrap();
    assert_eq!(answer, Value::Null);
    let trashed = agent.get(&path(&middle)).await;
    assert!(trashed["trashedAt"].is_string());
    let head = agent.head().await;
    agent.delete(&path(&middle)).await.unwrap();
    assert_eq!(agent.get(&path(&middle)).await, trashed);
    assert_eq!(agent.head().await, head);
    assert_eq!(keys(&agent, "sort=created").await, [&*top, &*low]);
    assert_eq!(
        keys(&agent, "filter=parent:none&sort=created").await,
        [&*top, &*low]
    );
    assert_eq!(keys(&agent, "filter=trashed:yes").await, [&*middle]);
    assert_eq!(agent.get(&path(&top)).await["subIssues"]["total"], 0);

    let in_trash = async |key: &str, body: Value| {
        let problem = agent.patch(&path(key), body).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::InTrash);
        assert_eq!(problem.existing.as_deref(), Some(&*middle));
    };
    in_trash(&middle, json!({ "title": "changed" })).await;
    in_trash(&top, under(&middle)).await;
    in_trash(&top, json!({ "rankAfter": middle })).await;
    let problem = agent.patch(&path(&top), under(&low)).await.unwrap_err();
    assert_eq!(problem.r#type, ProblemType::Cycle);
    agent
        .post(
            "/teams/ENG/statuses",
            json!({ "name": "Odd", "category": "started" }),
        )
        .await;
    let [odd] = agent.issues(["odd"]).await;
    agent
        .patch(&path(&odd), json!({ "status": "Odd" }))
        .await
        .unwrap();
    agent.delete(&path(&odd)).await.unwrap();
    let problem = agent.delete("/teams/ENG/statuses/Odd").await.unwrap_err();
    assert_eq!((problem.count, problem.trashed_count), (Some(0), Some(1)));
    agent
        .delete("/teams/ENG/statuses/Odd?moveTo=Todo")
        .await
        .unwrap();

    let restore = format!("{}/restore", path(&middle));
    let mut restored = agent.post(&restore, Value::Null).await;
    restored["updatedAt"] = before["updatedAt"].clone();
    assert_eq!(restored, before);
    assert_eq!(agent.get(&path(&top)).await["subIssues"]["total"], 1);
    let log = agent
        .get(&format!("/changes?after=0&issue={middle}&limit=200"))
        .await;
    assert_eq!(field(&log, "op"), ["create", "update", "trash", "restore"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn after_thirty_days_an_issue_is_erased(owner: PgPool) {
    let (server, agent) = world(owner).await;
    let secret = json!({ "team": "ENG", "title": "hunter2", "description": "hunter2 again" });
    agent.post("/issues", secret).await;
    let [under, fresh] = agent.issues(["under", "fresh"]).await;
    let text = json!({ "description": "third hunter2", "descriptionVersion": 1 });
    agent.patch("/issues/ENG-1", text).await.unwrap();
    agent
        .patch(&format!("/issues/{under}"), json!({ "parent": "ENG-1" }))
        .await
        .unwrap();
    // Exceeds one prune batch size.
    let children: Vec<_> = (0..250)
        .map(|n| json!({ "team": "OPS", "title": n.to_string(), "parent": "ENG-1" }))
        .collect();
    for some in children.chunks(50) {
        agent.send(batch(&json!(some))).await.unwrap();
    }
    for key in ["ENG-1", &fresh] {
        agent.delete(&format!("/issues/{key}")).await.unwrap();
    }
    // Bypass triggers to backdate `trashedAt` directly.
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = now() - interval '30 days 1 minute'
           where number = 1 and trashed_at is not null;
         update issues set trashed_at = now() - interval '29 days'
           where number = 3 and trashed_at is not null;
         commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    let head = agent.head().await;
    server.store.prune().await.unwrap();

    let gone = agent
        .request(Method::Get, "/issues/ENG-1", Value::Null)
        .await;
    assert_eq!(gone.unwrap_err().status, 404);
    assert_eq!(keys(&agent, "filter=trashed:yes").await, [&*fresh]);
    assert_eq!(
        agent.get(&format!("/issues/{under}")).await["parent"],
        Value::Null
    );
    // 251 parent-cleared children + 1 issue delete.
    assert_eq!(agent.head().await, head + 252);
    let log = agent.get(&format!("/changes?after={}", head + 251)).await;
    let end = &log["items"][0];
    assert_eq!(
        (&end["op"], &end["handle"]),
        (&json!("delete"), &json!("ENG-1"))
    );
    assert_eq!(
        end["actor"],
        json!({ "user": null, "agent": false, "client": "topos" })
    );
    let kept: Vec<String> = sqlx::query_scalar(
        "select changed::text from changes union all select description from description_versions
         union all select title from issues",
    )
    .fetch_all(&server.owner)
    .await
    .unwrap();
    assert!(!kept.iter().any(|text| text.contains("hunter2")));
    assert_eq!(agent.issues(["next"]).await, ["ENG-4"]);
    server.store.prune().await.unwrap();
    assert_eq!(agent.head().await, head + 253);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_move_keeps_every_key_and_no_finished_issue_reopens(owner: PgPool) {
    let (_server, agent) = world(owner).await;
    for (name, category) in [("Shipped", "completed"), ("Later", "backlog")] {
        let status = json!({ "name": name, "category": category });
        agent.post("/teams/ENG/statuses", status).await;
    }
    let shipped = json!({ "name": "Shipped", "category": "started" });
    agent.post("/teams/OPS/statuses", shipped).await;
    let [moved, child] = agent.issues(["moved", "child"]).await;
    agent
        .patch(&format!("/issues/{child}"), json!({ "parent": moved }))
        .await
        .unwrap();
    let path = format!("/issues/{moved}");
    let done = agent
        .patch(&path, json!({ "status": "Shipped" }))
        .await
        .unwrap();
    let head = agent.head().await;

    let to = |team: &str| json!({ "team": team });
    let there = agent.patch(&path, to("ops")).await.unwrap();
    assert_eq!(
        (&there["key"], &there["status"]),
        (&json!("OPS-1"), &json!("Done"))
    );
    assert_eq!(there["completedAt"], done["completedAt"]);
    assert_eq!(agent.head().await, head + 1);
    assert_eq!(agent.get(&path).await, there);
    agent
        .patch("/teams/ENG", json!({ "key": "CORE" }))
        .await
        .unwrap();
    assert_eq!(agent.get(&path).await["key"], "OPS-1");
    assert_eq!(agent.get("/issues/core-2").await["parent"], "OPS-1");
    for team in ["CORE", "OPS"] {
        let log = agent
            .get(&format!("/changes?after={head}&team={team}"))
            .await;
        assert_eq!(
            log["items"][0]["changed"]["team"],
            json!({ "from": "ENG", "to": "OPS" })
        );
    }
    let back = json!({ "team": "CORE", "status": "Later" });
    let back = agent.patch(&path, back).await.unwrap();
    assert_eq!(
        (&back["key"], &back["status"]),
        (&json!("CORE-1"), &json!("Later"))
    );
    let twice = json!({ "team": "OPS", "status": "Later" });
    let problem = agent.patch(&path, twice).await.unwrap_err();
    assert_eq!(problem.violations[0].field, "status");
    let both = json!({ "issues": [moved, "CORE-2"], "set": to("OPS") });
    let both = agent.patch("/issues/batch", both).await.unwrap();
    assert_eq!(field(&both, "key"), ["OPS-1", "OPS-2"]);
    let new = json!({ "team": "CORE", "title": "new" });
    assert_eq!(agent.post("/issues", new).await["key"], "CORE-3");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_replaced_text_is_kept_and_an_edit_names_its_place(owner: PgPool) {
    let (server, agent) = world(owner).await;
    let new = json!({ "team": "ENG", "title": "t", "description": "one two two" });
    agent.post("/issues", new).await;
    let edit = |body: Value| agent.patch("/issues/ENG-1", body);
    let edits = |edits: &[(&str, &str)]| {
        let edits = edits
            .iter()
            .map(|(old, new)| json!({ "old": old, "new": new }));
        json!({ "descriptionEdits": edits.collect::<Vec<_>>() })
    };

    let second = edit(edits(&[("one", "1"), ("1 two", "1, 2,")]))
        .await
        .unwrap();
    assert_eq!(second["description"], "1, 2, two");
    assert_eq!(second["descriptionVersion"], 2);
    let other = Agent {
        client: agent.client.clone(),
        token: agent.token.clone(),
    };
    for (bad, entry, count) in [
        (edits(&[("2", "3"), ("gone", "x")]), 1, 0),
        (edits(&[(",", ";")]), 0, 2),
    ] {
        let problem = other.patch("/issues/ENG-1", bad).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::EditMismatch);
        assert_eq!((problem.entry, problem.count), (Some(entry), Some(count)));
    }
    let mut stale = edits(&[("two", "2")]);
    stale["descriptionVersion"] = json!(1);
    assert_eq!(
        edit(stale).await.unwrap_err().r#type,
        ProblemType::DescriptionChanged
    );
    let mut both = edits(&[("two", "2")]);
    both["description"] = json!("whole");
    assert_eq!(
        edit(both).await.unwrap_err().violations[0].field,
        "descriptionEdits"
    );
    let long = "x".repeat(99_999);
    let problem = edit(edits(&[("two", &long)])).await.unwrap_err();
    assert_eq!(json!(problem.violations[0].code), "too_long");
    assert_eq!(edit(edits(&[("two", "two")])).await.unwrap(), second);
    let cleared = edit(edits(&[("1, 2, two", "")])).await.unwrap();
    assert_eq!(
        (&cleared["description"], &cleared["descriptionVersion"]),
        (&Value::Null, &json!(3))
    );
    edit(json!({ "description": "again" })).await.unwrap();

    let path = "/issues/ENG-1/description-versions";
    let list = agent.get(path).await;
    let versions = list["items"].as_array().unwrap();
    let numbers: Vec<_> = versions
        .iter()
        .map(|v| v["version"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, [2, 1]);
    assert!(versions[0].get("description").is_none());
    assert_eq!(versions[0]["at"], second["updatedAt"]);
    assert_eq!(versions[0]["actor"]["user"], "caleb");
    assert_eq!(
        agent.get(&format!("{path}/1")).await["description"],
        "one two two"
    );
    let gone = agent
        .request(Method::Get, &format!("{path}/4"), Value::Null)
        .await;
    assert_eq!(gone.unwrap_err().candidates, ["2", "1"]);
    drop(server);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_is_where_it_was_put(owner: PgPool) {
    let (_server, agent) = world(owner).await;
    let mut order = keys_of(&agent, 12).await;
    let place = |issues: Vec<String>, field: &str, beside: Option<String>| {
        let mut set = json!({});
        set[field] = json!(beside);
        agent.patch("/issues/batch", json!({ "issues": issues, "set": set }))
    };
    let mut state = 11_usize;
    let mut random = |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % below
    };
    for _ in 0..150 {
        let mut moved: Vec<String> = Vec::new();
        for _ in 0..=random(3) {
            moved.push(order.remove(random(order.len())));
        }
        let at = random(order.len() + 1);
        // Bias toward index 1 to trigger rank rebalancing.
        let at = if random(4) > 0 { 1 } else { at };
        if random(2) == 0 {
            let after = at.checked_sub(1).map(|at| order[at].clone());
            place(moved.clone(), "rankAfter", after).await.unwrap();
        } else {
            place(moved.clone(), "rankBefore", order.get(at).cloned())
                .await
                .unwrap();
        }
        order.splice(at..at, moved);
        assert_eq!(keys(&agent, "sort=rank").await, order);
    }
    let head = agent.head().await;
    let (first, second) = (order[0].clone(), order[1].clone());
    place(vec![second.clone()], "rankAfter", Some(first.clone()))
        .await
        .unwrap();
    place(vec![first.clone(), second.clone()], "rankAfter", None)
        .await
        .unwrap();
    assert_eq!(agent.head().await, head);
    let itself = place(vec![first, second.clone()], "rankBefore", Some(second));
    assert_eq!(
        itself.await.unwrap_err().violations[0].field,
        "set.rankBefore"
    );
    for field in ["rankAfter", "rankBefore"] {
        let nowhere = place(order[3..5].to_vec(), field, Some("NOPE-999".to_owned()));
        let nowhere = nowhere.await.unwrap_err();
        assert_eq!(nowhere.violations[0].field, format!("set.{field}"));
        assert_eq!(nowhere.violations[0].code, FieldCode::UnknownReference);
    }
    assert_eq!(agent.head().await, head);
    assert_eq!(keys(&agent, "sort=rank").await, order);
    let both = json!({ "rankBefore": null, "rankAfter": null });
    let both = agent.patch("/issues/ENG-1", both).await.unwrap_err();
    assert_eq!(both.violations[0].field, "rankBefore");
}

async fn keys_of(agent: &Agent, count: usize) -> Vec<String> {
    let new: Vec<_> = (0..count)
        .map(|n| json!({ "team": "ENG", "title": n.to_string() }))
        .collect();
    let made = agent.send(batch(&json!(new))).await.unwrap();
    made.items.into_iter().map(|issue| issue.key).collect()
}

/// Puts everything in the trash there a month earlier.
pub async fn a_month_later(owner: &PgPool) {
    // Bypass triggers to backdate `trashedAt` directly.
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = trashed_at - interval '31 days';
         update comments set trashed_at = trashed_at - interval '31 days';
         update files set trashed_at = trashed_at - interval '31 days';
         commit",
    )
    .execute(owner)
    .await
    .unwrap();
}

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

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_keeps_every_text_of_the_issue_that_goes(owner: PgPool) {
    let (server, agent) = world(owner).await;
    let [stays, goes, last] = agent.issues(["stays", "goes", "last"]).await;
    let file = agent.upload("early.log", b"hunter2").await.unwrap();
    let first = format!("hunter2 one {}", file.markdown);
    for (version, text) in [(1, &*first), (2, "hunter2 two"), (3, "hunter2 three")] {
        let text = json!({ "description": text, "descriptionVersion": version });
        agent.patch(&format!("/issues/{goes}"), text).await.unwrap();
    }
    let own = json!({ "description": "own", "descriptionVersion": 1 });
    agent.patch(&format!("/issues/{stays}"), own).await.unwrap();
    let own = json!({ "description": "own again", "descriptionVersion": 2 });
    agent.patch(&format!("/issues/{stays}"), own).await.unwrap();
    let before = agent
        .get(&format!("/issues/{goes}/description-versions"))
        .await;

    // A second merge takes along what the first one brought.
    for (from, into) in [(&goes, &stays), (&stays, &last)] {
        let path = format!("/issues/{from}/merge");
        agent.post(&path, json!({ "into": into })).await;
    }
    let versions = async |path: String| {
        let page = agent.get(&path).await;
        let versions = page["items"].as_array().unwrap().iter();
        let of = |version: &Value| {
            let from = version["fromIssue"].as_str().unwrap_or("-").to_owned();
            (from, version["version"].as_i64().unwrap())
        };
        versions.map(of).collect::<Vec<_>>()
    };
    let all = versions(format!("/issues/{last}/description-versions")).await;
    let of = |key: &str, version| (key.to_owned(), version);
    let expected = [
        of(&stays, 3),
        of(&stays, 2),
        of(&goes, 4),
        of(&goes, 3),
        of(&goes, 2),
    ];
    assert_eq!(all, expected);
    let read = async |key: &str, version: i32| {
        let path = format!("/issues/{key}/description-versions/{version}");
        agent.request(Method::Get, &path, Value::Null).await
    };
    let two = read(&goes.to_lowercase(), 3).await.unwrap();
    assert_eq!(two["description"], "hunter2 two");
    assert_eq!(two["at"], before["items"][0]["at"]);
    assert_eq!(
        read(&goes, 4).await.unwrap()["description"],
        "hunter2 three"
    );
    assert_eq!(read(&stays, 2).await.unwrap()["description"], "own");
    assert_eq!(
        read(&last, 3).await.unwrap_err().status,
        404,
        "it had one text"
    );
    assert_eq!(
        server.files.all().len(),
        1,
        "an earlier text names the file"
    );

    let put_back = json!({ "description": two["description"] });
    let put_back = agent.patch(&format!("/issues/{last}"), put_back).await;
    assert_eq!(put_back.unwrap()["description"], "hunter2 two");

    agent.delete(&format!("/issues/{last}")).await.unwrap();
    a_month_later(&server.owner).await;
    server.store.prune().await.unwrap();
    let left: Vec<String> = sqlx::query_scalar(
        "select description from description_versions union all select changed::text from changes
         union all select name from files",
    )
    .fetch_all(&server.owner)
    .await
    .unwrap();
    let has = |text: &str| left.iter().any(|left| left.contains(text));
    assert!(
        !has("hunter2") && !has("own") && !has("early.log"),
        "{left:?}"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn after_thirty_days_a_deleted_comment_and_file_are_erased(owner: PgPool) {
    let (server, agent) = world(owner).await;
    let [issue] = agent.issues(["one"]).await;
    let comments = format!("/issues/{issue}/comments");
    let file = agent.upload("shot.log", b"hunter2").await.unwrap();
    let named = json!({ "body": format!("See {}", file.markdown) });
    agent.post(&comments, named).await;
    let secret = agent.post(&comments, json!({ "body": "hunter2" })).await;
    let comment = format!("/comments/{}", secret["id"].as_str().unwrap());
    agent
        .patch(&comment, json!({ "body": "hunter2, edited" }))
        .await
        .unwrap();
    agent.delete(&comment).await.unwrap();
    agent.delete(&format!("/files/{}", file.id)).await.unwrap();
    server.store.prune().await.unwrap();
    assert_eq!(agent.get(&comment).await["body"], "hunter2, edited");

    a_month_later(&server.owner).await;
    let (head, updated) = (agent.head().await, agent.updated(&issue).await);
    server.store.prune().await.unwrap();
    assert_eq!(agent.updated(&issue).await, updated, "it is no news");
    for path in [&comment, &format!("{comment}/versions")] {
        let gone = agent.request(Method::Get, path, Value::Null).await;
        assert_eq!(gone.unwrap_err().status, 404);
    }
    let restore = format!("/files/{}/restore", file.id);
    let gone = agent.request(Method::Post, &restore, Value::Null).await;
    assert_eq!(gone.unwrap_err().status, 404);
    let log = agent.changes_after(head).await;
    assert_eq!(field(&log, "op"), ["delete", "delete"]);
    assert_eq!(field(&log, "object"), ["comment", "file"]);
    let actor = json!({ "user": null, "agent": false, "client": "topos" });
    assert_eq!(log["items"][0]["actor"], actor);
    let left: Vec<String> = sqlx::query_scalar(
        "select body from comments union all select body from comment_versions
         union all select changed::text from changes",
    )
    .fetch_all(&server.owner)
    .await
    .unwrap();
    assert!(
        !left.iter().any(|text| text.contains("hunter2")),
        "{left:?}"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn each_key_of_a_merged_issue_reads_the_texts_of_that_issue(owner: PgPool) {
    let (_server, agent) = world(owner).await;
    for (team, title) in [("ENG", "stays"), ("OPS", "goes")] {
        let new = json!({ "team": team, "title": title, "description": format!("{title} one") });
        agent.post("/issues", new).await;
        let text = json!({ "description": format!("{title} two"), "descriptionVersion": 1 });
        let path = format!("/issues/{team}-1");
        agent.patch(&path, text).await.unwrap();
    }
    let moved = agent.patch("/issues/OPS-1", json!({ "team": "ENG" })).await;
    assert_eq!(moved.unwrap()["key"], "ENG-2");
    let [empty] = agent.issues(["empty"]).await;
    for key in ["ENG-2", &empty] {
        let path = format!("/issues/{key}/merge");
        agent.post(&path, json!({ "into": "ENG-1" })).await;
    }
    let renamed = agent.patch("/teams/ENG", json!({ "key": "CORE" })).await;
    renamed.unwrap();

    let read = async |key: &str| {
        let path = format!("/issues/{key}/description-versions/1");
        let version = agent.request(Method::Get, &path, Value::Null).await?;
        Ok::<_, Problem>((version["description"].clone(), version["fromIssue"].clone()))
    };
    for key in ["CORE-2", "core-2", "ENG-2", "OPS-1"] {
        let expected = (json!("goes one"), json!("CORE-2"));
        assert_eq!(read(key).await.unwrap(), expected, "{key}");
    }
    for key in ["CORE-1", "ENG-1"] {
        let expected = (json!("stays one"), Value::Null);
        assert_eq!(read(key).await.unwrap(), expected, "{key}");
    }
    for key in ["CORE-3", "ENG-3"] {
        assert_eq!(read(key).await.unwrap_err().status, 404, "{key}");
    }

    // The issue that stays had no number in OPS, only the one that went.
    let moved = agent
        .patch("/issues/CORE-1", json!({ "team": "OPS" }))
        .await;
    assert_eq!(moved.unwrap()["key"], "OPS-2");
    assert_eq!(read("OPS-1").await.unwrap().0, "goes one");
    assert_eq!(read("OPS-2").await.unwrap().0, "stays one");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_trash_empties_in_writes_of_at_most_200_rows(owner: PgPool) {
    let (server, agent) = world(owner).await;
    agent.issues(["one"]).await;
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         insert into comments (workspace_id, id, issue_id, body, created_by_is_agent,
                               created_by_client, created_at, updated_at, trashed_at)
           select workspace_id, uuidv7(), id, 'x', true, 'test', now(), now(), now()
           from issues, generate_series(1, 250);
         insert into files (workspace_id, id, name, content_type, size, created_by_is_agent,
                            created_by_client, created_at, trashed_at)
           select id, uuidv7(), 'x', 'text/plain', 1, true, 'test', now(), now()
           from workspaces, generate_series(1, 250);
         commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    a_month_later(&server.owner).await;
    server.store.prune().await.unwrap();
    let writes: Vec<i64> = sqlx::query_scalar(
        "select count(*) from changes where op = 'delete' group by txid order by txid",
    )
    .fetch_all(&server.owner)
    .await
    .unwrap();
    assert_eq!(writes, [200, 50, 200, 50]);
    let left: i64 =
        sqlx::query_scalar("select (select count(*) from comments) + (select count(*) from files)")
            .fetch_one(&server.owner)
            .await
            .unwrap();
    assert_eq!(left, 0);
}
