use sqlx::{Postgres, QueryBuilder};
use topos_api::{CommentId, Filter, IssueId, MatchedIn};

use crate::store::Error;
use crate::store::issue::filter;
use crate::store::tx::Tx;

/// Boost for full word overlap with the query or source title; empirically
/// chosen on 432 duplicate pairs (see `docs/architecture.md`).
const SHARED_WORDS: f64 = 0.2;

pub(super) struct Wanted<'a> {
    /// A `to_tsquery` expression.
    pub words: String,
    pub key: Option<IssueId>,
    /// Whether an issue that holds all `words` comes before every other one.
    pub words_first: bool,
    /// Whose words count when an issue shares them.
    pub text: &'a str,
    /// The model, and its vector as a `halfvec` literal.
    pub meaning: Option<(&'a str, String)>,
    /// Find issues like this one: compares the head of each other issue, and no comment.
    pub like: Option<IssueId>,
}

#[derive(Debug, sqlx::FromRow)]
pub(super) struct Hit {
    pub issue: IssueId,
    /// The comment that matched, by its words or by its meaning.
    pub comment: Option<CommentId>,
    pub matched_in: MatchedIn,
    /// These two are for a match by meaning.
    pub similarity: Option<f32>,
    /// Where the nearest passage starts in its text.
    pub start_offset: Option<i32>,
}

/// `named`: the issues that hold every word. `near`: the 800 passages whose signs differ
/// least, unless the words alone fill the answer. It is an exact scan of the narrow table, and
/// no ANN index, which would drop filtered-out neighbors after lookup. On real vectors the
/// signs of 4 % of the passages hold the nearest ones.
const NEAR: &str = ", held as (
       select key as issue_id, null::uuid as comment_id, 'key' as matched_in,
              'infinity'::real as rank
       from asked where key is not null
       union all
       select w.issue_id, w.comment_id, w.matched_in, w.rank
       from asked cross join lateral search_issue_text(asked.query) w
       where w.issue_id is distinct from asked.key
     ), named as materialized (
       select held.* from held join admitted on admitted.id = held.issue_id
       order by held.rank desc, held.issue_id desc limit 200
     ), near as materialized (
       select p.issue_id, p.source_id, p.part, p.comment_id, p.start_offset
       from passages p join admitted on admitted.id = p.issue_id
       where (select vector is not null
                     and not (words_first and most <= (select count(*) from named)) from asked)
         and p.model = (select model from asked)";

/// `compared`: the nearest passage of each issue, by its vector. That of a named issue counts
/// only where the words do not come first. `best`: every named issue, and the 200 nearest
/// others.
///
/// A named issue without a vector has nothing but its words: it shares them all, and comes
/// after those that also mean the same.
const BEST: &str = " order by p.bits <~> (select bits from asked) limit 800
     ), compared as (
       select distinct on (c.issue_id) c.issue_id, c.comment_id, c.start_offset,
              1 - (v.vector <=> (select vector from asked)) as similarity
       from (
         select issue_id, source_id, part, comment_id, start_offset from near
         union
         select p.issue_id, p.source_id, p.part, p.comment_id, p.start_offset
         from named join passages p on p.issue_id = named.issue_id
         where (select not words_first from asked) and p.model = (select model from asked)
       ) c
       join passage_vectors v on v.source_id = c.source_id and v.part = c.part
       order by c.issue_id, similarity desc
     ), best as (
       select case when n.issue_id is null then c.issue_id else n.issue_id end as issue_id,
              case when n.issue_id is null then c.comment_id else n.comment_id end as comment_id,
              case when n.issue_id is null then c.start_offset end as start_offset,
              n.matched_in, n.rank, c.similarity
       from named n full join compared c on c.issue_id = n.issue_id
       order by n.rank desc nulls last, c.similarity desc nulls last
       limit 200 + (select count(*) from named)
     )
     select best.issue_id as issue, best.comment_id as comment, best.start_offset,
            coalesce(best.matched_in, 'semantic') as matched_in,
            case when best.rank is null then best.similarity::real end as similarity
     from best cross join asked
     join issue_words w on w.issue_id = best.issue_id
     left join comment_words cw on cw.comment_id = best.comment_id
     cross join lateral (
       select count(*)::float8 / greatest(cardinality(asked.words), 1) as part
       from (select unnest(tsvector_to_array(w.words))
             union select unnest(tsvector_to_array(cw.words))) as here(word)
       where here.word = any(asked.words)) shared
     order by case when asked.words_first and best.rank is not null then 1000 + best.rank
                   else coalesce(best.similarity, 0) + asked.boost * shared.part end desc,
              best.issue_id desc
     limit (select most from asked)";

pub(super) async fn rank(
    tx: &mut Tx,
    wanted: &Wanted<'_>,
    filter: &Filter,
    limit: u32,
) -> Result<Vec<Hit>, Error> {
    let (model, vector) = wanted.meaning.as_ref().map(|(m, v)| (*m, v)).unzip();
    let mut sql = QueryBuilder::<Postgres>::new("with asked as materialized (select ");
    sql.push_bind(wanted.key.map(|key| key.0));
    sql.push("::uuid as key, to_tsquery('english', ");
    sql.push_bind(&wanted.words);
    sql.push(
        ") as query,
         tsvector_to_array(to_tsvector('english', without_punctuation(",
    );
    sql.push_bind(wanted.text);
    sql.push("))) as words, ").push_bind(wanted.words_first);
    sql.push(" as words_first, ").push_bind(i64::from(limit));
    sql.push(" as most, ").push_bind(SHARED_WORDS);
    sql.push(" as boost, given.*, binary_quantize(given.vector) as bits from (select ");
    sql.push_bind(model);
    sql.push(" as model, ");
    sql.push_bind(vector);
    sql.push(
        "::halfvec(384) as vector) given
         ), admitted as materialized (
           select i.id from issues i join statuses s on s.id = i.status_id
           where i.id is distinct from ",
    );
    sql.push_bind(wanted.like.map(|issue| issue.0));
    filter::push(&mut sql, filter);
    sql.push(")").push(NEAR);
    if wanted.like.is_some() {
        sql.push(" and p.comment_id is null and p.part = 0");
    }
    sql.push(BEST);
    Ok(sql.build_query_as().fetch_all(&mut *tx.db).await?)
}
