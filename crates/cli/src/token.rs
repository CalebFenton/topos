use clap::Subcommand;
use topos_api::{Call, Me, Ref, Token};

use crate::failure::Failure;
use crate::input;
use crate::login::token_text;
use crate::output::{Text, at};
use crate::session::{ApiSession, CommandResult};

/// Your API tokens. A person makes one in the browser, on the page Tokens.
#[derive(Subcommand)]
pub enum Command {
    /// List your tokens: name, kind, last use.
    List,
    /// Show one of your tokens.
    Get {
        /// Token, or me.
        #[arg(value_name = "NAME", value_parser = input::name)]
        token: Ref,
    },
    /// Revoke one of your tokens. An agent can revoke only its own: me.
    Delete {
        /// Token, or me.
        #[arg(value_name = "NAME", value_parser = input::name)]
        token: Ref,
    },
    /// Say where a person makes a token.
    #[command(hide = true)]
    Create {
        /// Anything.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
        words: Vec<String>,
    },
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List => session.show(Token::list()).await,
            Self::Get { token } => {
                session
                    .show(Call::<Token>::get(["tokens", token.as_str()]))
                    .await
            }
            Self::Delete { token } => {
                let call = Token::delete(&token);
                session.done(call, "Revoked", "token", token.as_str()).await
            }
            Self::Create { words: _ } => Err(made_by_a_person(session).await),
        }
    }
}

/// The server refuses this to every token, so that a stolen one cannot make another.
async fn made_by_a_person(session: &ApiSession) -> Failure {
    match session.send(&Me::get()).await {
        Ok(me) => Failure::auth(format!(
            "A token cannot make a token. Ask your person to make one at {}/{}/settings/tokens",
            session.server(),
            me.workspace
        )),
        Err(error) => error.into(),
    }
}

impl Text for Token {
    fn text(&self) -> String {
        let used = self.last_used_at.map_or_else(|| "never".to_owned(), at);
        let ends = self.expires_at.map(|end| format!("  expires: {}", at(end)));
        let ends = ends.unwrap_or_default();
        format!(
            "{}  last used: {used}{ends}",
            token_text(&self.name, self.kind)
        )
    }
}
