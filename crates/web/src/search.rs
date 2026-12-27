use std::time::Duration;

use dioxus::prelude::*;
use topos_api::{Found, IssueId, IssueRow, MatchedIn, SearchQuery};
use topos_replica::Replica;

use crate::call::use_calls;
use crate::chooser::{Choice, Mark};
use crate::platform;
use crate::session::Workspace;

/// Minimum query length before hitting server search.
const SHORTEST: usize = 3;
/// Debounce delay before querying the server.
const REST: Duration = Duration::from_millis(250);

/// `(query, results)`; `None` indicates the search request failed.
type Answer = (String, Option<Vec<Found>>);

#[derive(Clone, Copy, PartialEq)]
pub struct Search {
    workspace: Workspace,
    words: Signal<String>,
    answer: Resource<Answer>,
}

pub fn use_search() -> Search {
    let workspace: Workspace = use_context();
    let calls = use_calls();
    let words = use_signal(String::new);
    // `use_resource` cancels any in-flight debounce or request when `words` changes.
    let answer = use_resource(move || {
        let words = words();
        async move {
            if words.chars().count() < SHORTEST {
                return (words, Some(Vec::new()));
            }
            platform::pause(REST).await;
            let query = SearchQuery {
                q: words.chars().take(Found::LONGEST).collect(),
                ..SearchQuery::default()
            };
            // Single attempt; on failure `Chooser` reports that only local keys and titles were searched.
            let found = calls.ask(Found::search(&query)).await;
            (words, found.ok().map(|page| page.items))
        }
    });
    Search {
        workspace,
        words,
        answer,
    }
}

impl Search {
    pub fn typed(mut self, words: &str) {
        let words = words.trim();
        if *self.words.peek() != words {
            self.words.set(words.to_owned());
        }
    }

    pub fn is_waiting(self) -> bool {
        let answer = self.answer.read();
        answer
            .as_ref()
            .is_none_or(|(asked, _)| *asked != *self.words.read())
    }

    pub fn failed(self) -> bool {
        !self.is_waiting() && matches!(*self.answer.read(), Some((_, None)))
    }

    pub fn find(self, words: &str) -> Vec<Choice<IssueId>> {
        self.find_beside(words, false)
    }

    /// Appends server hits after local matches so the highlighted item does not jump before Enter.
    ///
    /// Hits by meaning are there for a phrase that nothing else matches: `has_match`
    /// says that the caller has a match of its own.
    pub fn find_beside(self, words: &str, has_match: bool) -> Vec<Choice<IssueId>> {
        let replica = self.workspace.replica.peek();
        let known = replica.find(words, 20).into_iter();
        let known = known.filter_map(|issue| replica.issue(issue));
        let mut found: Vec<_> = known.map(|row| choice(&replica, row, None)).collect();
        let is_phrase = words.split_whitespace().nth(1).is_some();
        let by_meaning = is_phrase && !has_match && found.is_empty();
        if let Some((asked, Some(more))) = &*self.answer.read()
            && asked == words.trim()
        {
            for one in more {
                if one.matched_in == MatchedIn::Meaning && !by_meaning {
                    continue;
                }
                let is_new = found.iter().all(|choice| choice.value != one.id);
                if let Some(row) = replica.issue(one.id).filter(|_| is_new) {
                    found.push(choice(&replica, row, why(one)));
                }
            }
        }
        if found.is_empty() {
            // Subscribe to `replica` only when empty so a newly synced issue appears without re-searching on every tick.
            _ = self.workspace.replica.read();
        }
        found
    }
}

fn choice(replica: &Replica, row: &IssueRow, why: Option<String>) -> Choice<IssueId> {
    let status = replica.names().status_of(row.status_id);
    Choice {
        value: row.id,
        name: row.title.clone(),
        detail: replica.key_of(row),
        why,
        mark: status.map_or(Mark::None, |status| {
            Mark::Status(status.category, status.color.clone())
        }),
        now: false,
    }
}

fn why(found: &Found) -> Option<String> {
    let snippet = found.snippet.as_deref();
    match found.matched_in {
        MatchedIn::Key | MatchedIn::Title => None,
        MatchedIn::Description => snippet.map(str::to_owned),
        MatchedIn::Comment => snippet.map(|text| format!("Comment: {text}")),
        MatchedIn::Meaning => {
            Some(snippet.map_or("Similar".to_owned(), |text| format!("Similar: {text}")))
        }
    }
}
