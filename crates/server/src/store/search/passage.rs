//! The passages that a text is cut into, and the vectors that the model makes of them.

use sqlx::types::Uuid;
use topos_api::Issue;

use super::{Meaning, literal};
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Caller, Error, Store};

/// Max characters of a text in one passage, without the title before it. A model
/// blurs a longer one, and cuts it off.
pub(super) const LENGTH: i32 = 1200;

#[derive(Debug, PartialEq, Eq)]
struct Passage {
    /// Where it starts in the text, in characters.
    at: i32,
    /// With the title of the issue before it, which says what the passage is about.
    text: String,
}

/// A description or a comment whose present text has no vectors yet.
#[derive(Debug)]
pub struct UnembeddedText {
    /// The id of the issue or of the comment.
    source: Uuid,
    version: i32,
    /// Whether `passages` are all of the text.
    is_whole: bool,
    passages: Vec<Passage>,
}

impl UnembeddedText {
    /// What the model reads, in the order in which `keep_embeddings` takes its meanings.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.passages.iter().map(|passage| passage.text.as_str())
    }
}

/// Cuts `body` where a paragraph, a line, or a word ends, whichever comes first in that
/// order. An empty one is one passage: the title.
fn cut(title: &str, body: &str) -> Vec<Passage> {
    let mut passages = Vec::new();
    let mut rest = body.trim_end();
    let mut at = 0;
    loop {
        let start = rest.trim_start();
        at += rest[..rest.len() - start.len()].chars().count();
        let (passage, after) = start.split_at(end(start));
        passages.push(Passage {
            at: i32::try_from(at).expect("a text is short"),
            text: format!("{title}\n{passage}"),
        });
        if after.is_empty() {
            return passages;
        }
        at += passage.chars().count();
        rest = after;
    }
}

/// The byte where the first passage of `text` ends.
fn end(text: &str) -> usize {
    let Some((most, _)) = text.char_indices().nth(LENGTH as usize) else {
        return text.len();
    };
    let text = &text[..most];
    let ends = [
        text.rfind("\n\n"),
        text.rfind('\n'),
        text.rfind(char::is_whitespace),
    ];
    // An early end makes a short passage, and one more of them.
    let ends = ends.into_iter().flatten();
    let mut ends = ends.filter(|end| *end >= most / 2);
    ends.next().unwrap_or(most)
}

/// The first passage of an issue, which stands for the whole issue in `similar`.
pub fn head(title: &str, description: Option<&str>) -> String {
    cut(title, description.unwrap_or_default())
        .swap_remove(0)
        .text
}

