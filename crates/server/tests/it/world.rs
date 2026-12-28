//! Shared test harness; also imported by `crates/cli/tests`.

// With paths, because `crates/cli/tests` has another directory for the modules of this file.
#[path = "world/documented.rs"]
mod documented;
#[path = "world/mails.rs"]
pub mod mails;

use std::num::NonZeroU32;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use axum::middleware::from_fn_with_state;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tokio_util::sync::{CancellationToken, DropGuard};
use topos_api::{Call, Client, ClientError, File, Method, Problem};
use topos_server::store::Store;
use topos_server::store::workspace::{self, NewWorkspace};
use topos_server::{Disk, Limits, Mail, Model, StorageLimits, read_issues};

use self::documented::Undocumented;
use self::mails::Mails;

/// Load the embedding model once per test binary from `.model` (created by `scripts/setup`).
pub fn model() -> Model {
    static MODEL: OnceLock<Model> = OnceLock::new();
    let files = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.model");
    let load = || Model::load(Path::new(files)).expect("run scripts/setup");
    MODEL.get_or_init(load).clone()
}

/// 2-minute polling budget (`LOOK * TRIES`) so busy hosts do not flake tests.
const STATEMENT_TIMEOUT: Duration = Duration::from_mins(2);
pub const LOOK: Duration = Duration::from_millis(50);
pub const TRIES: u32 = 2400;

pub fn randomly(seed: u64) -> impl FnMut(usize) -> usize {
    let mut state = seed;
    move |below| {
        // splitmix64
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) >> 1).unwrap() % below
    }
}

pub const ROOM: StorageLimits = StorageLimits {
    per_file: File::MOST,
    per_workspace: u64::MAX,
};

pub struct Server {
    pub url: String,
    /// Table-owning pool; bypasses RLS.
    pub owner: PgPool,
    pub mails: Mails,
    pub store: Store,
    pub mail: Mail,
    pub disk: Disk,
    pub files: FilesDir,
    undocumented: Undocumented,
    stopping: CancellationToken,
    _stop: DropGuard,
}

pub struct FilesDir(pub PathBuf);

impl FilesDir {
    pub fn new() -> Self {
        let name = topos_api::FileId::new().to_string();
        Self(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name))
    }

    pub fn all(&self) -> Vec<PathBuf> {
        let list = |dir: &Path| std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        let workspaces = list(&self.0);
        workspaces
            .flat_map(|dir| list(&dir).collect::<Vec<_>>())
            .collect()
    }
}

