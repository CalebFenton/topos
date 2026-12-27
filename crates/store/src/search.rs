//! Full-text and semantic search. Embedding vectors are computed outside DB
//! transactions via `workspaces_to_read`, `unread`, and `keep`.

use jiff::tz::TimeZone;
use sqlx::{Postgres, QueryBuilder};
use topos_api::{
    CommentId, Found, IssueId, MatchedIn, Miss, Names, Page, Ref, SearchQuery, SimilarQuery,
};

use crate::issue::{self, filter};
use crate::tx::{Tx, WriteTx};
use crate::{Caller, Error, Store, names};

#[derive(Clone, Debug)]
pub struct Meaning {
    pub model: &'static str,
    /// L2-normalized 384-dimensional vector matching the `halfvec(384)` column.
    pub vector: Vec<f32>,
}

#[derive(Debug)]
pub struct Unread {
    issue: IssueId,
    version: i32,
    pub text: String,
}

/// Queries up to this word count rank exact all-word matches first; longer
/// queries rank by semantic similarity plus shared-word overlap.
const NAMES_IT: usize = 3;

/// Boost for full word overlap with the query or source title; empirically
/// chosen on 432 duplicate pairs (see `docs/architecture.md`).
const SHARED_WORDS: f64 = 0.2;

/// Resolves whether `named` is an actual issue (tokens like `UTF-8` match key syntax).
pub async fn is_issue(tx: &mut Tx, named: &Ref) -> Result<bool, Error> {
    Ok(issue::resolve(tx, named).await?.is_ok())
}

pub async fn search(
    tx: &mut Tx,
    query: &SearchQuery,
    meaning: Option<&Meaning>,
    zone: &TimeZone,
) -> Result<Page<Found>, Error> {
    let names = names::load(tx).await?;
    let only = query.filter.as_deref().unwrap_or_default();
    let filter = filter::parse(tx, &names, &[only], zone).await?;
    let wanted = Wanted {
        words: words(&query.q),
        key: issue::resolve(tx, &query.q.trim().into()).await?.ok(),
        words_first: query.q.split_whitespace().count() <= NAMES_IT,
        text: &query.q,
        meaning: meaning.map(comparable),
        but: None,
    };
    let hits = rank(tx, &wanted, &filter, query.limit.unwrap_or(10)).await?;
    show(tx, &names, &hits, &wanted.words).await
}

/// Compares with `meaning`, or with the vector that is kept for the issue.
/// Returns `None` when neither is there: the model has not read the current text.
pub async fn similar(
    tx: &mut Tx,
    issue: &Ref,
    query: &SimilarQuery,
    meaning: Option<&Meaning>,
    zone: &TimeZone,
) -> Result<Option<Page<Found>>, Error> {
    let names = names::load(tx).await?;
    let only = query.filter.as_deref().unwrap_or_default();
    let filter = filter::parse(tx, &names, &[only], zone).await?;
    let issue = issue::resolve(tx, issue).await?.map_err(Miss::in_path)?;
    let own = sqlx::query!(
        r#"select i.title, v.model as "model?", v.vector::text as "vector?"
           from issues i left join issue_vectors v on v.issue_id = i.id and not v.unread
           where i.id = $1"#,
        issue.0,
    );
    let own = own.fetch_one(&mut *tx.db).await?;
    let kept = own.model.as_deref().zip(own.vector);
    let Some(meaning) = meaning.map(comparable).or(kept) else {
        return Ok(None);
    };
    let wanted = Wanted {
        words: String::new(),
        key: None,
        words_first: false,
        text: &own.title,
        meaning: Some(meaning),
        but: Some(issue),
    };
    let hits = rank(tx, &wanted, &filter, query.limit.unwrap_or(5)).await?;
    Ok(Some(show(tx, &names, &hits, "").await?))
}

