use clap::Args;
use topos_api::{Call, MatchedIn, Ref, SearchPage, SearchQuery, SearchResult, SimilarQuery};

use crate::filter::term;
use crate::input;
use crate::output::{Text, note, quoted};
use crate::session::{ApiSession, CommandResult};

/// Find issues by words and by meaning, closed ones too. It fills the list up to the limit, so the
/// last ones may have little to do with the query.
#[derive(Args)]
#[command(
    after_help = "  toposctl search \"login fails after a password reset\"\n  \
                        toposctl search --file draft.md --team ENG"
)]
pub struct Search {
    /// Words, a sentence or a draft; '"in quotes"' is an exact phrase.
    #[arg(value_name = "QUERY", required_unless_present = "file")]
    words: Vec<String>,
    /// Search with the text of a file; - reads stdin.
    #[arg(long, value_name = "FILE", value_parser = input::file, conflicts_with = "words")]
    file: Option<String>,
    #[command(flatten)]
    which: Which,
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args)]
pub struct Which {
    /// Only this team.
    #[arg(short = 'T', long, value_name = "KEY", value_delimiter = ',', value_parser = input::name)]
    team: Vec<Ref>,
    /// Terms of issue list, such as '-category:canceled'.
    #[arg(long, allow_hyphen_values = true)]
    filter: Option<String>,
    /// 1 to 50 (default: 10 for search, 5 for similar).
    #[arg(short, long, value_name = "N", value_parser = input::number::<u32>)]
    limit: Option<u32>,
}

impl Search {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        let Self { words, file, which } = self;
        let SimilarQuery { filter, limit } = which.into();
        let text = match (file, words.as_slice()) {
            (Some(text), _) => text,
            (None, [one]) => input::text(one).map_err(crate::failure::Failure::usage)?,
            (None, words) => words.join(" "),
        };
        let query = SearchQuery {
            query: text.chars().take(SearchResult::LONGEST).collect(),
            filter,
            limit,
        };
        print(session, SearchResult::search(&query)).await
    }
}

/// Prints what is found, and says when the server has not read every text yet.
pub async fn print(session: &ApiSession, call: Call<SearchPage>) -> CommandResult {
    let answer = session.answer(call).await?;
    let pending = answer.value["pendingVectors"].as_u64().unwrap_or_default();
    let is_empty = answer.value["items"].as_array().is_some_and(Vec::is_empty);
    session.print(answer, SearchPage::text);
    if session.json() {
        return Ok(());
    }
    if is_empty {
        note("Nothing matches.");
    }
    if pending > 0 {
        note(&format!(
            "The server has not read {pending} new or changed texts yet: only their words are \
             found. Search again later."
        ));
    }
    Ok(())
}

impl From<Which> for SimilarQuery {
    fn from(which: Which) -> Self {
        let Which {
            team,
            filter,
            limit,
        } = which;
        let filter = match (team.as_slice(), filter) {
            ([], filter) => filter,
            (team, None) => Some(term("team", team)),
            (team, Some(filter)) => Some(format!("{} ({filter})", term("team", team))),
        };
        Self { filter, limit }
    }
}

impl Text for SearchPage {
    fn text(&self) -> String {
        let lines: Vec<_> = self.items.iter().map(Text::text).collect();
        lines.join("\n")
    }
}

impl Text for SearchResult {
    fn text(&self) -> String {
        let snippet = self.snippet.as_deref().map(quoted);
        let snippet = snippet.as_deref().map(str::trim_start);
        let found_in = |place: &str| format!("{place}: {}", snippet.unwrap_or_default());
        let of = self.comment.map_or("description", |_| "comment");
        let beside = |how: String| match snippet {
            Some(text) => format!("{how}; {of}: {text}"),
            None => how,
        };
        let why = match self.matched_in {
            MatchedIn::Key => beside("key".to_owned()),
            MatchedIn::Title => beside("in the title".to_owned()),
            MatchedIn::Description => found_in("in the description"),
            MatchedIn::Comment => found_in("in a comment"),
            MatchedIn::Semantic => beside(format!(
                "similar {:.2}",
                self.similarity.unwrap_or_default()
            )),
        };
        let Self {
            key, status, title, ..
        } = self;
        format!("{key}  {status}  {title}\n    {why}")
    }
}
