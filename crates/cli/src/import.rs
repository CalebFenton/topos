use std::collections::HashMap;
use std::io::Read as _;

use clap::Args;
use serde::Serialize;
use topos_api::{ClientError, Field, Imported, Ref};

use crate::topos::{Done, Topos};

/// Add the objects of an export to the workspace. What is there already stays as it is. Needs a
/// token of an admin.
#[derive(Args)]
pub struct Import {
    /// NDJSON of `toposctl export`, scripts/from-linear or scripts/from-plane; - reads stdin.
    #[arg(value_name = "FILE", value_parser = read)]
    file: topos_api::Import,
    /// Who an address is here; repeatable.
    #[arg(long = "as", value_name = "EMAIL=USER", value_parser = same_person)]
    people: Vec<(String, Ref)>,
}

// Per-request batch caps to stay within the server's 30 s timeout and limit write contention.
const OBJECTS: usize = 250;
const BYTES: usize = 1 << 20;

impl Import {
    pub async fn run(self, topos: &Topos) -> Done {
        let mut all = self.file;
        rename(&mut all, &self.people.into_iter().collect());
        parents_first(&mut all);
        let mut total = Imported::default();
        for part in split(all) {
            let done = topos.send(&part.send()).await;
            let done = done.map_err(|error| with_keys(error, &part))?;
            total.created += done.created;
            total.unchanged += done.unchanged;
            total.left_out.extend(done.left_out);
        }
        topos.say(&total);
        Ok(())
    }
}

impl crate::output::Text for Imported {
    fn text(&self) -> String {
        let Self {
            created,
            unchanged,
            left_out,
        } = self;
        let mut text = format!("{created} created, {unchanged} here already");
        if !left_out.is_empty() {
            text = format!("{text}\nLeft out:\n  {}", left_out.join("\n  "));
        }
        if *created > 0 {
            text += "\nSearch finds new issues by their words now, and by their meaning \
                     later: 1,000 issues take the server 1 to 10 minutes.";
        }
        text
    }
}

fn read(path: &str) -> Result<topos_api::Import, String> {
    let text = if path == "-" {
        let mut text = String::new();
        let read = std::io::stdin().read_to_string(&mut text);
        read.map(|_| text)
    } else {
        std::fs::read_to_string(path)
    };
    let text = text.map_err(|error| format!("cannot be read: {error}"))?;
    let mut all = topos_api::Import::default();
    for (line, place) in text.lines().zip(1..) {
        let line = serde_json::from_str(line)
            .map_err(|error| format!("is not an export: line {place}: {error}"))?;
        let topos_api::Import {
            users,
            teams,
            labels,
            projects,
            issues,
            relations,
            links,
            comments,
            views,
        } = line;
        all.users.extend(users);
        all.teams.extend(teams);
        all.labels.extend(labels);
        all.projects.extend(projects);
        all.issues.extend(issues);
        all.relations.extend(relations);
        all.links.extend(links);
        all.comments.extend(comments);
        all.views.extend(views);
    }
    Ok(all)
}

fn same_person(text: &str) -> Result<(String, Ref), String> {
    let (email, user) = text.split_once('=').ok_or("is not EMAIL=USER")?;
    Ok((email.to_lowercase(), user.into()))
}

fn rename(all: &mut topos_api::Import, people: &HashMap<String, Ref>) {
    let known = |email: &str| people.get(&email.to_lowercase());
    all.users
        .retain(|user| known(user.email.as_str()).is_none());
    let issues = all.issues.iter_mut().flat_map(|line| {
        let assignee = line.issue.assignee.0.iter_mut().flatten();
        assignee.chain(&mut line.author.user.0)
    });
    let projects = all.projects.iter_mut().flat_map(|line| {
        let lead = line.project.lead.0.iter_mut().flatten();
        lead.chain(&mut line.author.user.0)
    });
    let links = all.links.iter_mut().map(|line| &mut line.author);
    let comments = all.comments.iter_mut().map(|line| &mut line.author);
    let parts = links.chain(comments).flat_map(|author| &mut author.user.0);
    for user in issues.chain(projects).chain(parts) {
        if let Some(here) = known(user.as_str()) {
            *user = here.clone();
        }
    }
}

