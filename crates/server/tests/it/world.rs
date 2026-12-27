//! Shared test harness; also imported by `crates/cli/tests`.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_util::sync::{CancellationToken, DropGuard};
use topos_api::{Call, Client, ClientError, File, Method, Problem};
use topos_server::{Disk, Limits, Mail, Model, Most, read_issues};
use topos_store::Store;
use topos_store::workspace::{self, NewWorkspace};

/// Load the embedding model once per test binary from `.model` (created by `scripts/setup`).
pub fn model() -> Model {
    static MODEL: OnceLock<Model> = OnceLock::new();
    let files = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.model");
    let load = || Model::load(Path::new(files)).expect("run scripts/setup");
    MODEL.get_or_init(load).clone()
}

/// 2-minute polling budget (`LOOK * TRIES`) so busy hosts do not flake tests.
const PATIENCE: Duration = Duration::from_mins(2);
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

pub const ROOM: Most = Most {
    of_file: File::MOST,
    of_workspace: u64::MAX,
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

    pub async fn with(owner: PgPool, limits: Limits, most: Most) -> Self {
        Self::open(owner, limits, most, PATIENCE).await
    }

    pub async fn open(owner: PgPool, limits: Limits, most: Most, mail: Duration) -> Self {
        // Dedicated lazy pool avoids starving `sqlx::test`'s shared 20-connection pool.
        let patience = PATIENCE;
        let owner = PgPoolOptions::new()
            .max_connections(4)
            .idle_timeout(Duration::from_secs(5))
            .acquire_timeout(patience)
            .connect_lazy_with(owner.connect_options().as_ref().clone());
        // Connect the server as the non-owning `topos_app` role as in production.
        let login = owner.connect_options();
        let login = login
            .as_ref()
            .clone()
            .username("topos_app")
            .password("topos");
        let store = Store::new(login, 16, "https://topos.test", patience);
        let listening = store.clone();
        let stopping = CancellationToken::new();
        let mails = Mails::serve().await;
        let from = "Topos <topos@topos.test>".parse().unwrap();
        let mail = Mail::new(&mails.url, from, mail).unwrap();
        let web = Path::new("/nonexistent");
        let files = FilesDir::new();
        let disk = Disk::open(files.0.clone(), most).unwrap();
        let (kept, stop) = (store.clone(), stopping.clone());
        let app =
            topos_server::router(kept, model(), mail.clone(), disk.clone(), limits, web, stop);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { listening.listen().await });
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
        let asked = nobody.post("/auth/code", serde_json::json!({ "email": email }));
        let id = asked.await["id"].clone();
        let mail = self.mail_to(email).await;
        let code = mail.split_whitespace().next().unwrap();
        let sign_in = serde_json::json!({ "id": id, "code": code });
        let answer = nobody.send(Method::Post, "/auth/sign-in", &sign_in).await;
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
    }
}

impl Agent {
    pub fn at(&self, server: &Server) -> Self {
        Self {
            client: Client::new(&server.url, Some(self.token.clone())),
            token: self.token.clone(),
        }
    }

    pub async fn send<T: DeserializeOwned>(&self, call: Call<T>) -> Result<T, Problem> {
        self.client.send(&call).await.map_err(|error| match error {
            ClientError::Refused(problem) => problem,
            error @ ClientError::NoAnswer { .. } => panic!("{error}"),
        })
    }

    pub async fn upload(&self, name: &str, bytes: &[u8]) -> Result<File, Problem> {
        let name = name.try_into().unwrap();
        self.send(File::upload(name, bytes.to_vec())).await
    }

    pub async fn request(&self, method: Method, path: &str, body: Value) -> Result<Value, Problem> {
        let mut call = Call::<Value>::new(method, []);
        path.clone_into(&mut call.path);
        call.body = Some(body).filter(|body| !body.is_null());
        self.send(call).await
    }

    pub async fn get(&self, path: &str) -> Value {
        self.request(Method::Get, path, Value::Null).await.unwrap()
    }

    pub async fn post(&self, path: &str, body: Value) -> Value {
        self.request(Method::Post, path, body).await.unwrap()
    }

    pub async fn patch(&self, path: &str, body: Value) -> Result<Value, Problem> {
        self.request(Method::Patch, path, body).await
    }

