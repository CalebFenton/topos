use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use clap::{Args, Parser, Subcommand};
use sqlx::PgPool;
use sqlx::postgres::PgConnectOptions;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;
use topos_api::{File, Name, TokenKind, Username};
use topos_server::{Disk, Limits, Mail, Model, Most, read_issues};
use topos_store::Store;
use topos_store::workspace::{self, NewWorkspace, OperatorToken};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the API and browser files until SIGTERM.
    Serve(Serve),
    /// Run database migrations for this build.
    Migrate(Owner),
    /// Create a workspace and its first admin, and print an API token.
    CreateWorkspace(CreateWorkspace),
    /// Mint an API token for an active workspace member and print it.
    CreateToken(CreateToken),
    /// Prepare a restored backup before starting `serve`.
    AfterRestore(Owner),
    /// Print the OpenAPI document served at /api/v1/openapi.json.
    Openapi,
}

#[derive(Args)]
struct Serve {
    /// Database connection URL for the `topos_app` role (owns no tables).
    #[arg(long, env = "TOPOS_DATABASE_URL", hide_env_values = true)]
    database_url: PgConnectOptions,
    /// Maximum database connections (one listens for changes; the rest serve requests).
    #[arg(long, env = "TOPOS_DATABASE_CONNECTIONS", default_value_t = 16,
        value_parser = clap::value_parser!(u32).range(2..))]
    database_connections: u32,
    /// Address to listen on, such as 127.0.0.1:7310.
    #[arg(long, env = "TOPOS_LISTEN")]
    listen: SocketAddr,
    /// Public base URL, such as <https://topos.example>.
    #[arg(long, env = "TOPOS_PUBLIC_URL")]
    public_url: String,
    /// Directory containing the built browser assets.
    #[arg(long, env = "TOPOS_WEB_DIR")]
    web_dir: PathBuf,
    /// Directory containing the embedding model produced by `scripts/model`.
    #[arg(long, env = "TOPOS_MODEL_DIR")]
    model_dir: PathBuf,
    /// Directory for uploaded files (back up together with the database).
    #[arg(long, env = "TOPOS_FILES_DIR")]
    files_dir: PathBuf,
    /// Per-workspace file storage limit in GB.
    #[arg(long, env = "TOPOS_FILES_GB", default_value_t = 20)]
    files_gb: u32,
    /// SMTP URL (`smtp://...` or `smtps://...`), or `log` to write mail to logs (development only).
    #[arg(long, env = "TOPOS_MAIL_URL", hide_env_values = true)]
    mail_url: String,
    /// Mail sender header, such as "Topos <topos@example.com>".
    #[arg(long, env = "TOPOS_MAIL_FROM")]
    mail_from: String,
    /// Seconds an unread notification waits before Topos mails a digest.
    #[arg(long, env = "TOPOS_MAIL_DELAY", default_value_t = 1800,
        value_parser = clap::value_parser!(u32).range(1..=86400))]
    mail_delay: u32,
}

#[derive(Args)]
struct Owner {
    /// Database connection URL for the table-owning role.
    #[arg(long, env = "TOPOS_OWNER_DATABASE_URL", hide_env_values = true)]
    owner_database_url: PgConnectOptions,
}

#[derive(Args)]
struct CreateWorkspace {
    #[command(flatten)]
    owner: Owner,
    /// Lowercase letters, digits, and hyphens; used in URLs.
    #[arg(long)]
    slug: String,
    #[arg(long)]
    name: String,
    /// Email address of the first admin.
    #[arg(long)]
    email: String,
    #[arg(long)]
    username: Username,
    /// Display name of the first admin (defaults to `username`).
    #[arg(long)]
    person: Option<String>,
    /// Token name recorded on its writes.
    #[arg(long, default_value = "operator")]
    token: String,
    /// Create an `agent` token instead of a `person` token.
    #[arg(long)]
    agent: bool,
}

#[derive(Args)]
struct CreateToken {
    #[command(flatten)]
    owner: Owner,
    /// Workspace slug.
    #[arg(long)]
    workspace: String,
    /// Active member username or email address.
    #[arg(long)]
    user: String,
    /// Token name recorded on its writes.
    #[arg(long)]
    name: Name,
    /// Token kind: `agent`, `person`, or `read_only`.
    #[arg(long, default_value = "agent", value_parser = parse_token_kind)]
    kind: TokenKind,
}

