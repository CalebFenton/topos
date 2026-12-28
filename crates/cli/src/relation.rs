use clap::{Args, Subcommand};
use topos_api::{Issue, Ref, RelationType};

use crate::input;
use crate::output::Text as _;
use crate::session::{ApiSession, CommandResult};

/// How one issue stands to another. `issue get` shows an issue's relations.
#[derive(Subcommand)]
pub enum Command {
    /// Relate an issue to others.
    #[command(
        after_help = "TYPE: blocks, blocked_by, duplicate_of, duplicated_by or related. duplicate_of also closes ID.\n\n  \
                            toposctl relation create ENG-10 duplicate_of ENG-9\n  \
                            toposctl relation create ENG-2 blocked_by ENG-1"
    )]
    Create(Relation),
    /// Take a relation away. TYPE is as in `relation create`.
    Delete(Relation),
}

#[derive(Args)]
pub struct Relation {
    /// Key, id or URL.
    #[arg(value_name = "ID", value_parser = input::issue)]
    issue: Ref,
    /// How it stands to the others.
    #[arg(value_name = "TYPE", value_parser = kind)]
    how: RelationType,
    /// Keys, ids or URLs.
    #[arg(value_name = "OTHER", required = true, value_delimiter = ',', value_parser = input::issue)]
    others: Vec<Ref>,
}

fn kind(text: &str) -> Result<RelationType, String> {
    let word = text.to_lowercase().replace([' ', '-'], "_");
    input::word(match word.as_str() {
        "duplicate" | "duplicates" => "duplicate_of",
        "relates_to" | "relates" => "related",
        "depends_on" => "blocked_by",
        word => word,
    })
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        let (relation, call): (_, fn(_, &_, &_) -> _) = match self {
            Self::Create(relation) => (relation, RelationType::add),
            Self::Delete(relation) => (relation, RelationType::remove),
        };
        let Relation { issue, how, others } = relation;
        let key = session.command_key();
        for other in &others {
            let call = call(how, &issue, other);
            let answer = session.answer_part(call, &key, other).await?;
            session.print(answer, Issue::text);
        }
        Ok(())
    }
}
