use std::cmp::Reverse;
use std::iter;
use std::rc::Rc;

use dioxus::prelude::*;
use topos_api::{Favorite, IssueId, IssuePatch, Layout, Ref};

use crate::chooser::{At, Choice, Chooser, Mark};
use crate::find::{Query, ranked};
use crate::keys::{BINDINGS, Binding, Command, Group, Place, shown};
use crate::overlay::Commands;
use crate::picker::Field;
use crate::places;
use crate::platform;
use crate::route::Route;
use crate::search::{Hit, use_search};
use crate::session::Workspace;

/// Matches above the issues; the rest are too weak to scroll to.
const MOST: usize = 30;

/// Where the browser keeps the commands run last, the latest first.
const RECENT: &str = "recent-commands";
const REMEMBERED: usize = 8;

/// Values that a query sets directly on the current issue or the selected ones.
const VALUES: [(Field, &str); 4] = [
    (Field::Status, "Change status to"),
    (Field::Priority, "Set priority to"),
    (Field::Assignee, "Assign to"),
    (Field::Labels, "Toggle label"),
];

#[derive(Clone, Debug, PartialEq)]
enum Found {
    Command(Command),
    Change(Box<IssuePatch>),
    Place(Route),
    Issue(Hit),
}

#[derive(PartialEq)]
struct Line {
    choice: Choice<Found>,
    /// What a query is matched against, the title first.
    phrases: Vec<String>,
    /// The value that a pick sets at once. A query must name it, since a loose
    /// match would let a search for an issue change the current one.
    value: Option<String>,
    keys: &'static [&'static str],
    boost: i32,
}

impl Line {
    fn score(&self, query: &Query, words: &str) -> Option<i32> {
        if self.value.as_ref().is_some_and(|value| !query.names(value)) {
            return None;
        }
        let score = query.score(self.phrases.iter().map(String::as_str));
        let is_key = self.keys.contains(&words);
        let score = if is_key { score.or(Some(0)) } else { score };
        Some(score? + self.boost + if is_key { 300 } else { 0 })
    }
}

#[component]
pub fn Palette() -> Element {
    let commands: Commands = use_context();
    let workspace: Workspace = use_context();
    let search = use_search();
    // What was current when the palette opened stays the target.
    let targets = use_hook(|| Rc::new(commands.targets()));
    let here = use_hook(|| Rc::new(commands_here(&commands, workspace, &targets)));
    let values = use_hook(|| Rc::new(values_of(workspace, &targets)));
    let named = use_memo(move || Rc::new(places_of(workspace)));
    let target = use_hook(|| target(workspace, &targets));
    rsx! {
        Chooser {
            title: "Search or run a command",
            target,
            at: At::Middle,
            search,
            find: move |words: String| {
                let query = Query::new(&words);
                if query.is_blank() {
                    return here.iter().map(|line| line.choice.clone()).collect();
                }
                let named = named();
                let typed = words.trim().to_lowercase();
                let lines = here.iter().chain(values.iter()).chain(named.iter());
                let lines = ranked(lines, |line| line.score(&query, &typed)).into_iter();
                let mut found: Vec<_> = lines.take(MOST).map(|line| line.choice.clone()).collect();
                let issues = search.find(&words).into_iter();
                found.extend(issues.map(|choice| choice.with(Found::Issue)));
                found
            },
            onpick: move |found| {
                commands.close();
                match found {
                    Found::Command(command) => {
                        remember(command);
                        commands.run_below(command);
                    }
                    Found::Change(patch) => {
                        if commands.place() == Place::List {
                            let mut browse = commands.browse;
                            browse.write().changed(&targets);
                        }
                        workspace.edit(&targets, &patch);
                    }
                    Found::Place(route) => {
                        navigator().push(route);
                    }
                    Found::Issue(Hit { issue, comment }) => {
                        if let Some(row) = workspace.replica.peek().issue(issue) {
                            navigator().push(workspace.route_at(row, comment));
                        }
                    }
                }
            },
            onclose: move |()| commands.close(),
        }
    }
}

fn target(workspace: Workspace, targets: &[IssueId]) -> Option<String> {
    let replica = workspace.replica.peek();
    match *targets {
        [] => None,
        [issue] => {
            let row = replica.issue(issue)?;
            Some(format!("{} {}", replica.key_of(row), row.title))
        }
        _ => Some(format!("{} issues", targets.len())),
    }
}

fn recent() -> Vec<String> {
    let stored = platform::stored(RECENT).unwrap_or_default();
    stored.split_whitespace().map(str::to_owned).collect()
}

fn remember(command: Command) {
    let name = format!("{command:?}");
    let others = recent().into_iter().filter(|other| *other != name);
    let names: Vec<_> = iter::once(name.clone()).chain(others).collect();
    platform::store(RECENT, &names[..names.len().min(REMEMBERED)].join(" "));
}

