use clap::Subcommand;
use topos_api::{Link, LinkUrl, PullRequestState, PutLink, Ref, Title};

use crate::input::{self, OrNone};
use crate::output::Text;
use crate::topos::{Done, Topos};

/// Pull requests and other URLs of an issue. `issue get` shows them too.
#[derive(Subcommand)]
pub enum Command {
    /// List an issue's links, oldest first.
    List {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Link a URL to an issue, or change the title of a link.
    #[command(after_help = "  toposctl link create ENG-12 https://github.com/acme/api/pull/7")]
    Create {
        /// Key, id or URL of the issue.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
        /// Starts with https:// or http://.
        url: LinkUrl,
        /// One line, or none.
        #[arg(short, long, value_parser = input::or_none(title))]
        title: Option<OrNone<Title>>,
    },
    /// Take a link off an issue.
    Delete {
        /// Key, id or URL of the issue.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
        /// As `link list` shows it.
        url: LinkUrl,
    },
}

fn title(text: &str) -> Result<Title, String> {
    text.parse()
}

impl Command {
    pub async fn run(self, topos: &Topos) -> Done {
        match self {
            Self::List { issue } => topos.show(Link::list(&issue)).await,
            Self::Create { issue, url, title } => {
                let title = input::field(title);
                topos.show(Link::put(&issue, &PutLink { url, title })).await
            }
            Self::Delete { issue, url } => {
                let name = url.as_str().to_owned();
                topos
                    .done(Link::delete(&issue, url), "Deleted", "link", &name)
                    .await
            }
        }
    }
}

impl Text for Link {
    fn text(&self) -> String {
        let state = self.pull_request.map(PullRequestState::name);
        let parts = [Some(self.url.as_str()), state, self.title.as_deref()];
        parts.into_iter().flatten().collect::<Vec<_>>().join("  ")
    }
}