/// Texts with about `most` passages in all, and at least one text if there is any.
pub async fn unembedded(tx: &mut Tx, most: u32) -> Result<Vec<UnembeddedText>, Error> {
    let texts = sqlx::query!(
        "select p.source_id, p.version, i.title,
                case when p.comment_id is null then i.description else c.body end as body
         from passages p
         join issues i on i.id = p.issue_id
         left join comments c on c.id = p.comment_id
         where p.needs_embedding limit $1",
        i64::from(most),
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut room = most as usize;
    let mut unembedded = Vec::new();
    for text in texts {
        if room == 0 {
            break;
        }
        let passages = cut(&text.title, text.body.as_deref().unwrap_or_default());
        room = room.saturating_sub(passages.len());
        unembedded.push(UnembeddedText {
            source: text.source_id,
            version: text.version,
            is_whole: true,
            passages,
        });
    }
    Ok(unembedded)
}

/// Stores what the model made of `read`: one meaning for each of its `texts`. A text
/// that changed meanwhile keeps what it had and still needs an embedding.
pub async fn keep_embeddings(
    tx: &mut WriteTx,
    read: &[UnembeddedText],
    meanings: &[Meaning],
) -> Result<(), Error> {
    let Some(Meaning { model, .. }) = meanings.first() else {
        return Ok(());
    };
    let (mut sources, mut versions, mut whole) = (Vec::new(), Vec::new(), Vec::new());
    let (mut parts, mut places) = (Vec::new(), Vec::new());
    for text in read {
        for (passage, part) in text.passages.iter().zip(0_i32..) {
            sources.push(text.source);
            versions.push(text.version);
            whole.push(text.is_whole);
            parts.push(part);
            places.push(passage.at);
        }
    }
    let vectors: Vec<_> = meanings.iter().map(|m| literal(&m.vector)).collect();
    sqlx::query!(
        "with made as (
           select head.issue_id, head.comment_id, made.*
           from unnest($1::uuid[], $2::int4[], $3::bool[], $4::int4[], $5::int4[], $6::text[])
             as made(source_id, version, is_whole, part, start_offset, vector)
           join passages head on head.source_id = made.source_id and head.part = 0
             and head.version = made.version
         ), kept as (
           insert into passages (issue_id, comment_id, part, start_offset, version,
                                 embedded_version, model, bits)
           select issue_id, comment_id, part, start_offset, version,
                  case when is_whole then version end, $7, binary_quantize(vector::halfvec(384))::bit(384)
           from made
           on conflict (workspace_id, source_id, part) do update
             set start_offset = excluded.start_offset, version = excluded.version,
                 embedded_version = excluded.embedded_version, model = excluded.model,
                 bits = excluded.bits
         ), past_the_end as (
           delete from passages p
           using (select source_id, max(part) as last from made group by source_id) made
           where p.source_id = made.source_id and p.part > made.last
         )
         insert into passage_vectors (source_id, part, vector)
         select source_id, part, vector::halfvec(384) from made
         on conflict (workspace_id, source_id, part) do update set vector = excluded.vector",
        &sources,
        &versions,
        &whole,
        &parts,
        &places,
        &vectors,
        model,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Stores the meaning of the `head` of an issue that this transaction creates, so that the
/// next search finds it. The background loop reads the rest of a longer text, and all of it.
pub(super) async fn keep_head(
    tx: &mut WriteTx,
    new: &Issue,
    meaning: &Meaning,
) -> Result<(), Error> {
    let mut passages = cut(&new.title, new.description.as_deref().unwrap_or_default());
    let is_whole = passages.len() == 1;
    passages.truncate(1);
    let head = UnembeddedText {
        source: new.id.0,
        version: 1,
        is_whole,
        passages,
    };
    keep_embeddings(tx, &[head], std::slice::from_ref(meaning)).await
}

impl Store {
    /// Has the texts that other models read embedded again; call once at startup before `unembedded`.
    pub async fn invalidate_stale_model_embeddings(&self, model: &str) -> Result<(), Error> {
        let forget = sqlx::query!("select invalidate_stale_model_embeddings($1)", model);
        forget.fetch_one(&self.pool).await?;
        Ok(())
    }

    pub async fn workspaces_needing_embeddings(&self) -> Result<Vec<Caller>, Error> {
        let workspaces = sqlx::query!(
            r#"select id as "id!: topos_api::WorkspaceId", slug as "slug!"
               from workspaces_needing_embeddings()"#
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
    use super::{LENGTH, cut, head};

    #[test]
    fn a_short_text_is_one_passage_under_its_title() {
        for (body, at, text) in [
            ("", 0, "Title\n"),
            (" \n ", 0, "Title\n"),
            ("One.\n\nTwo.\n", 0, "Title\nOne.\n\nTwo."),
            ("\n\nOne.", 2, "Title\nOne."),
        ] {
            let passages = cut("Title", body);
            assert_eq!(passages.len(), 1, "{body:?}");
            assert_eq!((passages[0].at, passages[0].text.as_str()), (at, text));
        }
        assert_eq!(head("Title", None), "Title\n");
    }

    #[test]
    fn a_long_text_is_cut_where_something_ends() {
        let line = format!("{}.", "żółw ".repeat(100).trim_end());
        for (between, end) in [("\n\n", '.'), ("\n", '.'), (" ", 'w'), ("", 'w')] {
            let body = [line.as_str(); 12].join(between);
            let passages = cut("T", &body);
            assert!(passages.len() > 4, "{between:?}");
            let mut joined = String::new();
            for passage in &passages {
                let text = passage.text.strip_prefix("T\n").unwrap();
                let length = text.chars().count();
                assert!(length <= LENGTH as usize && !text.starts_with(char::is_whitespace));
                let at = usize::try_from(passage.at).unwrap();
                assert_eq!(body.chars().skip(at).take(length).collect::<String>(), text);
                joined.extend(text.split_whitespace());
            }
            assert_eq!(joined, body.split_whitespace().collect::<String>());
            let first = passages[0].text.chars().last();
            assert!(first == Some(end) || first == Some('.'), "{between:?}");
        }
    }

    #[test]
    fn a_text_without_an_end_is_cut_at_the_limit() {
        let passages = cut("T", &"漢".repeat(LENGTH as usize * 2 + 1));
        let places: Vec<_> = passages.iter().map(|passage| passage.at).collect();
        assert_eq!(places, [0, 1200, 2400]);
    }
}
