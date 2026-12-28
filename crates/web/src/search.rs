use std::time::Duration;

use dioxus::prelude::*;
use topos_api::replica::Replica;
use topos_api::{CommentId, IssueId, IssueRow, MatchedIn, SearchQuery, SearchResult};

use crate::api::use_form_request;
use crate::chooser::{Choice, Mark};
use crate::platform;
use crate::session::Workspace;

/// Minimum query length before hitting server search.
const SHORTEST: usize = 3;
/// Debounce delay before querying the server.
const REST: Duration = Duration::from_millis(250);

/// The query and its results; `None` indicates the search request failed.
type Answer = (SearchQuery, Option<Vec<SearchResult>>);

/// A server search that follows what a person types.
#[derive(Clone, Copy, PartialEq)]
pub struct Asked {
    query: Memo<Option<SearchQuery>>,
    answer: Resource<Option<Answer>>,
}

pub fn use_asked(query: impl FnMut() -> Option<SearchQuery> + 'static) -> Asked {
    let form = use_form_request();
    let query = use_memo(query);
    // `use_resource` cancels any in-flight debounce or request when `query` changes.
    let answer = use_resource(move || {
        let query = query();
        async move {
            let query = query?;
            platform::pause(REST).await;
            // Single attempt: the next key asks again, and each caller says what a failure leaves out.
            let found = form.ask(SearchResult::search(&query)).await;
            Some((query, found.ok().map(|page| page.items)))
        }
    });
    Asked { query, answer }
}

impl Asked {
    pub fn query(self) -> Option<SearchQuery> {
        self.query.read().clone()
    }

    pub fn is_waiting(self) -> bool {
        let query = self.query.read();
        let answer = self.answer.read();
        let answered = answer.as_ref().and_then(Option::as_ref);
        query.is_some() && answered.map(|(asked, _)| asked) != query.as_ref()
    }

    pub fn failed(self) -> bool {
        !self.is_waiting() && matches!(*self.answer.read(), Some(Some((_, None))))
    }

    /// The last results, which stay while a changed query waits for its own, so that a page
    /// that shows them does not blink at each key.
    pub fn last(self) -> Option<Vec<SearchResult>> {
        match &*self.answer.read() {
            Some(Some((_, found))) => found.clone(),
            _ => None,
        }
    }
}

/// Text for `SearchQuery::q`; `None` when it is too short to search for.
pub fn searchable(text: &str) -> Option<String> {
    let text = text.trim();
    let is_long_enough = text.chars().nth(SHORTEST - 1).is_some();
    is_long_enough.then(|| text.chars().take(SearchResult::LONGEST).collect())
}

/// An issue that a search found, and the comment that it matched in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub issue: IssueId,
    pub comment: Option<CommentId>,
}

impl From<&SearchResult> for Hit {
    fn from(found: &SearchResult) -> Self {
        Self {
            issue: found.id,
            comment: found.comment,
        }
    }
}

/// As many as the local titles show, so that those alone cannot fill the answer.
const MOST: u32 = 20;
/// Issues by meaning in a palette: there is always a nearest one, however far it is.
const BY_MEANING: usize = 5;

#[derive(Clone, Copy, PartialEq)]
pub struct Search {
    workspace: Workspace,
    words: Signal<String>,
    asked: Asked,
}

pub fn use_search() -> Search {
    let words = use_signal(String::new);
    let asked = use_asked(move || {
        Some(SearchQuery {
            query: searchable(&words.read())?,
            limit: Some(MOST),
            ..SearchQuery::default()
        })
    });
    Search {
        workspace: use_context(),
        words,
        asked,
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
        self.asked.is_waiting()
    }

    /// On failure `Chooser` reports that only local keys and titles were searched.
    pub fn failed(self) -> bool {
        self.asked.failed()
    }

    /// Appends server hits after local matches so the highlighted item does not jump before
    /// Enter: those by words first, then those by meaning.
    pub fn find(self, words: &str) -> Vec<Choice<Hit>> {
        let replica = self.workspace.replica.peek();
        let known = replica.find(words, 20).into_iter();
        let known = known.filter_map(|issue| {
            let hit = Hit {
                issue,
                comment: None,
            };
            Some(choice(&replica, replica.issue(issue)?, hit, None))
        });
        let mut found: Vec<_> = known.collect();
        // Results of earlier words are left out: Enter must not open what no longer matches.
        if !self.is_waiting()
            && let Some(more) = self.asked.last()
        {
            let is_new =
                |one: &&SearchResult| found.iter().all(|choice| choice.value.issue != one.id);
            let (near, named): (Vec<_>, Vec<_>) = more
                .iter()
                .filter(is_new)
                .partition(|one| one.matched_in == MatchedIn::Semantic);
            let shown = |one: &SearchResult| {
                let row = replica.issue(one.id)?;
                Some(choice(&replica, row, one.into(), why(one)))
            };
            found.extend(named.into_iter().filter_map(shown));
            found.extend(near.into_iter().filter_map(shown).take(BY_MEANING));
        }
        if found.is_empty() {
            // Subscribe to `replica` only when empty so a newly synced issue appears without re-searching on every tick.
            _ = self.workspace.replica.read();
        }
        found
    }
}

fn choice(replica: &Replica, row: &IssueRow, hit: Hit, why: Option<String>) -> Choice<Hit> {
    let status = replica.names().status_of(row.status_id);
    Choice {
        value: hit,
        name: row.title.clone(),
        detail: replica.key_of(row),
        why,
        mark: status.map_or(Mark::None, |status| {
            Mark::Status(status.category, status.color.clone())
        }),
        now: false,
    }
}

/// The text that matched, unless the title says it already.
pub fn excerpt(found: &SearchResult) -> Option<String> {
    let snippet = found.snippet.as_deref()?;
    match found.matched_in {
        MatchedIn::Key | MatchedIn::Title => None,
        _ if found.comment.is_some() => Some(format!("Comment: {snippet}")),
        _ => Some(snippet.to_owned()),
    }
}

/// `excerpt`, which also tells a match by meaning from one by words.
pub fn why(found: &SearchResult) -> Option<String> {
    let excerpt = excerpt(found);
    if found.matched_in == MatchedIn::Semantic {
        return Some(excerpt.map_or("Similar".to_owned(), |text| format!("Similar: {text}")));
    }
    excerpt
}
