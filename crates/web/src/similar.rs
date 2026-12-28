//! Issues close in meaning to a draft or to an open issue. The server always finds some, so a
//! person judges them by their titles; no score decides.

use dioxus::prelude::*;
use topos_api::{
    ClientEventKind, IssueId, Ref, RelationType, SearchQuery, SearchResult, SimilarAction,
    SimilarQuery,
};

use crate::commands::{Commands, OpenDialog};
use crate::issue_link::IssueItem;
use crate::search::{Hit, excerpt, searchable, use_asked};
use crate::session::Workspace;
use crate::telemetry;

/// Characters of a draft's description that are searched for along with its title.
const START: usize = 400;

/// What to search for while a person writes an issue; `None` until the title says something.
pub fn draft_query(title: &str, markdown: &str) -> Option<SearchQuery> {
    let title = searchable(title)?;
    let start: String = markdown.chars().take(START).collect();
    Some(SearchQuery {
        query: searchable(&format!("{title}\n{start}"))?,
        limit: Some(5),
        ..SearchQuery::default()
    })
}

#[component]
pub fn SimilarToDraft(
    query: ReadSignal<Option<SearchQuery>>,
    onshow: EventHandler<usize>,
    onopen: EventHandler,
) -> Element {
    let workspace: Workspace = use_context();
    let asked = use_asked(move || query.read().clone());
    let found = use_memo(move || {
        let mut found = asked.last().unwrap_or_default();
        // An issue that the replica does not have shows nothing.
        let replica = workspace.replica.read();
        found.retain(|one| replica.issue(one.id).is_some());
        found
    });
    use_effect(move || onshow.call(found.read().len()));
    if found.read().is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "similar", "aria-label": "Similar issues",
            h3 { "Similar issues" }
            ul {
                for one in found.read().iter() {
                    IssueItem {
                        key: "{one.id}",
                        issue: one.id,
                        comment: one.comment,
                        why: excerpt(one),
                        onopen,
                    }
                }
            }
        }
    }
}

/// More than are shown, because those with a tie to the issue are left out.
const ASKED: u32 = 10;
const SHOWN: usize = 5;

#[component]
pub fn SimilarIssues(issue: IssueId) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let answer = use_resource(move || async move {
        let query = SimilarQuery {
            limit: Some(ASKED),
            ..SimilarQuery::default()
        };
        let call = SearchResult::similar(&Ref::from(issue.to_string()), &query);
        let found = workspace.read(call).await;
        found.map(|page| page.items)
    });
    // Follows the replica, so an issue leaves as soon as it gets a tie or goes to the trash.
    let hits = use_memo(move || {
        let replica = workspace.replica.read();
        let answer = answer.read();
        let Some(own) = replica.issue(issue) else {
            return Vec::new();
        };
        let is_untied = |hit: &Hit| {
            let mut related = own.parts.relations.iter();
            hit.issue != issue
                && own.parent_id != Some(hit.issue)
                && related.all(|(_, other)| *other != hit.issue)
                && replica
                    .issue(hit.issue)
                    .is_some_and(|row| row.parent_id != Some(issue))
        };
        let found = answer.as_ref().and_then(|answer| answer.as_ref().ok());
        let hits = found.into_iter().flatten().map(Hit::from);
        hits.filter(is_untied).take(SHOWN).collect::<Vec<_>>()
    });
    if let Some(Err(error)) = &*answer.read() {
        return rsx! {
            p { class: "failure", role: "alert", "Could not look for similar issues: {error}" }
        };
    }
    if hits.read().is_empty() {
        return rsx! {};
    }
    let tell = move |action| {
        let shown = hits.peek().len();
        telemetry::record(ClientEventKind::Similar { shown, action });
    };
    let relate = move |how: RelationType, other: IssueId| {
        let (named, other) = (issue.to_string().into(), other.to_string().into());
        workspace.change(Some(issue), how.add(&named, &other));
    };
    rsx! {
        section { class: "similar", "aria-label": "Similar issues",
            h2 { "Similar issues" }
            ul {
                for Hit { issue: other, comment } in hits() {
                    IssueItem {
                        key: "{other}",
                        issue: other,
                        comment,
                        onopen: move |()| tell(SimilarAction::Open),
                        button {
                            class: "quiet",
                            title: "Add as related issue",
                            onclick: move |_| {
                                tell(SimilarAction::Related);
                                relate(RelationType::Related, other);
                            },
                            "Related"
                        }
                        button {
                            class: "quiet",
                            title: "Close this issue as a duplicate of that one",
                            onclick: move |_| {
                                tell(SimilarAction::Duplicate);
                                relate(RelationType::DuplicateOf, other);
                            },
                            "Duplicate"
                        }
                        button {
                            class: "quiet",
                            title: "Merge this issue into that one",
                            onclick: move |_| {
                                tell(SimilarAction::Merge);
                                commands.show(OpenDialog::Merge { issue, into: other });
                            },
                            "Merge…"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_searched_for_once_its_title_says_something() {
        let q = |title: &str, markdown: &str| Some(draft_query(title, markdown)?.query);
        assert_eq!(q(" ab ", "A long description"), None);
        assert_eq!(q(" żół ", "").as_deref(), Some("żół"));
        assert_eq!(q("Login", "It fails").as_deref(), Some("Login\nIt fails"));
        let long = q("Login", &"ż".repeat(5_000)).unwrap();
        assert_eq!(long.chars().count(), "Login\n".len() + START);
        let title = q(&"ż".repeat(5_000), "x").unwrap();
        assert_eq!(title.chars().count(), SearchResult::LONGEST);
    }
}
