//! GitHub webhook fixtures derived from github.com/octokit/webhooks.

use std::sync::atomic::{AtomicI64, Ordering};

use hmac::{Hmac, KeyInit as _, Mac as _};
use reqwest::Response;
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgPool;

use crate::parts::link_to;
use crate::random_writes::some_key;
use crate::world::{Agent, Browser, Server, randomly};

#[derive(Clone)]
pub struct GitHub {
    http: reqwest::Client,
    pub url: String,
    pub secret: String,
}

pub fn signature(secret: &str, body: &[u8]) -> String {
    let mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    let bytes = mac.chain_update(body).finalize().into_bytes();
    let hex = |text: String, byte: &u8| text + &format!("{byte:02x}");
    bytes.iter().fold("sha256=".to_owned(), hex)
}

impl GitHub {
    pub async fn connect(server: &Server, admin: &Browser) -> Self {
        let made = admin
            .request(topos_api::Method::Put, "/integrations/github", Value::Null)
            .await
            .unwrap();
        // Rewrite the test server's placeholder public URL to the local bind address.
        let path = made["url"].as_str().unwrap();
        let path = path.strip_prefix("https://topos.test").unwrap();
        Self {
            http: reqwest::Client::new(),
            url: format!("{}{path}", server.url),
            secret: made["secret"].as_str().unwrap().to_owned(),
        }
    }

    pub async fn send(&self, event: &str, body: Vec<u8>) -> Response {
        let sent = self
            .http
            .post(&self.url)
            .header("content-type", "application/json")
            .header("user-agent", "GitHub-Hookshot/044aadd")
            .header("x-github-event", event)
            .header("x-github-delivery", uuid::Uuid::now_v7().to_string())
            .header("x-hub-signature-256", signature(&self.secret, &body))
            .body(body);
        sent.send().await.unwrap()
    }

    pub async fn tell(&self, pull: &Pull) -> Vec<String> {
        self.tell_again(&pull.event()).await
    }

    pub async fn tell_again(&self, event: &Value) -> Vec<String> {
        let answer = self.send("pull_request", event.to_string().into()).await;
        let status = answer.status();
        let body: Value = answer.json().await.unwrap();
        assert_eq!(status, 200, "{body}");
        serde_json::from_value(body["issues"].clone()).unwrap()
    }
}

#[derive(Clone)]
pub struct Pull {
    number: i64,
    pub title: String,
    pub branch: String,
    pub state: &'static str,
    pub repo: &'static str,
}

impl Pull {
    pub fn new(number: i64, title: &str, branch: &str) -> Self {
        Self {
            number,
            title: title.to_owned(),
            branch: branch.to_owned(),
            state: "open",
            repo: "Codertocat/Hello-World",
        }
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{}/pull/{}", self.repo, self.number)
    }

    pub fn event(&self) -> Value {
        static SECONDS: AtomicI64 = AtomicI64::new(1_798_000_000);
        self.event_at(SECONDS.fetch_add(1, Ordering::Relaxed))
    }

    pub fn event_at(&self, second: i64) -> Value {
        let now = jiff::Timestamp::from_second(second).unwrap();
        let mut event: Value =
            serde_json::from_str(include_str!("github-pull-request.json")).unwrap();
        event["number"] = json!(self.number);
        let pull = &mut event["pull_request"];
        pull["html_url"] = json!(self.url());
        pull["number"] = json!(self.number);
        pull["id"] = json!(self.number + 1000);
        pull["base"]["repo"]["full_name"] = json!(self.repo);
        pull["title"] = json!(self.title);
        pull["head"]["ref"] = json!(self.branch);
        pull["updated_at"] = json!(now);
        let over = matches!(self.state, "merged" | "closed");
        pull["state"] = json!(if over { "closed" } else { "open" });
        pull["draft"] = json!(self.state == "draft");
        pull["merged"] = json!(self.state == "merged");
        pull["merged_at"] = json!((self.state == "merged").then_some(now));
        event
    }

    pub fn is(&mut self, state: &'static str) -> &Self {
        self.state = state;
        self
    }
}

pub async fn tell_at_random(github: &GitHub, seed: u64, count: u32) {
    let mut random = randomly(seed);
    for number in 0..count {
        let title = format!("{} and {}", some_key(&mut random), some_key(&mut random));
        let branch = format!("caleb/{}-{number}", some_key(&mut random));
        let pull = i64::try_from(random(4)).unwrap();
        let mut pull = Pull::new(pull, &title, &branch);
        github
            .tell(pull.is(["draft", "open", "merged", "closed"][random(4)]))
            .await;
    }
}

async fn acme(server: &Server) -> (Agent, GitHub) {
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let github = GitHub::connect(server, &caleb).await;
    (agent, github)
}

