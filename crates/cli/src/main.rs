mod call;
mod change;
mod comment;
mod connection;
mod cycle;
mod failure;
mod file;
mod filter;
mod import;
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
mod search;
mod status;
mod team;
mod token;
mod topos;
mod user;
mod view;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::parse::Stop;
use crate::topos::{Done, Options, Topos};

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
    Changes(change::Changes),
    Call(call::Operate),
    /// Print the workspace as NDJSON, for `toposctl import`.
    Export,
    Import(import::Import),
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
        Err(Stop::Wrong(failure)) => return failure.report(as_json),
    };
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failure.in_flags(&flags).report(as_json),
    }
}

async fn run(cli: Cli) -> Done {
    match cli.command {
        Command::Auth(command) => command.run(&cli.options).await,
        Command::Skill => {
            output::line(include_str!("skill.md").trim_end());
            Ok(())
        }
        Command::Call(operate) if operate.asks_for_itself() => {
            let mut root = parse::tree();
            root.build();
            let call = root.find_subcommand_mut("call");
            let help = call.map(clap::Command::render_help);
            output::line(help.unwrap_or_default().to_string().trim_end());
            Ok(())
        }
        command => command.run(&Topos::new(cli.options)?).await,
    }
}

impl Command {
    async fn run(self, topos: &Topos) -> Done {
        match self {
            Self::Issue(command) => command.run(topos).await,
            Self::Search(search) => search.run(topos).await,
            Self::Comment(command) => command.run(topos).await,
            Self::Link(command) => command.run(topos).await,
            Self::Relation(command) => command.run(topos).await,
            Self::File(command) => command.run(topos).await,
            Self::Project(command) => command.run(topos).await,
            Self::Milestone(command) => command.run(topos).await,
            Self::Team(command) => command.run(topos).await,
            Self::Status(command) => command.run(topos).await,
            Self::Label(command) => command.run(topos).await,
            Self::Cycle(command) => command.run(topos).await,
            Self::View(command) => command.run(topos).await,
            Self::User(command) => command.run(topos).await,
            Self::Inbox(command) => command.run(topos).await,
            Self::Token(command) => command.run(topos).await,
            Self::Changes(changes) => changes.run(topos).await,
            Self::Call(operate) => operate.run(topos).await,
            Self::Export => topos.copy(&topos_api::Import::export()).await,
            Self::Import(import) => import.run(topos).await,
            Self::Mcp => Ok(mcp::serve(topos).await?),
            // `run` in this file does these without a server.
            Self::Auth(_) | Self::Skill => Ok(()),
        }
    }
}
