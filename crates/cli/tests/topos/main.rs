mod claim;
mod coverage;
mod dry_run;
mod failures;
mod file;
mod issue;
mod login;
mod mcp;
mod nouns;
mod planning;
mod proxy;
mod retry;
mod search;
mod similar;
mod telemetry;
mod trail;
#[path = "../../../server/tests/it/world.rs"]
#[expect(dead_code, reason = "the server's own tests use the rest")]
mod world;

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use sqlx::PgPool;

/// A command line: words, or one text that is split at spaces but not inside of '...'.
trait Words {
    fn words(&self) -> Vec<String>;
}

impl Words for str {
    fn words(&self) -> Vec<String> {
        let (mut words, mut word, mut quoted) = (Vec::new(), None::<String>, false);
        for letter in self.chars() {
            match letter {
                '\'' => {
                    quoted = !quoted;
                    word.get_or_insert_default();
                }
                ' ' if !quoted => words.extend(word.take()),
                letter => word.get_or_insert_default().push(letter),
            }
        }
        words.extend(word);
        words
    }
}

impl Words for String {
    fn words(&self) -> Vec<String> {
        self.as_str().words()
    }
}

impl Words for [&str] {
    fn words(&self) -> Vec<String> {
        self.iter().map(|word| (*word).to_owned()).collect()
    }
}

impl<const N: usize> Words for [&str; N] {
    fn words(&self) -> Vec<String> {
        self.as_slice().words()
    }
}

impl Words for Vec<&str> {
    fn words(&self) -> Vec<String> {
        self.as_slice().words()
    }
}

/// `toposctl` with a token.
#[derive(Clone)]
struct Cli {
    /// The file of the saved login.
    login: PathBuf,
    url: String,
    token: String,
}

impl Cli {
    fn new(url: &str, token: &str) -> Self {
        Self {
            login: "/nonexistent".into(),
            url: url.to_owned(),
            token: token.to_owned(),
        }
    }

    /// The same caller at another address.
    fn at(&self, url: &str) -> Self {
        Self::new(url, &self.token)
    }

    fn command(&self, line: &(impl Words + ?Sized)) -> Command {
        let mut command = Command::new(std::env::var("CARGO_BIN_EXE_toposctl").unwrap());
        command
            .args(line.words())
            .env("TOPOS_CONFIG", &self.login)
            .env("TOPOS_URL", &self.url)
            .env("TOPOS_TOKEN", &self.token);
        command
    }

    fn run(&self, line: &(impl Words + ?Sized)) -> Output {
        self.command(line).output().unwrap()
    }

    /// What a command prints that succeeds.
    #[track_caller]
    fn text(&self, line: &(impl Words + ?Sized)) -> String {
        let output = self.run(line);
        let errors = stderr(&output);
        assert!(output.status.success(), "{:?}: {errors}", line.words());
        let text = String::from_utf8(output.stdout).unwrap();
        text.trim_end().to_owned()
    }

    /// Runs a command with a text on its stdin.
    fn piped(&self, line: &(impl Words + ?Sized), input: &str) -> Output {
        let mut command = self.command(line);
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // It may refuse before it reads.
        _ = stdin.write_all(input.as_bytes());
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    /// The JSON that a command prints.
    #[track_caller]
    fn json(&self, line: &str) -> Value {
        serde_json::from_str(&self.text(&format!("{line} -j"))).unwrap()
    }

    /// What a command prints that ends with this code.
    #[track_caller]
    fn error(&self, code: i32, line: &(impl Words + ?Sized)) -> String {
        let output = self.run(line);
        let errors = stderr(&output);
        let words = line.words();
        assert_eq!(output.status.code(), Some(code), "{words:?}: {errors}");
        assert!(output.stdout.is_empty(), "{words:?}: {output:?}");
        errors
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// A workspace with the team ENG, whose first member is caleb, an admin, and its agent.
struct Acme {
    server: world::Server,
    agent: world::Agent,
}

impl Acme {
    async fn start(owner: PgPool) -> Self {
        let server = world::Server::start(owner).await;
        let agent = server.acme().await;
        Self { server, agent }
    }

    /// With these issues, from ENG-1 on.
    async fn with<const N: usize>(owner: PgPool, titles: [&str; N]) -> Self {
        let acme = Self::start(owner).await;
        acme.agent.issues(titles).await;
        acme
    }

    fn cli(&self, agent: &world::Agent) -> Cli {
        Cli::new(&self.server.url, &agent.token)
    }

    async fn caleb(&self) -> world::Browser {
        let caleb = self.server.sign_in("caleb@acme.test").await;
        caleb.open("acme")
    }

    /// `toposctl` with a token of caleb himself.
    async fn person(&self) -> Cli {
        self.cli(&self.caleb().await.token("laptop", "person").await)
    }

    /// Runs a script with the token of the agent.
    async fn run(&self, script: impl FnOnce(&Cli) + Send + 'static) {
        let cli = self.cli(&self.agent);
        blocking(move || script(&cli)).await;
    }
}

/// Off the thread that the server of the test runs on.
async fn blocking(script: impl FnOnce() + Send + 'static) {
    tokio::task::spawn_blocking(script).await.unwrap();
}

/// The first word of each line, such as the key of an issue.
fn keys(text: &str) -> Vec<&str> {
    let words = text.lines().map(|line| line.split_whitespace().next());
    words.map(Option::unwrap_or_default).collect()
}

/// A directory of its own, deleted at the end.
struct Scratch(world::FilesDir);

impl Scratch {
    fn new() -> Self {
        let directory = world::FilesDir::new();
        std::fs::create_dir_all(&directory.0).unwrap();
        Self(directory)
    }

    fn path(&self, name: &str) -> String {
        self.0.0.join(name).to_str().unwrap().to_owned()
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.path(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn names(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.0.0).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort_unstable();
        names
    }
}
