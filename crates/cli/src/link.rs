use clap::Subcommand;
use topos_api::{Link, LinkUrl, NewLink, PullRequestState, Ref, Title};

use crate::failure::{Exit, Failure};
use crate::input::{self, OrNone};
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// Pull requests and other URLs of an issue. `issue get` shows them too.
#[derive(Subcommand)]
pub enum Command {
    /// List an issue's links, oldest first.
    List {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Show one link.
    Get {
        /// Id of the link.
        #[arg(value_name = "LINK", value_parser = input::name)]
        link: Ref,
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
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List { issue } => session.show(Link::list(&issue)).await,
            Self::Get { link } => session.show(Link::get(&link)).await,
            Self::Create { issue, url, title } => {
                let title = input::field(title);
                session
                    .show(Link::create(&issue, &NewLink { url, title }))
                    .await
            }
            Self::Delete { issue, url } => {
                let links = session.send(&Link::list(&issue)).await?.items;
                let Some(link) = links.iter().find(|link| link.url == url.as_str()) else {
                    // The answer to the first try was lost, and the link is gone since then.
                    if session.key().is_some() && !session.dry_run() {
                        session.say_done("Deleted", "link", url.as_str());
                        return Ok(());
                    }
                    let why = format!("{issue} has no link {}.", url.as_str());
                    let all = links.into_iter().map(|link| link.url).collect();
                    return Err(Failure::new(Exit::NotFound, why).with_candidates(all));
                };
                let id = link.id.to_string().into();
                session
                    .done(Link::delete(&id), "Deleted", "link", &link.url)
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
