//! The words of a list's filter match titles only. This finds the issues that have them in a
//! description or a comment, or that mean the same, for a group below the list's own rows.

use topos_api::filter::Test;
use topos_api::replica::{Group, List, Replica, Row};
use topos_api::{Category, Color, Filter, IssueRow, MatchedIn, SearchQuery, SearchResult};

use crate::lists::words;
use crate::search::searchable;

const NAME: &str = "Related & text matches";
const MOST: u32 = 20;

/// Whether `group` is the one of this module, which is no status.
pub fn is(group: &Group) -> bool {
    group.name == NAME
}

/// Searches for the bare words of `filter`, among the issues that the rest of it matches.
/// `None` without such words, or when they are alternatives (`or`), which a search cannot express.
pub fn query(filter: &str, read: impl Fn(&str) -> Option<Filter>) -> Option<SearchQuery> {
    let (mut q, mut rest) = (Vec::new(), Vec::new());
    let mut term = String::new();
    for word in words(filter) {
        if !term.is_empty() {
            term.push(' ');
        }
        term.push_str(word);
        // A group in brackets can be read only with its last word.
        if let Some(read) = read(&term) {
            let side = if is_words(&read) { &mut q } else { &mut rest };
            side.push(std::mem::take(&mut term));
        }
    }
    if !term.is_empty() {
        return None;
    }
    Some(SearchQuery {
        query: searchable(&q.join(" "))?,
        filter: (!rest.is_empty()).then(|| rest.join(" ")),
        limit: Some(MOST),
    })
}

fn is_words(filter: &Filter) -> bool {
    // `Filter::parse` ends a filter that does not name the trash with a term about it.
    let mut terms = filter.terms.iter().peekable();
    let has_words = terms
        .next_if(|term| !term.negated && matches!(term.test, Test::Title(_)))
        .is_some();
    has_words && terms.all(|term| matches!(term.test, Test::Trashed(_)))
}

/// Which of `found` go below the rows that `own`, the whole filter, matches. `rest` is that
/// filter without its words, read again here because an issue can change after the search.
pub fn beside(
    replica: &Replica,
    asked: &SearchQuery,
    mut found: Vec<SearchResult>,
    own: &Filter,
    rest: &Filter,
) -> Vec<SearchResult> {
    // Quotes ask for exactly these words.
    let is_exact = asked.query.contains('"');
    let matches = |filter: &Filter, row: &IssueRow| {
        let category = |status| {
            let status = replica.names().status_of(status);
            status.map_or(Category::Backlog, |status| status.category)
        };
        let status = |issue| replica.issue(issue).map(|row| row.status_id);
        filter.matches(row, category, status)
    };
    found.retain(|one| {
        let is_wanted = !is_exact || one.matched_in != MatchedIn::Semantic;
        let row = replica.issue(one.id).filter(|_| is_wanted);
        row.is_some_and(|row| matches(rest, row) && !matches(own, row))
    });
    found
}

/// Adds a last group to `list`, so that the keys, the selection and the pointer reach its rows too.
pub fn add(list: &mut List, found: &[SearchResult]) {
    if found.is_empty() {
        return;
    }
    let start = list.rows.len();
    list.rows.push(Row::Heading(list.groups.len()));
    list.rows.extend(found.iter().map(|one| Row::Issue(one.id)));
    list.groups.push(Group {
        name: NAME.to_owned(),
        category: Category::Backlog,
        color: Color(String::new()),
        count: found.len(),
        start,
    });
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use jiff::civil::date;
    use topos_api::filter::Clock;

    use super::*;

    fn asked(filter: &str) -> Option<(String, Option<String>)> {
        let replica = Replica::default();
        let clock = Clock {
            today: date(2026, 12, 27),
            day_start: &|_| Timestamp::UNIX_EPOCH,
        };
        let query = query(filter, |text| replica.filter(text, clock).ok())?;
        Some((query.query, query.filter))
    }

    #[test]
    fn the_words_of_a_filter_are_searched_for_among_what_the_rest_matches() {
        for (filter, q, rest) in [
            ("expired link", "expired link", None),
            (
                "expired priority:high,urgent  link -old",
                "expired link",
                Some("priority:high,urgent -old"),
            ),
            (
                "(priority:high or (blocked:yes due:none)) login",
                "login",
                Some("(priority:high or (blocked:yes due:none))"),
            ),
            (
                "\"by  email\" trashed:no",
                "\"by  email\"",
                Some("trashed:no"),
            ),
        ] {
            let expected = Some((q.to_owned(), rest.map(str::to_owned)));
            assert_eq!(asked(filter), expected, "{filter}");
        }
    }

    #[test]
    fn a_filter_without_words_to_search_for_asks_nothing() {
        for filter in [
            "",
            "ab",
            "priority:high",
            "-login",
            "trashed:no",
            "login or email",
            "priority:high or login",
            "(login email)",
            "status:nothing login",
            "\"no end",
        ] {
            assert_eq!(asked(filter), None, "{filter}");
        }
    }
}
