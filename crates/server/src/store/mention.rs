use std::collections::BTreeSet;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use topos_api::{Piece, UserId, pieces};

use crate::store::Error;
use crate::store::tx::Tx;

pub(super) async fn of(tx: &mut Tx, texts: &[&str]) -> Result<Vec<BTreeSet<UserId>>, Error> {
    let written: Vec<_> = texts.iter().map(|text| written(text)).collect();
    let all: BTreeSet<_> = written.iter().flatten().cloned().collect();
    if all.is_empty() {
        return Ok(vec![BTreeSet::new(); texts.len()]);
    }
    let known = sqlx::query!(
        r#"select n.username as written, m.id as "id: UserId"
           from usernames n join members m on m.id = n.user_id
           where n.username = any($1) and m.removed_at is null"#,
        &all.into_iter().collect::<Vec<_>>(),
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let of = |written: BTreeSet<String>| {
        let named = known
            .iter()
            .filter(|known| written.contains(&known.written));
        named.map(|known| known.id).collect()
    };
    Ok(written.into_iter().map(of).collect())
}

/// Extracts `@mentions` outside code blocks, links, and images; must match
/// `draw` in `crates/web/src/markdown.rs`.
fn written(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    if !text.contains('@') {
        return names;
    }
    let mut literal = 0;
    // Merge adjacent `Text` events so an `@mention` split across chunks stays intact.
    for event in pulldown_cmark::TextMergeStream::new(Parser::new(text)) {
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. }) => literal += 1,
            Event::End(TagEnd::CodeBlock | TagEnd::Link | TagEnd::Image) => literal -= 1,
            Event::Text(text) if literal == 0 => {
                names.extend(pieces(&text).into_iter().filter_map(|piece| match piece {
                    Piece::Mention(name) => Some(name.trim_start_matches('@').to_lowercase()),
                    Piece::Text(_) | Piece::Url(_) | Piece::Key(_) => None,
                }));
            }
            _ => {}
        }
    }
    names
}

/// Strips Markdown to plain text (up to `most` chars) for inbox previews and mail.
pub(super) fn plain(text: &str, most: usize) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut plain = String::new();
    let end_line = |plain: &mut String| {
        if !plain.is_empty() && !plain.ends_with('\n') {
            plain.push('\n');
        }
    };
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Text(part) | Event::Code(part) | Event::Html(part) | Event::InlineHtml(part) => {
                plain.push_str(&part);
            }
            Event::End(TagEnd::TableCell) => plain.push(' '),
            Event::Start(Tag::Item) => {
                end_line(&mut plain);
                plain.push_str("- ");
            }
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::CodeBlock
                | TagEnd::Item
                | TagEnd::TableHead
                | TagEnd::TableRow,
            ) => end_line(&mut plain),
            _ => {}
        }
    }
    let plain: String = plain.chars().take(most).collect();
    plain.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::{plain, written};

    #[test]
    fn code_and_links_mention_nobody() {
        let text =
            "@Ann, see `@ben` and [@cleo](https://a.test).\n\n```\n@dan\n```\n\n> _@eve_ @ann";
        let names: Vec<_> = written(text).into_iter().collect();
        assert_eq!(names, ["ann", "eve"]);
    }

    #[test]
    fn a_line_has_the_words_of_a_text() {
        let text = "# It *fails*\nafter the `reload`:\n\n![shot.png](/files/1)\n\n1. one\n   - \
                    [two](https://a.test)\n\n|a|b|\n|-|-|\n|c|d|\n\n```sh\nmake\n```";
        let words = "It fails\nafter the reload:\nshot.png\n- one\n- two\na b \nc d \nmake";
        assert_eq!(plain(text, 300), words);
        assert_eq!(plain("**żółw** and more", 5), "żółw");
    }
}
