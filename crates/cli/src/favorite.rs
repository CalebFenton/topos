use clap::{Args, Subcommand, ValueEnum};
use topos_api::{Call, Favorite, Method, Ref};

use crate::input;
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// The issues, projects and views that you keep at hand in the browser. Nobody else sees them.
#[derive(Subcommand)]
pub enum Command {
    /// List your favorites: what each is, and its id.
    List,
    /// Add a favorite.
    #[command(after_help = "  toposctl favorite create view \"Urgent bugs\"")]
    Create(Target),
    /// Take a favorite off the list. The object itself stays.
    Delete(Target),
}

#[derive(Args)]
pub struct Target {
    /// issue, project or view.
    #[arg(value_name = "KIND", hide_possible_values = true)]
    kind: Kind,
    /// Issue key, or name of the project or view.
    #[arg(value_name = "NAME", value_parser = input::name)]
    name: Ref,
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Issue,
    Project,
    View,
}

impl Target {
    fn call<T>(&self, method: Method) -> Call<T> {
        let collection = match self.kind {
            Kind::Issue => "issues",
            Kind::Project => "projects",
            Kind::View => "views",
        };
        Call::new(method, ["favorites", collection, self.name.as_str()])
    }
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List => session.show(Favorite::list()).await,
            Self::Create(target) => {
                let call: Call<Favorite> = target.call(Method::Put);
                session.show(call).await
            }
            Self::Delete(target) => {
                let call = target.call(Method::Delete);
                let name = target.name.as_str();
                session.done(call, "Deleted", "favorite", name).await
            }
        }
    }
}

impl Text for Favorite {
    fn text(&self) -> String {
        let object = serde_json::json!(self.object);
        format!("{}  {}", object.as_str().unwrap_or_default(), self.id)
    }
}