impl Drop for FilesDir {
    fn drop(&mut self) {
        // Ignore errors if a background task is still writing; `target` cleans up.
        _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Agent {
    pub client: Client,
    pub token: String,
}

impl Server {
    pub async fn start(owner: PgPool) -> Self {
        let many = NonZeroU32::new(1_000_000).unwrap();
        let limits = Limits {
            per_second: many,
            burst: many,
            sign_ins: many,
        };
        Self::with_limits(owner, limits).await
    }

    pub async fn with_limits(owner: PgPool, limits: Limits) -> Self {
        Self::with(owner, limits, ROOM).await
    }

    pub async fn with(owner: PgPool, limits: Limits, storage: StorageLimits) -> Self {
        Self::open(owner, limits, storage, STATEMENT_TIMEOUT).await
    }

    pub async fn open(
        owner: PgPool,
        limits: Limits,
        storage: StorageLimits,
        mail: Duration,
    ) -> Self {
        Self::build(owner, limits, storage, mail, |store| store).await
    }

    /// Reads the log without news of a change only once a minute.
    pub async fn that_waits_for_news(owner: PgPool) -> Self {
        let change = |store: Store| store.poll_every(Duration::from_mins(1));
        Self::build(owner, Limits::default(), ROOM, STATEMENT_TIMEOUT, change).await
    }

    async fn build(
        owner: PgPool,
        limits: Limits,
        storage: StorageLimits,
        mail: Duration,
        change: impl FnOnce(Store) -> Store,
    ) -> Self {
        // Dedicated lazy pool avoids starving `sqlx::test`'s shared 20-connection pool.
        let statement_timeout = STATEMENT_TIMEOUT;
        let owner = PgPoolOptions::new()
            .max_connections(4)
            .idle_timeout(Duration::from_secs(5))
            .acquire_timeout(statement_timeout)
            .connect_lazy_with(owner.connect_options().as_ref().clone());
        // Connect the server as the non-owning `topos_app` role as in production.
        let login = owner.connect_options();
        let login = login
            .as_ref()
            .clone()
            .username("topos_app")
            .password("topos");
        let store = change(Store::new(
            login,
            16,
            "https://topos.test",
            statement_timeout,
        ));
        let listening = store.clone();
        let stopping = CancellationToken::new();
        let mails = Mails::serve().await;
        let from = "Topos <topos@topos.test>".parse().unwrap();
        let mail = Mail::new(&mails.url, from, mail).unwrap();
        let web = Path::new("/nonexistent");
        let files = FilesDir::new();
        let disk = Disk::open(files.0.clone(), storage).unwrap();
        let (kept, stop) = (store.clone(), stopping.clone());
        let (app, telemetry) =
            topos_server::router(kept, model(), mail.clone(), disk.clone(), limits, web, stop);
        let undocumented = Undocumented::default();
        let note = from_fn_with_state(undocumented.clone(), documented::note);
        let app = app.layer(note);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { listening.listen().await });
        tokio::spawn(telemetry);
        tokio::spawn(
            axum::serve(listener, app)
                .with_graceful_shutdown(stopping.clone().cancelled_owned())
                .into_future(),
        );
        Self {
            url,
            owner,
            mails,
            mail,
            store,
            disk,
            files,
            undocumented,
            _stop: stopping.clone().drop_guard(),
            stopping,
        }
    }

    /// Start the background embedding loop (opt-in because CPU inference dominates test time).
    pub fn read_issues(&self) {
        let (store, stopping) = (self.store.clone(), self.stopping.clone());
        tokio::spawn(read_issues(store, model(), stopping));
    }

    pub async fn workspace(&self, slug: &str, username: &str) -> Agent {
        self.new_workspace(slug, username, true).await
    }

    /// Create a workspace with a `person` token (required for admin-in-person endpoints).
    pub async fn in_person(&self, slug: &str, username: &str) -> Agent {
        self.new_workspace(slug, username, false).await
    }

    async fn new_workspace(&self, slug: &str, username: &str, agent: bool) -> Agent {
        let new = NewWorkspace {
            slug: slug.to_owned(),
            name: slug.to_owned(),
            email: format!("{username}@{slug}.test"),
            username: username.to_owned(),
            person: username.to_owned(),
            token: "test".to_owned(),
            agent,
        };
        let token = workspace::create(&self.owner, new).await.unwrap();
        Agent {
            client: Client::new(&self.url, Some(token.clone())),
            token,
        }
    }

    pub async fn mail_to(&self, email: &str) -> String {
        for _ in 0..TRIES {
            if let Some(text) = self.take_mail(email) {
                return text;
            }
            tokio::time::sleep(LOOK).await;
        }
        panic!("no mail to {email} in two minutes");
    }

    pub fn take_mail(&self, email: &str) -> Option<String> {
        let mut mails = self.mails.kept.lock().unwrap();
        let place = mails.iter().position(|(to, _)| to == email)?;
        Some(mails.remove(place).1)
    }

    pub async fn sign_in(&self, email: &str) -> Browser {
        let nobody = Browser::new(&self.url, "");
        let asked = nobody.post("/sign-in-codes", serde_json::json!({ "email": email }));
        let id = asked.await["id"].clone();
        let mail = self.mail_to(email).await;
        let code = mail.split_whitespace().next().unwrap();
        let sign_in = serde_json::json!({ "id": id, "code": code });
        let answer = nobody.send(Method::Post, "/sessions", &sign_in).await;
        assert_eq!(answer.status(), 200);
        let cookie = answer.headers()["set-cookie"].to_str().unwrap();
        for part in ["__Host-", "; Secure", "; HttpOnly", "; SameSite=Strict"] {
            assert!(cookie.contains(part), "{cookie}");
        }
        Browser::new(&self.url, cookie.split(';').next().unwrap())
    }

    pub async fn acme(&self) -> Agent {
        let agent = self.workspace("acme", "caleb").await;
        agent
            .post("/teams", serde_json::json!({ "key": "ENG", "name": "Eng" }))
            .await;
        agent
    }
}

/// Close both pools immediately so `sqlx::test` does not wait 5s per open connection when dropping the DB.
impl Drop for Server {
    fn drop(&mut self) {
        let (store, owner) = (self.store.clone(), self.owner.clone());
        tokio::spawn(async move { tokio::join!(store.close(), owner.close()) });
        self.undocumented.assert_none();
    }
}

impl Agent {
    pub fn at(&self, server: &Server) -> Self {
        Self {
            client: Client::new(&server.url, Some(self.token.clone())),
            token: self.token.clone(),
        }
    }

