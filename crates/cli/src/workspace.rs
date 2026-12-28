use clap::Subcommand;
use topos_api::{GitHub, Invitation, Workspace};

use crate::login::role_name;
use crate::output::{Text, at};
use crate::session::{ApiSession, CommandResult};

/// The workspace of your token. An admin changes it in the browser.
#[derive(Subcommand)]
pub enum Command {
    /// Show the workspace: its slug and name.
    Get,
    /// Show whether GitHub is connected. Then pull requests link themselves and move their issues.
    Github,
    /// List the people who are invited and have not joined yet.
    Invitations,
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::Get => session.show(Workspace::get()).await,
            Self::Github => session.show(GitHub::get()).await,
            Self::Invitations => session.show(Invitation::list()).await,
        }
    }
}

impl Text for Workspace {
    fn text(&self) -> String {
        format!("{}  {}", self.slug, self.name)
    }
}

impl Text for GitHub {
    fn text(&self) -> String {
        let Some(connected) = self.connected_at else {
            return "GitHub is not connected.".to_owned();
        };
        let last = self.last_call_at.map_or_else(|| "never".to_owned(), at);
        format!(
            "GitHub is connected since {}. It called last: {last}",
            at(connected)
        )
    }
}

impl Text for Invitation {
    fn text(&self) -> String {
        let (role, expires) = (role_name(self.role), at(self.expires_at));
        let by = &self.invited_by;
        format!(
            "{}  {role}  invited by {by}  expires: {expires}",
            self.email
        )
    }
}