async fn status(agent: &Agent, issue: &str) -> String {
    let issue = agent.get(&format!("/issues/{issue}")).await;
    issue["status"].as_str().unwrap().to_owned()
}

async fn links(agent: &Agent, issue: &str) -> Vec<(Value, Value)> {
    let links = agent.get(&format!("/issues/{issue}/links")).await;
    let links = links["items"].as_array().unwrap().iter();
    links
        .map(|link| (link["pullRequest"].clone(), link["title"].clone()))
        .collect()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_pull_request_moves_its_issue_from_draft_to_done(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let [issue] = agent.issues(["Login"]).await;
    let head = agent.head().await;

    let mut pull = Pull::new(7, "Keep the token", "caleb/eng-1-keep-the-token");
    assert_eq!(github.tell(pull.is("draft")).await, [issue.as_str()]);
    assert_eq!(status(&agent, &issue).await, "In Progress");
    github.tell(pull.is("open")).await;
    assert_eq!(status(&agent, &issue).await, "In Review");
    github.tell(pull.is("draft")).await;
    assert_eq!(status(&agent, &issue).await, "In Review");
    github.tell(pull.is("open")).await;
    github.tell(pull.is("closed")).await;
    assert_eq!(status(&agent, &issue).await, "In Review");
    assert_eq!(links(&agent, &issue).await[0].0, "closed");
    github.tell(pull.is("open")).await;
    github.tell(pull.is("merged")).await;
    assert_eq!(status(&agent, &issue).await, "Done");
    let title = json!("Keep the token");
    assert_eq!(links(&agent, &issue).await, [(json!("merged"), title)]);

    let history = format!("/changes?after={head}&issue={issue}");
    let history = agent.get(&history).await;
    let mut told = Vec::new();
    for change in history["items"].as_array().unwrap() {
        let actor =
            json!({ "user": null, "agent": true, "client": "GitHub Codertocat/Hello-World#7" });
        assert_eq!(change["actor"], actor);
        let field = if change["object"] == "link" {
            "pullRequest"
        } else {
            "status"
        };
        told.push(change["changed"][field]["to"].as_str().unwrap().to_owned());
    }
    let expected = [
        "draft",
        "In Progress",
        "open",
        "In Review",
        "draft",
        "open",
        "closed",
        "open",
        "merged",
        "Done",
    ];
    assert_eq!(told, expected);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_event_twice_or_too_late_changes_nothing(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let [issue] = agent.issues(["Login"]).await;
    let mut pull = Pull::new(7, "ENG-1: Login", "login");
    let (opened, merged) = (pull.event(), pull.is("merged").event());

    github.tell_again(&merged).await;
    let head = agent.head().await;
    for event in [&opened, &merged, &merged] {
        github.tell_again(event).await;
    }
    assert_eq!(agent.head().await, head);
    assert_eq!(status(&agent, &issue).await, "Done");

    let again = json!({ "status": "Todo" });
    agent.patch("/issues/ENG-1", again).await.unwrap();
    github.tell_again(&merged).await;
    github.tell(&pull).await;
    assert_eq!(status(&agent, &issue).await, "Todo");

    let second = Pull::new(8, "ENG-1: Login again", "login-again").event();
    let sent = (0..20).map(|_| github.tell_again(&second));
    futures_util::future::join_all(sent).await;
    assert_eq!(links(&agent, &issue).await.len(), 2);
    assert_eq!(status(&agent, &issue).await, "In Review");
}

/// GitHub timestamps have 1-second precision, so same-second events can arrive out of order.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn two_events_of_one_second_end_with_the_later_state(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let issues = agent.issues(["Login", "Logout"]).await;
    let states = [["open", "merged"], ["merged", "open"]];
    for ((issue, states), number) in issues.iter().zip(states).zip(7..) {
        let mut pull = Pull::new(number, &format!("{issue}: Do it"), "do-it");
        for state in states {
            let event = pull.is(state).event_at(1_797_000_000);
            github.tell_again(&event).await;
        }
        let link = links(&agent, issue).await[0].0.clone();
        assert_eq!(
            (status(&agent, issue).await, link),
            ("Done".to_owned(), json!("merged")),
            "{states:?}"
        );
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_link_that_somebody_removed_stays_away(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let [issue] = agent.issues(["Login"]).await;
    let mut pull = Pull::new(7, "ENG-1: Login", "login");
    github.tell(&pull).await;
    assert_eq!(status(&agent, &issue).await, "In Review");
    let back = json!({ "status": "In Progress" });
    agent.patch("/issues/ENG-1", back).await.unwrap();
    let link = link_to(&agent, &issue, &pull.url()).await.unwrap();
    agent.delete(&link).await.unwrap();
    github.tell(&pull).await;
    github.tell(pull.is("merged")).await;
    assert_eq!(status(&agent, &issue).await, "In Progress");
    assert_eq!(links(&agent, &issue).await, []);

    let mut other = Pull::new(8, "ENG-1: Login", "login-2");
    github.tell(&other).await;
    let link = link_to(&agent, &issue, &other.url()).await.unwrap();
    agent.delete(&link).await.unwrap();
    other.title = "Login".to_owned();
    github.tell(&other).await;
    other.title = "ENG-1: Login after all".to_owned();
    github.tell(other.is("merged")).await;
    assert_eq!(status(&agent, &issue).await, "Done");
    assert_eq!(links(&agent, &issue).await.len(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_link_shows_its_own_title_or_that_of_its_pull_request(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let [issue] = agent.issues(["Login"]).await;
    let mut pull = Pull::new(7, "ENG-1: Login", "login");
    github.tell(&pull).await;
    let url = pull.url();
    let title = async |title: Value| {
        let link = json!({ "url": url, "title": title });
        let head = agent.head().await;
        let link = agent.post(&format!("/issues/{issue}/links"), link).await;
        (link["title"].clone(), agent.head().await - head)
    };
    // It shows that title already.
    assert_eq!(
        title(json!("ENG-1: Login")).await,
        (json!("ENG-1: Login"), 0)
    );
    assert_eq!(title(json!("ENG-1: Mine")).await, (json!("ENG-1: Mine"), 1));
    pull.title = "ENG-1: Mine".to_owned();
    github.tell(&pull).await;
    assert_eq!(title(Value::Null).await, (json!("ENG-1: Mine"), 0));
    assert_eq!(title(json!("Other")).await, (json!("Other"), 1));
    assert_eq!(title(Value::Null).await, (json!("ENG-1: Mine"), 1));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn no_link_stays_open_when_its_pull_request_ended(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let [renamed, trashed] = agent.issues(["Renamed", "Trashed"]).await;
    let mut pull = Pull::new(7, "ENG-1: Before", "one");
    github.tell(&pull).await;
    pull.repo = "Codertocat/Goodbye-World";
    github.tell(pull.is("merged")).await;
    assert_eq!(status(&agent, &renamed).await, "Done");
    let one = agent.get("/issues/ENG-1/links").await;
    assert_eq!(one["items"].as_array().unwrap().len(), 1);
    assert_eq!(one["items"][0]["url"], pull.url());

    let mut first = Pull::new(8, "ENG-2: One", "two");
    let mut second = Pull::new(9, "ENG-2: The other", "three");
    github.tell(&first).await;
    github.tell(&second).await;
    agent.delete("/issues/ENG-2").await.unwrap();
    github.tell(first.is("merged")).await;
    agent.post("/issues/ENG-2/restore", Value::Null).await;
    assert_eq!(
        status(&agent, &trashed).await,
        "In Review",
        "the trash is left alone"
    );
    assert_eq!(links(&agent, &trashed).await[0].0, "merged");
    github.tell(second.is("merged")).await;
    assert_eq!(status(&agent, &trashed).await, "Done");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_pull_request_names_issues_by_every_key_they_had(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    agent
        .post("/teams", json!({ "key": "OPS", "name": "Ops" }))
        .await;
    let [one, two, moved, merged, trashed] = agent
        .issues(["One", "Two", "Moved", "Merged", "Trashed"])
        .await;
    agent
        .patch("/teams/ENG", json!({ "key": "CORE" }))
        .await
        .unwrap();
    agent
        .patch(&format!("/issues/{moved}"), json!({ "team": "OPS" }))
        .await
        .unwrap();
    agent
        .post(&format!("/issues/{merged}/merge"), json!({ "into": two }))
        .await;
    agent.delete(&format!("/issues/{trashed}")).await.unwrap();

    let title = "ENG-1, ENG-3, ENG-4 and ENG-5 without ENG-99: read UTF-8";
    let mut pull = Pull::new(7, title, "caleb/eng-1-utf-8");
    assert_eq!(github.tell(&pull).await, ["CORE-1", "OPS-1", "CORE-2"]);
    for issue in ["CORE-1", "OPS-1", "CORE-2"] {
        assert_eq!(status(&agent, issue).await, "In Review", "{issue}");
    }
    github.tell(pull.is("merged")).await;
    for issue in ["CORE-1", "OPS-1", "CORE-2"] {
        assert_eq!(status(&agent, issue).await, "Done", "{issue}");
    }
    let trashed = agent.get(&format!("/issues/{trashed}")).await;
    assert_eq!(trashed["status"], "Backlog");
    assert_eq!(links(&agent, &one).await.len(), 1);

    let [twin, stays] = agent.issues(["Twin", "Stays"]).await;
    let pull = Pull::new(8, &format!("{twin}: Again"), "again");
    github.tell(&pull).await;
    agent
        .post(&format!("/issues/{twin}/merge"), json!({ "into": stays }))
        .await;
    github.tell(&pull).await;
    assert_eq!(status(&agent, &stays).await, "Backlog");
    assert_eq!(links(&agent, &stays).await.len(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_is_done_when_none_of_its_pull_requests_is_open(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let [issue, canceled, other] = agent.issues(["Login", "Dropped", "Other"]).await;
    let mut first = Pull::new(7, "ENG-1 and ENG-2: Login", "one");
    let mut second = Pull::new(8, "ENG-1: The rest", "two");
    let dropped = json!({ "status": "Canceled" });
    agent
        .patch(&format!("/issues/{canceled}"), dropped)
        .await
        .unwrap();
    github.tell(&first).await;
    github.tell(second.is("draft")).await;
    github.tell(first.is("merged")).await;
    assert_eq!(status(&agent, &issue).await, "In Review");
    github.tell(second.is("merged")).await;
    assert_eq!(status(&agent, &issue).await, "Done");
    assert_eq!(status(&agent, &canceled).await, "Canceled");
    github
        .tell(&Pull::new(9, "Follow up on ENG-1", "three"))
        .await;
    assert_eq!(status(&agent, &issue).await, "Done");

    let mut third = Pull::new(10, "ENG-1: Typed wrong", "four");
    github.tell(&third).await;
    let mine = json!({ "url": third.url(), "title": "Read this first" });
    agent.post(&format!("/issues/{other}/links"), mine).await;
    third.title = "ENG-2: Typed right".to_owned();
    github.tell(&third).await;
    assert_eq!(links(&agent, &issue).await.len(), 3);
    assert_eq!(links(&agent, &canceled).await.len(), 2);
    github.tell(third.is("merged")).await;
    let read = (json!("merged"), json!("Read this first"));
    assert_eq!(links(&agent, &other).await, [read]);
    assert_eq!(status(&agent, &other).await, "Backlog");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_branch_of_a_fork_does_not_count(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    agent.issues(["Login"]).await;
    let head = agent.head().await;
    let mut event = Pull::new(7, "ENG-1: From a stranger", "eng-1").event();
    event["pull_request"]["head"]["repo"]["id"] = json!(1);
    assert_eq!(github.tell_again(&event).await, [""; 0]);
    event["pull_request"]["head"]["repo"] = Value::Null;
    assert_eq!(github.tell_again(&event).await, [""; 0]);
    let ping = include_bytes!("github-ping.json").to_vec();
    assert_eq!(github.send("ping", ping).await.status(), 200);
    assert_eq!(agent.head().await, head);
    let settings = agent.get("/integrations/github").await;
    assert!(settings["lastCallAt"].is_string() && settings.get("secret").is_none());
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn only_the_present_secret_of_the_workspace_counts(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, github) = acme(&server).await;
    let [issue] = agent.issues(["Login"]).await;
    let zebra = server.workspace("zebra-space", "zebra").await;
    zebra
        .post("/teams", json!({ "key": "ENG", "name": "Eng" }))
        .await;
    zebra.issues(["Zebra"]).await;
    let zoe = server
        .sign_in("zebra@zebra-space.test")
        .await
        .open("zebra-space");
    let theirs = GitHub::connect(&server, &zoe).await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let renewed = GitHub::connect(&server, &caleb).await;

    let head = agent.head().await;
    let event = Pull::new(7, "ENG-1: Login", "login").event().to_string();
    for (secret, case) in [
        (&theirs.secret, "of another workspace"),
        (&github.secret, "replaced"),
        (&String::new(), "empty"),
    ] {
        let forged = GitHub {
            secret: secret.clone(),
            ..renewed.clone()
        };
        let answer = forged.send("pull_request", event.clone().into()).await;
        assert_eq!(answer.status(), 401, "a secret that is {case}");
    }
    assert_eq!(agent.head().await, head);
    renewed.tell(&Pull::new(7, "ENG-1: Login", "login")).await;
    assert_eq!(status(&agent, &issue).await, "In Review");
    assert_eq!(status(&zebra, "ENG-1").await, "Backlog");

    let off = caleb.request(
        topos_api::Method::Delete,
        "/integrations/github",
        Value::Null,
    );
    off.await.unwrap();
    let answer = renewed.send("pull_request", event.into()).await;
    assert_eq!(answer.status(), 401, "after GitHub was disconnected");
}
