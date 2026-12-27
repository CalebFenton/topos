use std::io::Write as _;

use clap::Args;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use topos_api::{Answer, Call, Client, ClientError, Method, Page, Ref, Request, Response};

use crate::connection::Connection;
use crate::failure::{Failure, Kind};
use crate::output::{self, Text, note, without_nulls};

// The root help names these; the others only point there (`parse::footer`).
#[derive(Args)]
pub struct Options {
    /// Print JSON.
    #[arg(short, long, global = true, hide = true)]
    json: bool,
    /// Print only these fields, as JSON.
    #[arg(long, global = true, hide = true, value_name = "NAMES", value_parser = lower_case)]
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
}

#[expect(clippy::unnecessary_wraps, reason = "clap asks for a result")]
fn lower_case(names: &str) -> Result<String, std::convert::Infallible> {
    Ok(names.to_lowercase())
}

impl Options {
    pub fn json(&self) -> bool {
        self.json || self.fields.is_some()
    }
}

pub struct Topos {
    connection: Connection,
    client: Client,
    options: Options,
}

pub type Done = Result<(), Failure>;

impl Topos {
    pub fn new(options: Options) -> Result<Self, Failure> {
        let connection = Connection::find()?;
        let client = Client::new(&connection.server, Some(connection.token.clone()));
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

    pub fn fields(&self) -> Option<&str> {
        self.options.fields.as_deref()
    }

    pub fn json(&self) -> bool {
        self.options.json()
    }

    pub fn dry_run(&self) -> bool {
        self.options.dry_run
    }

    /// Prints what a read or a write answers.
    pub async fn show<T: DeserializeOwned + Text>(&self, call: Call<T>) -> Done {
        let answer = self.answer(call).await?;
        self.print(answer, T::text);
        Ok(())
    }

    /// Prints one object with everything.
    pub async fn view<T: DeserializeOwned + Text>(&self, call: Call<T>) -> Done {
        let answer = self.answer(call).await?;
        self.print(answer, T::whole);
        Ok(())
    }

    /// Sends a write that answers nothing, and says what it did: `Deleted label bug.`
    pub async fn done(&self, call: Call<()>, did: &str, what: &str, name: &str) -> Done {
        self.answer(call).await?;
        if !self.json() {
            output::line(&format!("{did} {what} {name}."));
            return Ok(());
        }
        let mut done = json!({ did.to_lowercase(): true, what: name });
        self.mark(&mut done);
        output::line(&done.to_string());
        Ok(())
    }

    pub async fn list<T: DeserializeOwned + Text>(&self, call: Call<Page<T>>, all: bool) -> Done {
        let first = call.path.clone();
        let mut call = call;
        let mut items = Vec::new();
        loop {
            let mut answer = self.answer(call.clone()).await?;
            let cursor = answer.value["next_cursor"].as_str().map(str::to_owned);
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

    pub async fn copy<T>(&self, call: &Call<T>) -> Done {
        self.print_all(self.client.open(call).await?).await
    }

    async fn print_all(&self, mut answer: Response) -> Done {
        let broke_off = |error: &dyn std::fmt::Display| {
            let why = "The answer broke off, and what was printed is not whole";
            Failure::new(Kind::Error, format!("{why}: {error}."))
        };
        let mut out = std::io::stdout().lock();
        while let Some(piece) = answer.chunk().await.map_err(|e| broke_off(&e))? {
            output::written(out.write_all(&piece));
        }
        output::written(out.flush());
        Ok(())
    }

    /// Without what the options say; for a request that is a step of a command.
    pub async fn send<T: DeserializeOwned>(&self, call: &Call<T>) -> Result<T, ClientError> {
        self.client.send(call).await
    }

    pub async fn answer<T>(&self, mut call: Call<T>) -> Result<Answer<Value>, Failure> {
        if let Some(fields) = &self.options.fields {
            call = call.query(&json!({ "fields": fields }));
        }
        let writes = call.method != Method::Get;
        let dry = writes && self.dry_run();
        if dry {
            call = call.query(&json!({ "dry_run": true }));
        } else if self.options.idempotency_key.is_some() {
            call.key = self.key();
        }
        let answer = self.client.answer(&call).await;
        let mut answer = answer.map_err(|error| {
            let mut failure = Failure::from(error);
            failure.retry_key = failure.retry_key.filter(|_| !dry);
            failure
        })?;
        if writes {
            self.mark(&mut answer.value);
        }
        Ok(answer)
    }

    /// Says beside the result of a write that it was not saved.
    fn mark(&self, value: &mut Value) {
        if !self.dry_run() {
            return;
        }
        match value.as_object_mut() {
            Some(object) if self.json() => _ = object.insert("dry_run".to_owned(), true.into()),
            _ if self.json() => {}
            _ => note("Dry run: the server checked this and saved nothing."),
        }
    }

    /// Prints what the command made itself, which no answer of the server has picked `fields` of.
    pub fn say<T: Serialize + DeserializeOwned + Text>(&self, value: &T) {
        let mut value = json!(value);
        if let Some(fields) = self.fields() {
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
        let answer = Answer {
            value,
            seq: None,
            replayed: false,
        };
        self.print(answer, T::text);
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
        call: Call<T>,
        again: bool,
        read: Option<fn(&Ref) -> Call<T>>,
    ) -> Done {
        let call = if again || call.key.is_some() {
            call
        } else {
            let key = same_command(&call, []);
            call.key(key)
        };
        let mut answer = self.answer(call).await?;
        if answer.replayed {
            if !self.json() {
                note("This was created before, within a day. Add --new to make another.");
            }
            // Stored replay answers include `id` unless `--fields` omitted it.
            if let (Some(read), Some(id)) = (read, answer.value["id"].as_str()) {
                answer.value = self.answer(read(&id.into())).await?.value;
            }
        }
        self.print(answer, T::text);
        Ok(())
    }
}

/// Deterministic idempotency key hashed from the request path, body, and extra
/// inputs (such as attached files).
pub fn same_command<'a>(call: &Request, beside: impl IntoIterator<Item = &'a [u8]>) -> String {
    let body = call.body.as_ref().map(ToString::to_string);
    let mut hash = Sha256::new();
    hash.update(format!("{} {}", call.path, body.unwrap_or_default()));
    for part in beside {
        // Hash each part to a fixed 32-byte digest to prevent boundary ambiguity.
        hash.update(Sha256::digest(part));
    }
    format!("cli-{}", hex(&hash.finalize()[..16]))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02x}").expect("writing to a string");
        hex
    })
}