    pub async fn put(&self, path: &str, body: Value) -> Result<Value, Problem> {
        self.request(Method::Put, path, body).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value, Problem> {
        self.request(Method::Delete, path, Value::Null).await
    }

    pub async fn head(&self) -> i64 {
        self.get("/changes?after=0&limit=1").await["head"]
            .as_i64()
            .unwrap()
    }

    /// Count public change-log entries after `head` (excludes private sequence bumps such as favorites).
    pub async fn count_after(&self, head: i64) -> usize {
        let page = self.get(&format!("/changes?after={head}&limit=200")).await;
        page["items"].as_array().unwrap().len()
    }

    pub async fn changes_after(&self, head: i64) -> Value {
        for _ in 0..4 {
            let page = self.get(&format!("/changes?after={head}&wait=30")).await;
            if page["items"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
            {
                return page;
            }
        }
        panic!("nothing changed after {head} in two minutes");
    }

    pub async fn updated(&self, issue: &str) -> Option<String> {
        let issue = self
            .get(&format!("/issues/{issue}?fields=updated_at"))
            .await;
        issue["updated_at"].as_str().map(str::to_owned)
    }

    pub async fn issues<const N: usize>(&self, titles: [&str; N]) -> [String; N] {
        let mut keys = titles.map(str::to_owned);
        for key in &mut keys {
            let new = serde_json::json!({ "team": "ENG", "title": key });
            let issue = self.post("/issues", new).await;
            issue["key"].as_str().unwrap().clone_into(key);
        }
        keys
    }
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

    pub async fn send(&self, method: Method, path: &str, body: &Value) -> reqwest::Response {
        let method = match method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let request = self
            .http
            .request(method, format!("{}/api/v1{path}", self.url));
        let request = if body.is_null() {
            request
        } else {
            request.json(body)
        };
        self.sign(request).send().await.unwrap()
    }

    pub async fn request(&self, method: Method, path: &str, body: Value) -> Result<Value, Problem> {
        let answer = self.send(method, path, &body).await;
        let good = answer.status().is_success();
        let body = answer.bytes().await.unwrap();
        if good {
            return Ok(serde_json::from_slice(&body).unwrap_or_default());
        }
        Err(serde_json::from_slice(&body).unwrap())
    }

    pub async fn get(&self, path: &str) -> Value {
        self.request(Method::Get, path, Value::Null).await.unwrap()
    }

    pub async fn post(&self, path: &str, body: Value) -> Value {
        self.request(Method::Post, path, body).await.unwrap()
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
        let accept = format!("/account/invitations/{workspace}/accept");
        let name = serde_json::json!({ "name": "A Person" });
        self.post(&accept, name).await;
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

#[derive(Clone)]
pub struct Mails {
    kept: Arc<Mutex<Vec<(String, String)>>>,
    mood: watch::Sender<Mood>,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mood {
    Answers,
    /// Accepts the TCP connection and never sends a banner.
    Silent,
    /// Accepts and records the message body, then stalls before returning `250`.
    Slow,
}

impl Mails {
    async fn serve() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mails = Self {
            kept: Arc::default(),
            mood: watch::Sender::new(Mood::Answers),
            url: format!("smtp://{}", listener.local_addr().unwrap()),
        };
        let taking = mails.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let mails = taking.clone();
                tokio::spawn(async move { mails.take(client).await });
            }
        });
        mails
    }

    pub fn is(&self, mood: Mood) {
        self.mood.send_replace(mood);
    }

    async fn wait_out(&self, mood: Mood) {
        let mut now = self.mood.subscribe();
        _ = now.wait_for(|now| *now != mood).await;
    }

    async fn take(self, mut client: TcpStream) -> std::io::Result<()> {
        self.wait_out(Mood::Silent).await;
        let (reader, mut writer) = client.split();
        let mut lines = BufReader::new(reader).lines();
        writer.write_all(b"220 test\r\n").await?;
        let mut to = String::new();
        while let Some(line) = lines.next_line().await? {
            if let Some(address) = line.strip_prefix("RCPT TO:<") {
                address.split('>').next().unwrap().clone_into(&mut to);
            }
            if line != "DATA" {
                writer.write_all(b"250 yes\r\n").await?;
                continue;
            }
            writer.write_all(b"354 go on\r\n").await?;
            let mut mail = String::new();
            while let Some(line) = lines.next_line().await?.filter(|line| line != ".") {
                mail.push_str(&line);
                mail.push('\n');
            }
            let (_, text) = mail.split_once("\n\n").unwrap();
            let kept = (to.clone(), text.to_owned());
            self.kept.lock().unwrap().push(kept);
            self.wait_out(Mood::Slow).await;
            writer.write_all(b"250 kept\r\n").await?;
        }
        Ok(())
    }
}