    /// Like the helpers below, takes the place of its caller for the message of a panic: an
    /// `async fn` cannot be `#[track_caller]`, and its panic would name this file.
    #[track_caller]
    pub fn send<T: DeserializeOwned>(
        &self,
        call: Call<T>,
    ) -> impl Future<Output = Result<T, Problem>> {
        self.send_at(Location::caller(), call)
    }

    async fn send_at<T: DeserializeOwned>(&self, at: At, call: Call<T>) -> Result<T, Problem> {
        self.client.send(&call).await.map_err(|error| match error {
            ClientError::Refused(problem) => *problem,
            error @ ClientError::NoAnswer { .. } => {
                panic!("{at}: {:?} {}: {error}", call.method, call.path)
            }
        })
    }

    pub async fn upload(&self, name: &str, bytes: &[u8]) -> Result<File, Problem> {
        let name = name.try_into().unwrap();
        self.send(File::upload(name, bytes.to_vec())).await
    }

    #[track_caller]
    pub fn request(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> impl Future<Output = Result<Value, Problem>> {
        self.request_at(Location::caller(), method, path, body)
    }

    async fn request_at(
        &self,
        at: At,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<Value, Problem> {
        let mut call = Call::<Value>::new(method, []);
        path.clone_into(&mut call.path);
        call.body = Some(body).filter(|body| !body.is_null());
        self.send_at(at, call).await
    }

    async fn get_at(&self, at: At, path: &str) -> Value {
        let answer = self.request_at(at, Method::Get, path, Value::Null).await;
        done(at, Method::Get, path, answer)
    }

    #[track_caller]
    pub fn get(&self, path: &str) -> impl Future<Output = Value> {
        self.get_at(Location::caller(), path)
    }

    #[track_caller]
    pub fn post(&self, path: &str, body: Value) -> impl Future<Output = Value> {
        let at = Location::caller();
        async move {
            let answer = self.request_at(at, Method::Post, path, body).await;
            done(at, Method::Post, path, answer)
        }
    }

    #[track_caller]
    pub fn patch(&self, path: &str, body: Value) -> impl Future<Output = Result<Value, Problem>> {
        self.request_at(Location::caller(), Method::Patch, path, body)
    }

    #[track_caller]
    pub fn put(&self, path: &str, body: Value) -> impl Future<Output = Result<Value, Problem>> {
        self.request_at(Location::caller(), Method::Put, path, body)
    }

    #[track_caller]
    pub fn delete(&self, path: &str) -> impl Future<Output = Result<Value, Problem>> {
        self.request_at(Location::caller(), Method::Delete, path, Value::Null)
    }

    #[track_caller]
    pub fn head(&self) -> impl Future<Output = i64> {
        let at = Location::caller();
        async move {
            let page = self.get_at(at, "/changes?after=0&limit=1").await;
            page["head"].as_i64().unwrap()
        }
    }

    /// Count public change-log entries after `head` (excludes private sequence bumps such as favorites).
    #[track_caller]
    pub fn count_after(&self, head: i64) -> impl Future<Output = usize> {
        let at = Location::caller();
        async move {
            let path = format!("/changes?after={head}&limit=200");
            let page = self.get_at(at, &path).await;
            page["items"].as_array().unwrap().len()
        }
    }

    #[track_caller]
    pub fn changes_after(&self, head: i64) -> impl Future<Output = Value> {
        let at = Location::caller();
        async move {
            for _ in 0..4 {
                let path = format!("/changes?after={head}&wait=30");
                let page = self.get_at(at, &path).await;
                if page["items"].as_array().is_some_and(|all| !all.is_empty()) {
                    return page;
                }
            }
            panic!("{at}: nothing changed after {head} in two minutes");
        }
    }

    #[track_caller]
    pub fn updated(&self, issue: &str) -> impl Future<Output = Option<String>> {
        let at = Location::caller();
        async move {
            let path = format!("/issues/{issue}?fields=updatedAt");
            let issue = self.get_at(at, &path).await;
            issue["updatedAt"].as_str().map(str::to_owned)
        }
    }

    #[track_caller]
    pub fn issues<const N: usize>(&self, titles: [&str; N]) -> impl Future<Output = [String; N]> {
        let at = Location::caller();
        let mut keys = titles.map(str::to_owned);
        async move {
            for key in &mut keys {
                let new = serde_json::json!({ "team": "ENG", "title": key });
                let made = self.request_at(at, Method::Post, "/issues", new).await;
                let issue = done(at, Method::Post, "/issues", made);
                issue["key"].as_str().unwrap().clone_into(key);
            }
            keys
        }
    }
}

type At = &'static Location<'static>;

fn done(at: At, method: Method, path: &str, answer: Result<Value, Problem>) -> Value {
    answer.unwrap_or_else(|problem| {
        let Problem { status, r#type, .. } = &problem;
        panic!("{at}: {method:?} {path}: {status} {type:?}: {problem}")
    })
}

#[derive(Clone)]
pub struct Browser {
    http: reqwest::Client,
    url: String,
    pub cookie: String,
    workspace: Option<String>,
}

impl Browser {
    pub fn new(url: &str, cookie: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            url: url.to_owned(),
            cookie: cookie.to_owned(),
            workspace: None,
        }
    }

    pub fn open(&self, workspace: &str) -> Self {
        Self {
            workspace: Some(workspace.to_owned()),
            ..self.clone()
        }
    }

    pub fn sign(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let request = request
            .header("cookie", &self.cookie)
            .header("sec-fetch-site", "same-origin");
        match &self.workspace {
            Some(workspace) => request.header("topos-workspace", workspace),
            None => request,
        }
    }

    #[track_caller]
    pub fn send(
        &self,
        method: Method,
        path: &str,
        body: &Value,
    ) -> impl Future<Output = reqwest::Response> {
        self.send_at(Location::caller(), method, path, body)
    }

    async fn send_at(&self, at: At, method: Method, path: &str, body: &Value) -> reqwest::Response {
        let verb = match method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let request = self
            .http
            .request(verb, format!("{}/api/v1{path}", self.url));
        let request = if body.is_null() {
            request
        } else {
            request.json(body)
        };
        let answer = self.sign(request).send().await;
        answer.unwrap_or_else(|error| panic!("{at}: {method:?} {path}: {error}"))
    }

    #[track_caller]
    pub fn request(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> impl Future<Output = Result<Value, Problem>> {
        self.request_at(Location::caller(), method, path, body)
    }

    async fn request_at(
        &self,
        at: At,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<Value, Problem> {
        let answer = self.send_at(at, method, path, &body).await;
        let status = answer.status();
        let body = answer.bytes().await.unwrap();
        if status.is_success() {
            return Ok(serde_json::from_slice(&body).unwrap_or_default());
        }
        Err(serde_json::from_slice(&body).unwrap_or_else(|error| {
            let body = String::from_utf8_lossy(&body);
            panic!("{at}: {method:?} {path}: {status}, no problem document: {error}: {body}")
        }))
    }

    #[track_caller]
    pub fn get(&self, path: &str) -> impl Future<Output = Value> {
        let at = Location::caller();
        async move {
            let answer = self.request_at(at, Method::Get, path, Value::Null).await;
            done(at, Method::Get, path, answer)
        }
    }

    #[track_caller]
    pub fn post(&self, path: &str, body: Value) -> impl Future<Output = Value> {
        let at = Location::caller();
        async move {
            let answer = self.request_at(at, Method::Post, path, body).await;
            done(at, Method::Post, path, answer)
        }
    }

    pub async fn invite(&self, server: &Server, email: &str, role: &str) -> Self {
        let slug = self.workspace.as_deref().unwrap();
        let new = serde_json::json!({ "emails": [email], "role": role });
        self.post("/invitations", new).await;
        assert!(server.mail_to(email).await.contains(email));
        let person = server.sign_in(email).await;
        person.join(slug).await
    }

    pub async fn join(&self, workspace: &str) -> Self {
        let accept = serde_json::json!({ "workspaceSlug": workspace, "name": "A Person" });
        self.post("/account/memberships", accept).await;
        self.open(workspace)
    }

    pub async fn token(&self, name: &str, kind: &str) -> Agent {
        let new = serde_json::json!({ "name": name, "kind": kind });
        let made = self.post("/tokens", new).await;
        let token = made["secret"].as_str().unwrap().to_owned();
        Agent {
            client: Client::new(&self.url, Some(token.clone())),
            token,
        }
    }
}
