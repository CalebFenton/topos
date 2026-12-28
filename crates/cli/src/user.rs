use clap::{Args, Subcommand};
use topos_api::{Name, Ref, Role, User, UserPatch, Username};

use crate::input::{self, Confirm, Expected};
use crate::login::role_name;
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// The people of the workspace. A person invites others in the browser.
#[derive(Subcommand)]
pub enum Command {
    /// List the people: username, name, email, role.
    List,
    /// Show one person.
    Get {
        /// Username, email or me.
        #[arg(value_parser = input::name)]
        user: Ref,
    },
    /// Change a person. Needs a token of a person: yourself, or an admin for --role.
    Update(Update),
    /// Take a person out of the workspace. Their tokens stop. Needs a token of an admin.
    Remove {
        /// Username or email.
        #[arg(value_parser = input::name)]
        user: Ref,
        #[command(flatten)]
        confirm: Confirm,
    },
}

#[derive(Args)]
pub struct Update {
    /// Username, email or me.
    #[arg(value_parser = input::name)]
    user: Ref,
    /// Display name.
    #[arg(long)]
    name: Option<Name>,
    /// New username; the old one still works.
    #[arg(long, value_name = "NEW")]
    username: Option<Username>,
    /// Mail a digest of unread notifications: true or false.
    #[arg(long, value_name = "BOOL")]
    mail: Option<bool>,
    /// admin or member.
    #[arg(long, value_parser = input::word::<Role>)]
    role: Option<Role>,
    #[command(flatten)]
    expect: Expected,
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List => session.show(User::list()).await,
            Self::Get { user } => session.show(User::get(&user)).await,
            Self::Update(update) => update.run(session).await,
            Self::Remove { user, confirm } => {
                let what =
                    format!("This takes {user} out of the workspace and stops their tokens.");
                confirm.check(session.dry_run(), what)?;
                session.show(User::remove(&user)).await
            }
        }
    }
}

impl Update {
    async fn run(self, session: &ApiSession) -> CommandResult {
        let Self {
            user,
            name,
            username,
            mail,
            role,
            expect,
        } = self;
        let patch = UserPatch {
            name: name.into(),
            username: username.into(),
            mail: mail.into(),
            role: role.into(),
            expect: expect.into(),
        };
        input::changes(&patch, "--name or --role")?;
        session.show(User::update(&user, &patch)).await
    }
}

impl Text for User {
    fn text(&self) -> String {
        let left = if self.active { "" } else { "  (left)" };
        let role = role_name(self.role);
        format!(
            "{}  {}  {}  {role}{left}",
            self.username, self.name, self.email
        )
    }
}
