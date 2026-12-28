use clap::Args;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use topos_api::{Answer, Call, Client, ClientError, ClientSurface, Method, Page, Ref};
use uuid::Uuid;

use crate::connection::{Connection, Secret, variable};
use crate::failure::{Exit, Failure};
use crate::output::{self, Text, note, without_nulls};
use crate::retry_key;

// The root help names these; the others only point there (`parse::footer`).
#[derive(Args)]
pub struct Options {
    /// Print JSON.
    #[arg(short, long, global = true, hide = true)]
    json: bool,
    /// Print only these fields, as JSON.
    #[arg(long, global = true, hide = true, value_name = "NAMES")]
    fields: Option<String>,
    /// Have the server check a write, and save nothing.
    #[arg(long, global = true, hide = true)]
    pub dry_run: bool,
    /// A retry with the same key does not write twice.
    #[arg(long, global = true, hide = true, value_name = "KEY")]
    idempotency_key: Option<String>,
    /// Print help.
    #[arg(short, long, global = true, hide = true, action = clap::ArgAction::Help)]
    help: Option<bool>,
    /// Which command this is, for the server's telemetry: `issue.claim`.
    #[arg(skip)]
    pub command: String,
}

impl Options {
    pub fn json(&self) -> bool {
        self.json || self.fields.is_some()
    }
}

/// Where an agent finds the ID of its own session, and what that ID is of.
const SESSIONS: [(&str, &str); 5] = [
    ("PI_SESSION_ID", "pi"),
    ("CLAUDE_CODE_SESSION_ID", "claude"),
    ("CODEX_THREAD_ID", "codex"),
    ("ANTIGRAVITY_CONVERSATION_ID", "antigravity"),
    ("PASEO_AGENT_ID", "paseo"),
];

/// A client that says which command sends its requests, and from which session of an agent.
pub fn client(server: &str, token: &Secret, command: &str) -> Client {
    let client = Client::new(server, Some(token.expose().to_owned()))
        .user_agent(concat!("toposctl/", env!("CARGO_PKG_VERSION")))
        .surface(ClientSurface::Cli)
        .command(command);
    let mut sessions = SESSIONS.iter();
    let session = sessions.find_map(|(name, of)| Some(format!("{of}:{}", variable(name)?)));
    match session {
        Some(session) => client.session(&session),
        None => client,
    }
}

pub struct ApiSession {
    connection: Connection,
    client: Client,
    options: Options,
}

pub type CommandResult = Result<(), Failure>;

impl ApiSession {
    pub fn new(options: Options) -> Result<Self, Failure> {
        let connection = Connection::find()?;
        let client = client(&connection.server, &connection.token, &options.command);
        let zone = std::env::var("TOPOS_TIME_ZONE").ok();
        Ok(Self {
            client: client.time_zone(zone.filter(|zone| !zone.is_empty())),
            connection,
            options,
        })
    }