fn places_of(workspace: Workspace) -> Vec<Line> {
    let replica = workspace.replica.read();
    let named = places::named(replica.names()).into_iter();
    let line = |place: places::Named| Line {
        phrases: vec![place.name.clone(), place.what.clone()],
        choice: plain(Found::Place(place.route), place.name, place.what),
        value: None,
        keys: &[],
        boost: 0,
    };
    named.map(line).collect()
}

fn values_of(workspace: Workspace, targets: &[IssueId]) -> Vec<Line> {
    if targets.is_empty() {
        return Vec::new();
    }
    let replica = workspace.replica.peek();
    let lines = VALUES.into_iter().flat_map(|(field, verb)| {
        let choices = field.choices(&replica, targets).into_iter();
        choices.map(move |choice| {
            let value = Some(format!("{} {}", choice.name, choice.detail));
            let title = format!("{verb} {}", choice.name);
            let mut phrases = vec![choice.name.clone(), title.clone()];
            if !choice.detail.is_empty() {
                phrases.push(format!("{verb} {}", choice.detail));
            }
            let choice = choice.with(|patch| Found::Change(Box::new(patch)));
            Line {
                choice: Choice {
                    name: title,
                    ..choice
                },
                phrases,
                value,
                keys: &[],
                boost: ON_ISSUE,
            }
        })
    });
    lines.collect()
}

/// What acts on the current issue is likelier meant than what does not.
const ON_ISSUE: i32 = 20;

fn commands_here(commands: &Commands, workspace: Workspace, targets: &[IssueId]) -> Vec<Line> {
    let place = commands.place();
    let recent = recent();
    let here = BINDINGS.iter().filter(|binding| {
        binding.places.contains(&place)
            && !binding.repeats
            && is_offered(binding, commands, workspace, targets)
    });
    let line = |binding: &Binding| {
        let command = binding.command;
        let title = binding.title_on;
        let title = title.filter(|_| is_on(command, commands, workspace));
        let title = title.unwrap_or(binding.title);
        let keys = binding.keys.first().map_or_default(|key| shown(key));
        let name = format!("{command:?}");
        // 15 for the command run last, and less for each one before it.
        let mut lately = recent.iter().zip((1..16).rev().step_by(2));
        let lately = lately.find(|(other, _)| **other == name);
        let lately = lately.map(|(_, boost)| boost);
        let on_issue = if binding.group == Group::Issue {
            ON_ISSUE
        } else {
            0
        };
        // The title in force first; the other one still finds the command.
        let others = binding.phrases().filter(|phrase| *phrase != title);
        let line = Line {
            choice: plain(Found::Command(command), title.to_owned(), keys),
            phrases: iter::once(title).chain(others).map(str::to_owned).collect(),
            value: None,
            keys: binding.keys,
            boost: on_issue + lately.unwrap_or(0),
        };
        ((Reverse(lately), binding.group), line)
    };
    let mut lines: Vec<_> = here.map(line).collect();
    lines.sort_by_key(|(order, _)| *order);
    lines.into_iter().map(|(_, line)| line).collect()
}

fn is_offered(
    binding: &Binding,
    commands: &Commands,
    workspace: Workspace,
    targets: &[IssueId],
) -> bool {
    match binding.command {
        // Of use only from the keyboard.
        Command::Palette | Command::First | Command::Last | Command::Dismiss => false,
        Command::PushLeft | Command::PushRight => !targets.is_empty() && is_board(commands),
        Command::Project => places::leads_to(Command::Project, workspace).is_some(),
        _ => binding.group != Group::Issue || !targets.is_empty(),
    }
}

fn is_board(commands: &Commands) -> bool {
    commands.browse.peek().list().listing.layout == Layout::Board
}

/// Whether the second title of the command is the one that applies.
fn is_on(command: Command, commands: &Commands, workspace: Workspace) -> bool {
    let replica = workspace.replica.peek();
    let names = replica.names();
    match command {
        Command::SwitchLayout => is_board(commands),
        Command::ToggleRead => commands.current().is_some_and(|issue| {
            let told = replica.inbox();
            told.iter().any(|told| told.issue == issue && !told.waits)
        }),
        Command::MarkRead => {
            let row = commands.current().and_then(|issue| replica.issue(issue));
            row.is_some_and(|row| row.is_read() && row.read.read_by_user_id == names.me)
        }
        Command::Follow => {
            let me = names.me.and_then(|me| names.user_of(me));
            let details = commands.details();
            me.zip(details).is_some_and(|(me, details)| {
                let followers = details.followers.try_peek();
                followers.is_ok_and(|followers| followers.contains(&me.username))
            })
        }
        Command::Favorite => {
            let favorite = match router().current() {
                Route::ProjectPage { project, .. } => {
                    let project = names.project(&Ref::from(project)).ok();
                    project.map(|project| Favorite::project(project.id))
                }
                _ => commands.current().map(Favorite::issue),
            };
            favorite.is_some_and(|favorite| replica.favorites().contains(&favorite))
        }
        _ => false,
    }
}

fn plain(value: Found, name: String, detail: String) -> Choice<Found> {
    Choice {
        value,
        name,
        detail,
        why: None,
        mark: Mark::None,
        now: false,
    }
}
