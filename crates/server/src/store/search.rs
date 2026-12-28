//! Full-text and semantic search. Embedding vectors are computed outside DB
//! transactions via `workspaces_needing_embeddings`, `unembedded`,
//! and `keep_embeddings`.

mod passage;
mod rank;

use jiff::tz::TimeZone;
use sqlx::types::Uuid;
use topos_api::{
    Filter, Issue, IssueId, Names, Ref, SearchPage, SearchQuery, SearchResult, SimilarQuery,
    UnresolvedRef,
};

pub use self::passage::{UnembeddedText, head, keep_embeddings, unembedded};
use self::rank::{Hit, Wanted, rank};
use crate::store::issue::{self, filter};
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Error, names};

#[derive(Clone, Debug)]
pub struct Meaning {
    pub model: &'static str,
    /// L2-normalized 384-dimensional vector matching the `halfvec(384)` column.
    pub vector: Vec<f32>,
}

/// Queries up to this word count rank exact all-word matches first; longer
/// queries rank by semantic similarity plus shared-word overlap.
const NAMES_IT: usize = 3;

/// How many similar issues are listed unless the caller says.
const SIMILAR: u32 = 5;

/// Resolves whether `named` is an actual issue (tokens like `UTF-8` match key syntax).
pub async fn is_issue(tx: &mut Tx, named: &Ref) -> Result<bool, Error> {
    Ok(issue::resolve(tx, named).await?.is_ok())
}

pub async fn search(
    tx: &mut Tx,
    query: &SearchQuery,
    meaning: Option<&Meaning>,
    zone: &TimeZone,
) -> Result<SearchPage, Error> {
    let names = names::load(tx).await?;
    let only = query.filter.as_deref().unwrap_or_default();
    let filter = filter::parse(tx, &names, &[only], zone).await?;
    let wanted = Wanted {
        words: words(&query.query),
        key: issue::resolve(tx, &query.query.trim().into()).await?.ok(),
        words_first: query.query.split_whitespace().count() <= NAMES_IT,
        text: &query.query,
        meaning: meaning.map(comparable),
        like: None,
    };
    let hits = rank(tx, &wanted, &filter, query.limit.unwrap_or(10)).await?;
    let items = show(tx, &names, &hits, &wanted.words).await?;
    page(tx, items).await
}

/// Compares with `meaning`, or with the vector that is kept for the issue.
/// Returns `None` when neither is there: the model has not read the current text.
pub async fn similar(
    tx: &mut Tx,
    issue: &Ref,
    query: &SimilarQuery,
    meaning: Option<&Meaning>,
    zone: &TimeZone,
) -> Result<Option<SearchPage>, Error> {
    let names = names::load(tx).await?;
    let only = query.filter.as_deref().unwrap_or_default();
    let filter = filter::parse(tx, &names, &[only], zone).await?;
    let issue = issue::resolve(tx, issue)
        .await?
        .map_err(UnresolvedRef::in_path)?;
    let own = sqlx::query!(
        r#"select i.title, p.model as "model?", v.vector::text as "vector?"
           from issues i
           left join passages p on p.source_id = i.id and p.part = 0 and not p.needs_embedding
           left join passage_vectors v on v.source_id = p.source_id and v.part = p.part
           where i.id = $1"#,
        issue.0,
    );
    let own = own.fetch_one(&mut *tx.db).await?;
    let kept = own.model.as_deref().zip(own.vector);
    let Some(meaning) = meaning.map(comparable).or(kept) else {
        return Ok(None);
    };
    let limit = query.limit.unwrap_or(SIMILAR);
    let items = like(tx, &names, (issue, &own.title), meaning, &filter, limit).await?;
    Ok(Some(page(tx, items).await?))
}

