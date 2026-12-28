mod change;
mod comment;
mod connection;
mod cycle;
mod failure;
mod favorite;
mod file;
mod filter;
mod inbox;
mod input;
mod issue;
mod label;
mod link;
mod login;
mod mcp;
mod milestone;
mod output;
mod parse;
mod project;
mod relation;
mod retry_key;
mod search;
mod session;
mod status;
mod team;
mod token;
mod user;
mod view;
mod workspace;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::failure::Flags;
use crate::parse::Stop;
use crate::session::{ApiSession, CommandResult, Options};

// `help.txt` is its help.
#[derive(Parser)]
#[command(name = "toposctl", version, disable_help_flag = true)]
struct Cli {
    #[command(flatten)]
    options: Options,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(subcommand)]
    Issue(issue::Command),
    Search(search::Search),
    #[command(subcommand)]
    Comment(comment::Command),
    #[command(subcommand)]
    Link(link::Command),
    #[command(subcommand)]
    Relation(relation::Command),
    #[command(subcommand)]
    File(file::Command),
    #[command(subcommand)]
    Project(project::Command),
    #[command(subcommand)]
    Milestone(milestone::Command),
    #[command(subcommand)]
    Team(team::Command),
    #[command(subcommand)]
    Status(status::Command),
    #[command(subcommand)]
    Label(label::Command),
    #[command(subcommand)]
    Cycle(cycle::Command),
    #[command(subcommand)]
    View(view::Command),
    #[command(subcommand)]
    User(user::Command),
    #[command(subcommand)]
    Inbox(inbox::Command),
    #[command(subcommand)]
    Token(token::Command),
    #[command(subcommand)]
    Auth(login::Command),
    #[command(subcommand)]
    Favorite(favorite::Command),
    #[command(subcommand)]
    Workspace(workspace::Command),
    Changes(change::Changes),
    /// Serve MCP tools on stdin and stdout, with the login or token of every other command.
    Mcp,
    /// Print the skill file for agents.
    #[command(after_help = "  toposctl skill > ~/.agents/skills/topos/SKILL.md")]
    Skill,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().collect();
    let as_json = parse::asks_for_json(&arguments);
    let (cli, flags) = match parse::read(arguments) {
        Ok(read) => read,
        Err(Stop::Print(text)) => {
            output::line(text.trim_end());
            return ExitCode::SUCCESS;
        }
        Err(Stop::Wrong(failure)) => return failure.report(as_json, &Flags::new()),
    };
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failure.report(as_json, &flags),
    }
}

async fn run(cli: Cli) -> CommandResult {
    match cli.command {
        Command::Auth(command) => command.run(&cli.options).await,
        Command::Skill => {
            output::line(include_str!("skill.md").trim_end());
            Ok(())
        }
        command => command.run(&ApiSession::new(cli.options)?).await,
    }
}

impl Command {
    async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::Issue(command) => command.run(session).await,
            Self::Search(search) => search.run(session).await,
            Self::Comment(command) => command.run(session).await,
            Self::Link(command) => command.run(session).await,
            Self::Relation(command) => command.run(session).await,
            Self::File(command) => command.run(session).await,
            Self::Project(command) => command.run(session).await,
            Self::Milestone(command) => command.run(session).await,
            Self::Team(command) => command.run(session).await,
            Self::Status(command) => command.run(session).await,
            Self::Label(command) => command.run(session).await,
            Self::Cycle(command) => command.run(session).await,
            Self::View(command) => command.run(session).await,
            Self::User(command) => command.run(session).await,
            Self::Inbox(command) => command.run(session).await,
            Self::Token(command) => command.run(session).await,
            Self::Changes(changes) => changes.run(session).await,
            Self::Favorite(command) => command.run(session).await,
            Self::Workspace(command) => command.run(session).await,
            Self::Mcp => mcp::serve(session).await,
            // `run` in this file does these without a server.
            Self::Auth(_) | Self::Skill => Ok(()),
        }
    }
}