    pub fn server(&self) -> &str {
        &self.connection.server
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn key(&self) -> Option<String> {
        self.options.idempotency_key.clone()
    }

    /// What makes the keys of a command that sends several requests.
    pub fn command_key(&self) -> String {
        self.key().unwrap_or_else(|| Uuid::now_v7().to_string())
    }

    fn fields(&self) -> Option<&str> {
        self.options.fields.as_deref()
    }

    pub fn json(&self) -> bool {
        self.options.json()
    }

    pub fn dry_run(&self) -> bool {
        self.options.dry_run
    }

    /// Prints what a read or a write answers.
    pub async fn show<T: DeserializeOwned + Text>(&self, call: Call<T>) -> CommandResult {
        let answer = self.answer(call).await?;
        self.print(answer, T::text);
        Ok(())
    }

    /// Prints one object with everything.
    pub async fn view<T: DeserializeOwned + Text>(&self, call: Call<T>) -> CommandResult {
        let answer = self.answer(call).await?;
        self.print(answer, T::whole);
        Ok(())
    }

    /// Sends a write that answers nothing, and says what it did: `Deleted label bug.`
    pub async fn done(&self, call: Call<()>, did: &str, what: &str, name: &str) -> CommandResult {
        self.answer(call).await?;
        self.say_done(did, what, name);
        Ok(())
    }

    pub fn say_done(&self, did: &str, what: &str, name: &str) {
        if !self.json() {
            return output::line(&format!("{did} {what} {name}."));
        }
        let mut done = json!({ did.to_lowercase(): true, what: name });
        self.mark(&mut done);
        output::line(&done.to_string());
    }

    pub async fn list<T: DeserializeOwned + Text>(
        &self,
        call: Call<Page<T>>,
        all: bool,
    ) -> CommandResult {
        let first = call.path.clone();
        let mut call = call;
        let mut items = Vec::new();
        loop {
            let mut answer = self.answer(call.clone()).await?;
            let cursor = answer.value["nextCursor"].as_str().map(str::to_owned);
            let page = answer.value["items"].as_array_mut();
            let empty = page.as_ref().is_some_and(|page| page.is_empty());
            if all && self.json() {
                items.extend(page.into_iter().flat_map(std::mem::take));
                if cursor.is_none() {
                    answer.value["items"] = items.into();
                    self.print(answer, Page::<T>::text);
                    return Ok(());
                }
            } else {
                self.print(answer, Page::<T>::text);
            }
            let Some(cursor) = cursor else {
                if empty && !self.json() {
                    note("Nothing matches.");
                }
                return Ok(());
            };
            if !all {
                if !self.json() {
                    note(&format!("More follow: add --cursor {cursor}, or --all."));
                }
                return Ok(());
            }
            call.path.clone_from(&first);
            call = call.query(&json!({ "cursor": cursor }));
        }
    }

    /// Without what the options say; for a request that is a step of a command.
    pub async fn send<T: DeserializeOwned>(&self, call: &Call<T>) -> Result<T, ClientError> {
        self.client.send(call).await
    }

    pub async fn answer<T>(&self, call: Call<T>) -> Result<Answer<Value>, Failure> {
        self.answer_with(call, self.fields()).await
    }

    async fn answer_with<T>(
        &self,
        mut call: Call<T>,
        fields: Option<&str>,
    ) -> Result<Answer<Value>, Failure> {
        if let Some(fields) = fields {
            call = call.query(&json!({ "fields": fields }));
        }
        let writes = call.method != Method::Get;
        let dry = writes && self.dry_run();
        if dry {
            call = call.query(&json!({ "dryRun": true }));
        } else if call.key.is_none() {
            call.key = self.key();
        }
        let answer = self.client.answer(&call).await.map_err(Failure::from);
        let mut answer =
            answer.map_err(|failure| if dry { failure.of_dry_run() } else { failure })?;
        if writes {
            self.mark(&mut answer.value);
        }
        Ok(answer)
    }

    /// Sends one request of a command that takes several. Each has a key of its own, because the
    /// server takes a key for one request, and all come from `key`, which stands for the command.
    pub async fn answer_part<T>(
        &self,
        call: Call<T>,
        key: &str,
        part: &Ref,
    ) -> Result<Answer<Value>, Failure> {
        let answer = self.answer(call.key(format!("{key}:{part}"))).await;
        answer.map_err(|failure| failure.of_command(key))
    }

    /// Says beside the result of a write that it was not saved.
    fn mark(&self, value: &mut Value) {
        if !self.dry_run() {
            return;
        }
        match value.as_object_mut() {
            Some(object) if self.json() => _ = object.insert("dryRun".to_owned(), true.into()),
            _ if self.json() => {}
            _ => note("Dry run: the server checked this and saved nothing."),
        }
    }

    /// Prints what the command made itself, which no answer of the server has picked `fields` of.
    pub fn say<T: Serialize + DeserializeOwned + Text>(&self, value: &T) {
        let mut value = json!(value);
        self.pick(&mut value);
        let answer = Answer {
            value,
            seq: None,
            replayed: false,
        };
        self.print(answer, T::text);
    }

    /// Keeps the `fields` that the person asked for, as the server does.
    fn pick(&self, value: &mut Value) {
        let Some(fields) = self.fields() else {
            return;
        };
        let names: Vec<_> = fields.split(',').map(str::trim).collect();
        let keep = |object: &mut serde_json::Map<String, Value>| {
            object.retain(|name, _| names.contains(&name.as_str()));
        };
        match value.get_mut("items").and_then(Value::as_array_mut) {
            Some(items) => items
                .iter_mut()
                .filter_map(Value::as_object_mut)
                .for_each(keep),
            None => value.as_object_mut().into_iter().for_each(keep),
        }
    }

    pub fn print<T: DeserializeOwned>(&self, answer: Answer<Value>, text: impl Fn(&T) -> String) {
        let mut value = answer.value;
        if value.is_null() {
            return;
        }
        // Fall back to raw JSON if a newer server's response does not deserialize into T.
        let text = match T::deserialize(&value) {
            Ok(value) if !self.json() => text(&value),
            _ => {
                if answer.replayed && value.is_object() {
                    value["replayed"] = true.into();
                }
                without_nulls(value).to_string()
            }
        };
        if !text.is_empty() {
            output::line(&text);
        }
    }

    /// Deduplicates retries of the same create command within a day using a
    /// deterministic idempotency key (bypassed when `again` is true). On
    /// replay, re-fetches current state via `read` if provided.
    pub async fn create<T: DeserializeOwned + Text>(
        &self,
        mut call: Call<T>,
        again: bool,
        read: Option<fn(&Ref) -> Call<T>>,
    ) -> CommandResult {
        if call.key.is_none() && !again {
            let key = retry_key::of_create(&mut call, []);
            call.key = self.key().or(Some(key));
        }
        // A replay is read again by its key. The server still judges the names that were asked for.
        let fields = self.fields().map(|fields| match read {
            Some(_) => format!("{fields},key,id"),
            None => fields.to_owned(),
        });
        let mut answer = self.answer_with(call, fields.as_deref()).await?;
        if answer.replayed {
            if !self.json() {
                note("This was created before, within a day. Add --new to make another.");
            }
            // The key of an issue that was merged leads to the one that has its text now. The id
            // is gone with it.
            let value = &answer.value;
            let made = value["key"].as_str().or_else(|| value["id"].as_str());
            if let Some((read, made)) = read.zip(made) {
                match self.answer(read(&made.into())).await {
                    Ok(now) => answer.value = now.value,
                    // Erased since: what it was when it was made is all that there is.
                    Err(failure) if failure.is(Exit::NotFound) => {}
                    Err(failure) => return Err(failure),
                }
            }
        }
        self.pick(&mut answer.value);
        self.print(answer, T::text);
        Ok(())
    }
}