/// What the model reads to find issues like this one.
pub async fn text(tx: &mut Tx, issue: &Ref) -> Result<String, Error> {
    let issue = issue::resolve(tx, issue)
        .await?
        .map_err(UnresolvedRef::in_path)?;
    let text = sqlx::query!(
        "select title, description from issues where id = $1",
        issue.0
    );
    let text = text.fetch_one(&mut *tx.db).await?;
    Ok(head(&text.title, text.description.as_deref()))
}

/// Stores the `meaning` of the `head` of `new`, which this transaction creates, and lists the
/// issues that are like it. Under the lock of the workspace, so that of two agents that file
/// the same thing at once, the second one sees the first.
pub async fn introduce(
    tx: &mut WriteTx,
    new: &Issue,
    meaning: &Meaning,
) -> Result<Vec<SearchResult>, Error> {
    passage::keep_head(tx, new, meaning).await?;
    let names = names::load(tx).await?;
    let filter = filter::parse(tx, &names, &[""], &TimeZone::UTC).await?;
    let new = (new.id, new.title.as_str());
    like(tx, &names, new, comparable(meaning), &filter, SIMILAR).await
}

async fn like(
    tx: &mut Tx,
    names: &Names,
    (issue, title): (IssueId, &str),
    meaning: (&str, String),
    filter: &Filter,
    limit: u32,
) -> Result<Vec<SearchResult>, Error> {
    let wanted = Wanted {
        words: String::new(),
        key: None,
        words_first: false,
        text: title,
        meaning: Some(meaning),
        like: Some(issue),
    };
    let hits = rank(tx, &wanted, filter, limit).await?;
    show(tx, names, &hits, "").await
}

async fn page(tx: &mut Tx, items: Vec<SearchResult>) -> Result<SearchPage, Error> {
    let pending =
        sqlx::query_scalar!(r#"select count(*) as "count!" from passages where needs_embedding"#);
    let pending = pending.fetch_one(&mut *tx.db).await?;
    Ok(SearchPage {
        items,
        next_cursor: None,
        head: tx.seq,
        pending_vectors: pending.unsigned_abs(),
    })
}

async fn show(
    tx: &mut Tx,
    names: &Names,
    hits: &[Hit],
    words: &str,
) -> Result<Vec<SearchResult>, Error> {
    let ids: Vec<_> = hits.iter().map(|hit| hit.issue).collect();
    // `without_punctuation` replaces each punctuation character 1:1 with a
    // space, so the match offset in the headline maps directly into `text.body`.
    // A match by meaning looks for the words in its passage only.
    let texts = sqlx::query!(
        r#"select text.body, strpos(ts_headline('english', without_punctuation(
               case when hit.start_offset is null then text.body
                    else substr(text.body, hit.start_offset + 1, $5) end),
             to_tsquery('english', $4),
             'HighlightAll=true, StartSel=' || chr(1) || ', StopSel=' || chr(2)), chr(1)) as place
           from unnest($1::uuid[], $2::uuid[], $3::int4[]) with ordinality
             as hit(issue_id, comment_id, start_offset, n)
           join issues i on i.id = hit.issue_id
           left join comments c on c.id = hit.comment_id
           cross join lateral (select coalesce(c.body, i.description) as body) text
           order by hit.n"#,
        &ids.iter().map(|id| id.0).collect::<Vec<_>>(),
        &hits
            .iter()
            .map(|hit| hit.comment.map(|id| id.0))
            .collect::<Vec<Option<Uuid>>>() as _,
        &hits.iter().map(|hit| hit.start_offset).collect::<Vec<_>>() as _,
        words,
        passage::LENGTH,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let found = issue::load(tx, names, &ids).await?;
    let found = found.into_iter().zip(texts);
    let items = hits.iter().zip(found).map(|(hit, ((_, issue), text))| {
        let whole = |place: i32| usize::try_from(place).unwrap_or_default();
        let place = match (
            whole(hit.start_offset.unwrap_or(0)),
            whole(text.place.unwrap_or(0)),
        ) {
            // The passage begins the snippet, after the space that ended the one before.
            (at, 0) if at > 0 => at + BEFORE,
            (at, word) => at + word,
        };
        SearchResult {
            id: issue.id,
            key: issue.key,
            title: issue.title,
            status: issue.status,
            category: issue.category,
            matched_in: hit.matched_in,
            comment: hit.comment,
            similarity: hit.similarity,
            snippet: text.body.map(|body| snippet(&body, place)),
        }
    });
    Ok(items.collect())
}