struct Wanted<'a> {
    words: String,
    key: Option<IssueId>,
    words_first: bool,
    text: &'a str,
    /// The model, and its vector as a `halfvec` literal.
    meaning: Option<(&'a str, String)>,
    /// Issue ID to exclude (the query issue in `similar`).
    but: Option<IssueId>,
}

type Hit = (IssueId, Option<CommentId>, MatchedIn, Option<f32>);

/// Exact vector scan over filtered rows (~0.17 s at 100k issues) instead of an
/// ANN index, which would drop filtered-out neighbors after lookup. Shared-word
/// overlap is computed over the top 200 candidates.
async fn rank(
    tx: &mut Tx,
    wanted: &Wanted<'_>,
    filter: &topos_api::Filter,
    limit: u32,
) -> Result<Vec<Hit>, Error> {
    let mut sql = QueryBuilder::<Postgres>::new(
        "with held as (
           select k.id as issue_id, null::uuid as comment_id, 'key' as matched_in,
                  'infinity'::real as rank
           from (select ",
    );
    sql.push_bind(wanted.key.map(|key| key.0));
    sql.push(
        "::uuid as id) k where k.id is not null
           union all select * from issues_with(to_tsquery('english', ",
    );
    sql.push_bind(&wanted.words);
    sql.push(")) w where w.issue_id is distinct from ");
    sql.push_bind(wanted.key.map(|key| key.0));
    sql.push(
        "::uuid
         ), best as (
           select i.id, held.comment_id, held.matched_in, held.rank,
                  1 - (v.vector <=> ",
    );
    sql.push_bind(wanted.meaning.as_ref().map(|(_, vector)| vector));
    sql.push(
        "::halfvec) as similarity
           from issues i join statuses s on s.id = i.status_id
           left join held on held.issue_id = i.id
           left join issue_vectors v on v.issue_id = i.id and v.model = ",
    );
    sql.push_bind(wanted.meaning.as_ref().map(|(model, _)| *model));
    sql.push(" where (held.rank is not null or v.vector is not null) and i.id is distinct from ");
    sql.push_bind(wanted.but.map(|issue| issue.0));
    filter::push(&mut sql, filter);
    sql.push(
        " order by held.rank desc nulls last, similarity desc nulls last limit 200
         )
         select best.id, best.comment_id, coalesce(best.matched_in, 'meaning'),
                case when best.matched_in is null then best.similarity::real end
         from best
         join issue_words w on w.issue_id = best.id
         cross join (
           select tsvector_to_array(to_tsvector('english', without_punctuation(",
    );
    sql.push_bind(wanted.text);
    sql.push(
        "))) as words) asked
         cross join lateral (
           select count(*)::float8 / greatest(cardinality(asked.words), 1) as part
           from unnest(tsvector_to_array(w.words)) word where word = any(asked.words)) shared
         order by case when ",
    );
    sql.push_bind(wanted.words_first);
    // Unembedded issues matched by words default to similarity 1.0.
    sql.push(
        " and best.rank is not null then 1000 + best.rank else coalesce(best.similarity, 1) + ",
    );
    sql.push_bind(SHARED_WORDS);
    sql.push(" * shared.part end desc, best.id desc limit ");
    sql.push_bind(i64::from(limit));
    Ok(sql.build_query_as().fetch_all(&mut *tx.db).await?)
}

async fn show(tx: &mut Tx, names: &Names, hits: &[Hit], words: &str) -> Result<Page<Found>, Error> {
    let ids: Vec<_> = hits.iter().map(|hit| hit.0).collect();
    // `without_punctuation` replaces each punctuation character 1:1 with a
    // space, so the match offset in the headline maps directly into `text.body`.
    let texts = sqlx::query!(
        r#"select text.body, strpos(ts_headline('english', without_punctuation(text.body),
             to_tsquery('english', $3),
             'HighlightAll=true, StartSel=' || chr(1) || ', StopSel=' || chr(2)), chr(1)) as place
           from unnest($1::uuid[], $2::uuid[]) with ordinality as hit(issue_id, comment_id, n)
           join issues i on i.id = hit.issue_id
           left join comments c on c.id = hit.comment_id
           cross join lateral (select coalesce(c.body, i.description) as body) text
           order by hit.n"#,
        &ids.iter().map(|id| id.0).collect::<Vec<_>>(),
        &hits
            .iter()
            .map(|hit| hit.1.map(|id| id.0))
            .collect::<Vec<_>>() as _,
        words,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let found = issue::load(tx, names, &ids).await?;
    let found = found.into_iter().zip(texts);
    let items = hits.iter().zip(found).map(|(hit, ((_, issue), text))| {
        let place = usize::try_from(text.place.unwrap_or_default()).unwrap_or_default();
        Found {
            id: issue.id,
            key: issue.key,
            title: issue.title,
            status: issue.status,
            category: issue.category,
            matched_in: hit.2,
            comment: hit.1,
            similarity: hit.3,
            snippet: text.body.map(|body| snippet(&body, place)),
        }
    });
    Ok(crate::page::whole(tx, items.collect()))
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

/// Prefix sent to the embedding model: exceeds its context window while capping pasted logs.
const READ: i32 = 4000;

pub async fn text(tx: &mut Tx, issue: &Ref) -> Result<String, Error> {
    let issue = issue::resolve(tx, issue).await?.map_err(Miss::in_path)?;
    let text = sqlx::query_scalar!(
        r#"select title || E'\n' || left(coalesce(description, ''), $2) as "text!"
           from issues where id = $1"#,
        issue.0,
        READ,
    );
    Ok(text.fetch_one(&mut *tx.db).await?)
}

pub async fn unread(tx: &mut Tx, limit: i64) -> Result<Vec<Unread>, Error> {
    let unread = sqlx::query_as!(
        Unread,
        r#"select v.issue_id as "issue: IssueId", v.version,
                  i.title || E'\n' || left(coalesce(i.description, ''), $2) as "text!"
           from issue_vectors v join issues i on i.id = v.issue_id
           where v.unread limit $1"#,
        limit,
        READ,
    );
    Ok(unread.fetch_all(&mut *tx.db).await?)
}

/// Stores vectors against the read `version`; issues edited since stay `unread`.
pub async fn keep(tx: &mut WriteTx, read: &[(Unread, Meaning)]) -> Result<(), Error> {
    sqlx::query!(
        "update issue_vectors v
         set made_from = made.version, model = made.model, vector = made.vector::halfvec
         from unnest($1::uuid[], $2::int4[], $3::text[], $4::text[])
           as made(issue_id, version, model, vector)
         where v.issue_id = made.issue_id",
        &read
            .iter()
            .map(|(text, _)| text.issue.0)
            .collect::<Vec<_>>(),
        &read
            .iter()
            .map(|(text, _)| text.version)
            .collect::<Vec<_>>(),
        &read
            .iter()
            .map(|(_, m)| m.model.to_owned())
            .collect::<Vec<_>>(),
        &read
            .iter()
            .map(|(_, m)| literal(&m.vector))
            .collect::<Vec<_>>(),
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

impl Store {
    /// Marks vectors from other models unread; call once at startup before `unread`.
    pub async fn forget_other_models(&self, model: &str) -> Result<(), Error> {
        let forget = sqlx::query!("select forget_other_models($1)", model);
        forget.fetch_one(&self.pool).await?;
        Ok(())
    }

    pub async fn workspaces_to_read(&self) -> Result<Vec<Caller>, Error> {
        let workspaces = sqlx::query!(
            r#"select id as "id!: topos_api::WorkspaceId", slug as "slug!"
               from workspaces_with_unread_text()"#
        );
        let workspaces = workspaces.fetch_all(&self.pool).await?;
        Ok(workspaces
            .into_iter()
            .map(|workspace| Caller::topos(workspace.id, workspace.slug))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::{snippet, words};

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
    }
}
