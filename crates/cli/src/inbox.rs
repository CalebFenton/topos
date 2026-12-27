use clap::Subcommand;
use topos_api::{Followers, InboxState, Notification, NotificationsPatch, Page, Ref};

use crate::input;
use crate::output::{Text, at, by, quoted};
use crate::topos::{Done, Topos};

/// What your person was told: mentions, assignments, comments on issues that they follow.
#[derive(Subcommand)]
pub enum Command {
    /// List the unread notifications.
    List {
        /// The read ones too.
        #[arg(long)]
        all: bool,
    },
    /// Mark notifications as read: those of these issues, or all. Needs a token of a person.
    Read {
        /// Keys, ids or URLs.
        #[arg(value_name = "ID", value_delimiter = ',', value_parser = input::issue)]
        issues: Vec<Ref>,
        /// Mark them as unread.
        #[arg(long)]
        undo: bool,
    },
}

impl Command {
    pub async fn run(self, topos: &Topos) -> Done {
        match self {
            Self::List { all: true } => topos.show(Notification::list()).await,
            Self::List { all: false } => {
                let mut page: Page<Notification> = topos.send(&Notification::list()).await?;
                page.items.retain(|told| told.read_at.is_none());
                topos.say(&page);
                Ok(())
            }
            Self::Read { issues, undo } => {
                let patch = NotificationsPatch {
                    read: !undo,
                    issues: input::some(issues),
                    until: None.into(),
                };
                topos.show(Notification::update(&patch)).await
            }
        }
    }
}

impl Text for Notification {
    fn text(&self) -> String {
        let (key, title) = (&self.issue, &self.title);
        let did = self.reason.did(self.comment.is_some());
        let trash = if self.trashed { "  (in the trash)" } else { "" };
        let read = if self.read_at.is_some() {
            "  (read)"
        } else {
            ""
        };
        let who = by(&self.actor);
        let line = format!(
            "{key}  {title}{trash}\n{} {who} {did}{read}",
            at(self.created_at)
        );
        match &self.text {
            Some(text) => format!("{line}\n{}", quoted(text)),
            None => line,
        }
    }
}

impl Text for InboxState {
    fn text(&self) -> String {
        format!("{} unread", self.unread)
    }
}

impl Text for Followers {
    fn text(&self) -> String {
        format!("followed by: {}", names(&self.followers))
    }
}

pub fn names(users: &[String]) -> String {
    if users.is_empty() {
        "nobody".to_owned()
    } else {
        users.join(", ")
    }
}