fn parse_token_kind(value: &str) -> Result<TokenKind, &'static str> {
    match value {
        "agent" => Ok(TokenKind::Agent),
        "person" => Ok(TokenKind::Person),
        "read_only" => Ok(TokenKind::ReadOnly),
        _ => Err("expected `agent`, `person`, or `read_only`"),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Serve(options) => serve(options).await,
        Command::Migrate(owner) => {
            let pool = owner.connect().await?;
            topos_store::migrate(&pool)
                .await
                .map_err(anyhow::Error::msg)
        }
        Command::CreateWorkspace(options) => create_workspace(options).await,
        Command::CreateToken(options) => create_token(options).await,
        Command::AfterRestore(owner) => {
            done(workspace::after_restore(&owner.connect().await?).await)
        }
        Command::Openapi => {
            println!("{:#}", topos_server::document());
            Ok(())
        }
    }
}

impl Owner {
    async fn connect(self) -> anyhow::Result<PgPool> {
        // Fail fast on DDL locks so migrations do not stall live requests.
        let login = self.owner_database_url;
        let login = login.options([("lock_timeout", "5s"), ("statement_timeout", "10min")]);
        let pool = PgPool::connect_with(login).await;
        pool.context("connecting to TOPOS_OWNER_DATABASE_URL")
    }
}

async fn create_workspace(options: CreateWorkspace) -> anyhow::Result<()> {
    let owner = options.owner.connect().await?;
    let username = options.username.into_inner();
    let new = NewWorkspace {
        slug: options.slug,
        name: options.name,
        email: options.email,
        person: options.person.unwrap_or_else(|| username.clone()),
        username,
        token: options.token,
        agent: options.agent,
    };
    println!("{}", done(workspace::create(&owner, new).await)?);
    Ok(())
}

async fn create_token(options: CreateToken) -> anyhow::Result<()> {
    let owner = options.owner.connect().await?;
    let new = OperatorToken {
        workspace: options.workspace,
        user: options.user,
        name: options.name,
        kind: options.kind,
    };
    println!("{}", done(workspace::create_token(&owner, new).await)?);
    Ok(())
}

fn done<T>(result: Result<T, topos_store::Error>) -> anyhow::Result<T> {
    result.map_err(|error| match error {
        topos_store::Error::Refused(problem) => problem.into(),
        topos_store::Error::Database(error) => error.into(),
    })
}

/// Timeout per database operation.
const PATIENCE: Duration = Duration::from_secs(10);

/// Grace period for in-flight requests and mail after SIGTERM.
const DRAIN: Duration = Duration::from_secs(10);

async fn serve(options: Serve) -> anyhow::Result<()> {
    tracing_subscriber::fmt().json().init();
    std::panic::set_hook(Box::new(|panic| tracing::error!(%panic, "a panic")));

    let from = options.mail_from.parse().context("TOPOS_MAIL_FROM")?;
    let mail = Mail::new(&options.mail_url, from, PATIENCE).context("TOPOS_MAIL_URL")?;
    let connections = options.database_connections;
    let store = Store::new(
        options.database_url,
        connections,
        &options.public_url,
        PATIENCE,
    );
    tokio::spawn({
        let store = store.clone();
        async move { store.listen().await }
    });
    let most = Most {
        of_file: File::MOST,
        of_workspace: u64::from(options.files_gb) * 1_000_000_000,
    };
    let disk = Disk::open(options.files_dir, most);
    let disk = disk.context("writing to the directory of TOPOS_FILES_DIR")?;
    let stopping = CancellationToken::new();
    let clock = tokio::spawn(topos_server::keep_time(
        store.clone(),
        disk.clone(),
        mail.clone(),
        Duration::from_secs(options.mail_delay.into()),
        stopping.clone(),
    ));
    let model = Model::load(&options.model_dir).context("loading the model of TOPOS_MODEL_DIR")?;
    tokio::spawn(read_issues(store.clone(), model.clone(), stopping.clone()));
    let limits = Limits::default();
    let web = &options.web_dir;
    let app = topos_server::router(store, model, mail, disk, limits, web, stopping.clone());
    let listener = TcpListener::bind(options.listen)
        .await
        .with_context(|| format!("listening on {}", options.listen))?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    tracing::info!(address = %listener.local_addr()?, "listening");

    let serving = axum::serve(listener, app)
        .with_graceful_shutdown(stopping.clone().cancelled_owned())
        .into_future();
    tokio::pin!(serving);
    tokio::select! {
        done = &mut serving => return Ok(done?),
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
    tracing::info!("stopping");
    stopping.cancel();
    let ended = async { tokio::join!(serving, clock) };
    let Ok((served, clock)) = tokio::time::timeout(DRAIN, ended).await else {
        tracing::warn!("a request or a mail was still open after {DRAIN:?}");
        return Ok(());
    };
    clock?;
    Ok(served?)
}