/// Sorts issues so parents precede sub-issues, as the server requires.
fn parents_first(all: &mut topos_api::Import) {
    let keys = all.issues.iter().map(topos_api::ImportIssue::key);
    let parents = all.issues.iter().map(|line| match &line.issue.parent {
        Field(Some(Some(parent))) => Some(parent.as_str().to_uppercase()),
        _ => None,
    });
    let parents: HashMap<_, _> = keys.zip(parents).collect();
    let above = |key: &String| parents.get(key)?.clone();
    // Bound depth to `parents.len()` so cyclic parent chains terminate for the server to reject.
    let chain = |key| std::iter::successors(above(&key), above).take(parents.len());
    all.issues
        .sort_by_cached_key(|line| chain(line.key()).count());
}

fn split(all: topos_api::Import) -> Vec<topos_api::Import> {
    let topos_api::Import {
        users,
        teams,
        labels,
        projects,
        issues,
        relations,
        links,
        comments,
        views,
    } = all;
    let mut parts = Parts::default();
    parts.put(users, |part| &mut part.users);
    parts.put(teams, |part| &mut part.teams);
    parts.put(labels, |part| &mut part.labels);
    parts.put(projects, |part| &mut part.projects);
    parts.put(issues, |part| &mut part.issues);
    parts.put(relations, |part| &mut part.relations);
    parts.put(links, |part| &mut part.links);
    parts.put(comments, |part| &mut part.comments);
    parts.put(views, |part| &mut part.views);
    parts.all
}

#[derive(Default)]
struct Parts {
    all: Vec<topos_api::Import>,
    // Count and byte size of the last batch in `all`.
    objects: usize,
    bytes: usize,
}

impl Parts {
    fn put<T: Serialize>(
        &mut self,
        objects: Vec<T>,
        list: fn(&mut topos_api::Import) -> &mut Vec<T>,
    ) {
        for object in objects {
            let bytes = serde_json::json!(object).to_string().len();
            let full = self.objects == OBJECTS || self.bytes + bytes > BYTES;
            if full || self.all.is_empty() {
                self.all.push(topos_api::Import::default());
                (self.objects, self.bytes) = (0, 0);
            }
            self.objects += 1;
            self.bytes += bytes;
            list(self.all.last_mut().expect("one was pushed")).push(object);
        }
    }
}

/// Rewrites batch indices in server validation errors (such as `issues[12]`) to
/// object keys.
fn with_keys(error: ClientError, part: &topos_api::Import) -> ClientError {
    let ClientError::Refused(mut problem) = error else {
        return error;
    };
    for error in &mut problem.errors {
        let place = error.field.split_once('[');
        let place = place.and_then(|(list, rest)| Some((list, rest.split_once(']')?)));
        let Some((list, (place, rest))) = place else {
            continue;
        };
        let at: usize = place.parse().unwrap_or(usize::MAX);
        let name = match list {
            "teams" => part.teams.get(at).map(|line| line.key.as_str().to_owned()),
            "projects" => {
                let line = part.projects.get(at);
                line.map(|line| line.project.name.as_str().to_owned())
            }
            "issues" => part.issues.get(at).map(topos_api::ImportIssue::key),
            "relations" => part
                .relations
                .get(at)
                .map(|line| format!("{} {}", line.issue, line.other)),
            "links" => part.links.get(at).map(|line| line.issue.to_string()),
            "comments" => part.comments.get(at).map(|line| line.issue.to_string()),
            _ => None,
        };
        if let Some(name) = name {
            error.field = format!("{list}[{name}]{rest}");
        }
    }
    ClientError::Refused(problem)
}
