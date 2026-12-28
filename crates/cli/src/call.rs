use clap::Args;
use serde_json::{Value, json};
use topos_api::{Client, Problem, ProblemType};

use crate::failure::{Failure, Kind};
use crate::input;
use crate::mcp::operation::{self, Answered, Operation};
use crate::mcp::{caller, document};
use crate::output::{line, note, without_nulls};
use crate::token::made_by_a_person;
use crate::topos::{Done, Topos};

/// Operations that nothing brings back; their commands ask for `--yes` too.
const FOR_GOOD: [&str; 7] = [
    "deleteLabel",
    "deleteMilestone",
    "deleteProject",
    "deleteStatus",
    "deleteView",
    "mergeIssue",
    "removeUser",
];

/// Call an operation of the API by its name, such as one that has no command of its own: favorites,
/// GitHub, invitations. It prints JSON.
#[derive(Args)]
#[command(
    disable_help_flag = true,
    override_usage = "toposctl call --list\n       toposctl call OPERATION --help\n       toposctl call OPERATION [NAME=VALUE]..."
)]
pub struct Operate {
    /// Name of the operation.
    operation: Option<String>,
    /// Repeat a name for a list; - as VALUE reads stdin.
    #[arg(value_name = "NAME=VALUE", value_parser = pair)]
    arguments: Vec<(String, String)>,
    /// List the operations that your token can call.
    #[arg(long)]
    list: bool,
    /// Needed for what nothing brings back.
    #[arg(short, long)]
    yes: bool,
    /// Print what the operation takes, and an example.
    #[arg(short, long)]
    help: bool,
}

fn pair(text: &str) -> Result<(String, String), String> {
    let (name, value) = text.split_once('=').ok_or("is not NAME=VALUE")?;
    Ok((name.to_owned(), input::text(value)?))
}

impl Operate {
    /// `call --help` has no operation to ask the server about.
    pub fn asks_for_itself(&self) -> bool {
        self.help && self.operation.is_none()
    }

    pub async fn run(self, topos: &Topos) -> Done {
        let Some(name) = self.operation.as_deref().filter(|_| !self.list) else {
            list(&allowed(topos.client()).await?);
            return Ok(());
        };
        let all = operation::all(&document(topos.client()).await?, &[]);
        let Some(operation) = all.into_iter().find(|known| known.name == *name) else {
            return Err(self.unknown(topos, name).await);
        };
        if self.help {
            line(&operation.usage());
            return Ok(());
        }
        let mut arguments = operation.arguments(self.arguments);
        if let Some(fields) = topos.fields() {
            arguments.insert("fields".to_owned(), fields.into());
        }
        let dry = topos.dry_run();
        if dry && !operation.can_be_dry() {
            let why = format!("{name} does not take --dry-run.");
            return Err(Failure::usage(why));
        }
        if FOR_GOOD.contains(&name) && !self.yes && !dry {
            let what = format!("{name}: nothing brings this back.");
            let ask = "Pass --yes only if you were asked to do this.";
            return Err(Failure::usage(format!("{what} {ask}")));
        }
        if dry {
            arguments.insert("dryRun".to_owned(), true.into());
        }
        let key = topos.key().filter(|_| !dry);
        let answered = operation.run(topos.client(), arguments, key).await;
        let answer = match answered.map_err(|error| {
            let guessed = Operation::guessed(&error);
            let mut failure = Failure::from(error);
            failure.about = guessed.then(|| operation.usage());
            failure
        })? {
            Answered::File(text) => {
                line(&text);
                return Ok(());
            }
            Answered::Json(answer) => answer,
        };
        let mut value = match answer.value {
            Value::Null => json!({ "done": true }),
            value => without_nulls(value),
        };
        for (name, _) in [("replayed", answer.replayed), ("dryRun", dry)]
            .into_iter()
            .filter(|(_, is)| *is)
        {
            value[name] = true.into();
        }
        line(&value.to_string());
        if dry && !topos.json() {
            note("Dry run: the server checked this and saved nothing.");
        }
        Ok(())
    }

    async fn unknown(&self, topos: &Topos, name: &str) -> Failure {
        if name == "createToken" {
            return made_by_a_person(topos).await;
        }
        let all = match allowed(topos.client()).await {
            Ok(all) => all,
            Err(failure) => return failure,
        };
        let words = words(name);
        let near = |other: &&Operation| {
            let other = other.name.to_lowercase();
            words.iter().any(|word| other.contains(word))
        };
        let near = all.iter().filter(near);
        let candidates = near.map(|other| other.name.clone()).collect();
        let why = format!("No operation \"{name}\". `toposctl call --list` has them all.");
        Failure::new(Kind::NotFound, why).with(candidates, None)
    }
}

/// `deleteIssue` and `delete_issue` as `delete` and `issue`.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    for letter in name.chars() {
        if letter.is_uppercase() || !letter.is_alphanumeric() {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut().filter(|_| letter.is_alphanumeric()) {
            word.extend(letter.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

async fn allowed(client: &Client) -> Result<Vec<Operation>, Failure> {
    let mut all = operation::all(&document(client).await?, &caller(client).await);
    all.retain(|operation| operation.allowed);
    if all.is_empty() {
        let none = Problem::new(ProblemType::Forbidden, "This token can call no operation.");
        return Err(none.into());
    }
    Ok(all)
}

fn list(all: &[Operation]) {
    let mut lines = vec!["toposctl call OPERATION --help says what it takes.".to_owned()];
    // The first sentence is enough to choose by.
    lines.extend(all.iter().map(|operation| {
        let about = operation.summary();
        let first = about
            .split_once(". ")
            .map_or(about.as_str(), |(first, _)| first);
        format!("{}  {}", operation.name, first.trim_end_matches('.'))
    }));
    line(&lines.join("\n"));
}