/// Builds a `to_tsquery` expression: unquoted terms become prefix matches
/// (`:*`); quoted or punctuation-split spans become phrases.
fn words(text: &str) -> String {
    let mut words = Vec::new();
    // Odd indices are quoted spans unless the final quote is unclosed.
    let parts: Vec<_> = text.split('"').collect();
    for (place, part) in parts.iter().enumerate() {
        // Mirrors `without_punctuation` in the schema and strips `to_tsquery` operators.
        let plain = |text: &str| text.replace(|c: char| c.is_ascii_punctuation(), " ");
        if place % 2 == 1 && place + 1 < parts.len() {
            words.push((plain(part), ""));
        } else {
            words.extend(part.split_whitespace().map(|word| (plain(word), ":*")));
        }
    }
    words.retain(|(word, _)| !word.trim().is_empty());
    let words: Vec<_> = words
        .iter()
        .map(|(word, end)| format!("'{}'{end}", word.trim()))
        .collect();
    words.join(" & ")
}

const SNIPPET: usize = 160;
const BEFORE: usize = 40;

/// Extracts a single-line snippet around 1-based char offset `place` (`0` = start).
fn snippet(text: &str, place: usize) -> String {
    let start = place.saturating_sub(1 + BEFORE);
    let mut rest = text.chars().skip(start);
    let mut shown: String = rest.by_ref().take(SNIPPET).collect();
    if shown.is_empty() && start > 0 {
        // An edit cut the text shorter than the model has read it.
        return snippet(text, 0);
    }
    if rest.next().is_some() {
        shown.truncate(shown.rfind(char::is_whitespace).unwrap_or(shown.len()));
        shown.push('…');
    }
    if start > 0 {
        let word = shown.find(char::is_whitespace).filter(|at| *at < BEFORE);
        shown.replace_range(..word.unwrap_or(0), "…");
    }
    shown.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn comparable(meaning: &Meaning) -> (&'static str, String) {
    (meaning.model, literal(&meaning.vector))
}

fn literal(vector: &[f32]) -> String {
    format!("{vector:?}")
}

#[cfg(test)]
mod tests {
    use super::{BEFORE, snippet, words};

    #[test]
    fn a_search_becomes_words_and_phrases() {
        for (text, expected) in [
            ("login fail", "'login':* & 'fail':*"),
            ("tx.rs \"by  email\"", "'tx rs':* & 'by  email'"),
            ("an \"open quote", "'an':* & 'open':* & 'quote':*"),
            (
                "don't | (a & !b) \\ '' \"\" --",
                "'don t':* & 'a':* & 'b':*",
            ),
            (" ?! ", ""),
        ] {
            assert_eq!(words(text), expected, "{text}");
        }
    }

    #[test]
    fn a_snippet_is_one_line_of_whole_words() {
        assert_eq!(snippet("# One\n\n- two  three", 0), "# One - two three");
        let long = "żółw ".repeat(100);
        let start = snippet(&long, 0);
        assert!(start.starts_with("żółw żółw") && start.ends_with("żółw…"));
        let middle = snippet(&format!("{long}here{long}"), 501);
        assert!(middle.starts_with("… żółw") && middle.contains("here"));
        assert_eq!(snippet(&"x".repeat(500), 300).chars().count(), 162);
        let text = format!("{long}\n\nHere it is.");
        assert_eq!(snippet(&text, 502 + BEFORE), "… Here it is.");
        assert_eq!(snippet("Short now.", 502 + BEFORE), "Short now.");
    }
}
