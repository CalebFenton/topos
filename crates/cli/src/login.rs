use std::io::{IsTerminal as _, Read as _};

use clap::Subcommand;
use serde_json::json;
use topos_api::{Call, Client, ClientError, Me, ProblemType, Role, Token, TokenKind};

use crate::connection::{Connection, HOW, Login, Secret, named_server, origin};
use crate::failure::Failure;
use crate::output::{line, note};
use crate::session::{CommandResult, Options};

/// Sign in, and see who you are.
#[derive(Subcommand)]
pub enum Command {
    /// Save a token for later commands. It is read from stdin, or typed. A person makes it in
    /// Topos, on the page Tokens.
    #[command(after_help = "  toposctl auth login https://topos.example.com/acme < token.txt")]
    Login {
        /// Address of any page of the workspace.
        #[arg(value_name = "URL")]
        url: Option<String>,
    },
    /// Show the server, workspace, person and token in use, and where they come from.
    Status,
    /// Revoke the saved token and delete it here.
    Logout,
}

impl Command {
    pub async fn run(self, options: &Options) -> CommandResult {
        match self {
            Self::Login { url } => login(url, options).await,
            Self::Status => status(options).await,
            Self::Logout => logout(options).await,
        }
    }
}

fn client(server: &str, token: &Secret) -> Client {
    Client::new(server, Some(token.expose().to_owned()))
}

async fn login(url: Option<String>, options: &Options) -> CommandResult {
    Login::can_be_kept()?;
    let server = match url {
        Some(url) => Some(
            origin(&url)
                .ok_or_else(|| Failure::usage(format!("\"{url}\" is not an http or https URL.")))?,
        ),
        None => named_server()?,
    };
    let server = server.ok_or_else(|| Failure::usage(format!("Which server? {HOW}")))?;
    let token = read_token(&server)?;
    let me = client(&server, &token).send(&Me::get()).await?;
    let file = Login { server, token }.keep();
    let file = file.map_err(|e| Failure::io("The token works and cannot be saved", &e))?;
    let is_person = me.token.as_ref().map(|token| token.kind) == Some(TokenKind::Person);
    if options.json() {
        line(&json!({ "signedIn": true, "me": me, "file": file }).to_string());
        return Ok(());
    }
    line(&format!("Signed in as {}.", who(&me)));
    note(&format!("Saved in {}.", file.display()));
    if is_person {
        note(
            "This token is a person's: whoever uses it can invite and remove people as you, and \
             its writes show as yours. For an agent, make one of kind `agent`.",
        );
    }
    Ok(())
}

/// Never an argument, because process lists and shell histories show those.
fn read_token(server: &str) -> Result<Secret, Failure> {
    let failed = |error: std::io::Error| Failure::io("No token was read", &error);
    let text = if std::io::stdin().is_terminal() {
        note("Make a token of kind `agent` in Topos, on the page Tokens.");
        rpassword::prompt_password(format!("Token for {server}: ")).map_err(failed)?
    } else {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).map_err(failed)?;
        text
    };
    match text.trim() {
        "" => Err(Failure::usage(
            "stdin was empty. It takes the token: toposctl auth login URL < TOKEN-FILE",
        )),
        token => Ok(Secret::new(token.to_owned())),
    }
}

async fn status(options: &Options) -> CommandResult {
    let Connection {
        server,
        token,
        source,
    } = Connection::find()?;
    let me = client(&server, &token).send(&Me::get()).await?;
    if options.json() {
        let status = json!({
            "server": server, "workspace": me.workspace, "user": me.user, "role": me.role,
            "token": me.token, "source": source.to_string(),
        });
        line(&crate::output::without_nulls(status).to_string());
        return Ok(());
    }
    let token = me.token.as_ref();
    let token = token.map_or_else(String::new, |token| token_text(&token.name, token.kind));
    line(&format!(
        "user: {} ({})\nworkspace: {}\nserver: {server}\ntoken: {token}\nfrom: {source}",
        me.user,
        role_name(me.role),
        me.workspace,
    ));
    Ok(())
}

async fn logout(options: &Options) -> CommandResult {
    let say = |text: &str, signed_out: bool| {
        line(&if options.json() {
            json!({ "signedOut": signed_out }).to_string()
        } else {
            text.to_owned()
        });
    };
    let Some((login, file)) = Login::kept()? else {
        say("No login is saved.", false);
        return Ok(());
    };
    let me: Call<()> = Token::delete(&"me".into());
    let revoked = client(&login.server, &login.token).send(&me).await;
    if let Err(ClientError::NoAnswer { .. }) = revoked {
        // Keep the file, so that a retry can still revoke the token.
        return Ok(revoked?);
    }
    std::fs::remove_file(file).map_err(|e| Failure::io("The login is still there", &e))?;
    match revoked {
        Err(ClientError::Refused(problem)) if problem.r#type != ProblemType::Unauthenticated => {
            note("The login is deleted here, and the token still works: revoke it in Topos.");
            Err((*problem).into())
        }
        _ => {
            say("Signed out. The token is revoked.", true);
            Ok(())
        }
    }
}

fn who(me: &Me) -> String {
    let token = me.token.as_ref();
    let token = token.map(|token| format!(", with {}", token_text(&token.name, token.kind)));
    let (user, role, token) = (&me.user, role_name(me.role), token.unwrap_or_default());
    format!("{user} in {}, {role}{token}", me.workspace)
}

pub const fn role_name(role: Role) -> &'static str {
    match role {
        Role::Admin => "admin",
        Role::Member => "member",
    }
}

pub fn token_text(name: &str, kind: TokenKind) -> String {
    let kind = match kind {
        TokenKind::Agent => "agent",
        TokenKind::ReadOnly => "read_only",
        TokenKind::Person => "person",
    };
    format!("{name}  {kind}")
}
