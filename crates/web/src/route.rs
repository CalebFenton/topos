// Leading comment prevents pre-commit's shebang check from matching `#![expect(...)]`.
#![expect(
    unreachable_code,
    reason = "Routable's code after a route that takes any path"
)]

use dioxus::prelude::*;
use topos_replica::Address;

use crate::account::Home as HomePage;
use crate::github::GitHub;
use crate::inbox::Inbox;
use crate::issue_list::IssueList;
use crate::issue_page::IssuePage;
use crate::people::People as PeoplePage;
use crate::project_page::ProjectPage;
use crate::projects::Projects;
use crate::session::Session;
use crate::settings::Settings;
use crate::teams::Teams as TeamsPage;
use crate::tokens::Tokens as TokensPage;
use crate::trash::Trash;

#[derive(Clone, Debug, PartialEq, Routable)]
#[rustfmt::skip]
pub enum Route {
    #[route("/")]
    Home {},
    #[nest("/:workspace")]
        #[layout(Session)]
            #[route("/")]
            Start { workspace: String },
            #[route("/inbox")]
            Inbox { workspace: String },
            #[route("/issues?:..address")]
            Issues { workspace: String, address: Address },
            #[route("/issue/:issue")]
            IssuePage { workspace: String, issue: String },
            #[route("/projects")]
            Projects { workspace: String },
            #[route("/project/:project")]
            ProjectPage { workspace: String, project: String },
            #[route("/trash")]
            Trash { workspace: String },
            #[route("/settings")]
            Teams { workspace: String },
            #[route("/settings/people")]
            People { workspace: String },
            #[route("/settings/tokens")]
            Tokens { workspace: String },
            #[route("/settings/integrations")]
            Integrations { workspace: String },
        #[end_layout]
    #[end_nest]
    #[route("/:..path")]
    NotFound { path: Vec<String> },
}

impl Route {
    pub const fn first(workspace: String) -> Self {
        Self::Inbox { workspace }
    }

    pub fn issues(workspace: String, filter: &str) -> Self {
        let address = Address::filter(filter);
        Self::Issues { workspace, address }
    }

    pub const fn address(&self) -> Option<&Address> {
        match self {
            Self::Issues { address, .. } => Some(address),
            _ => None,
        }
    }
}

#[component]
fn Home() -> Element {
    rsx! {
        HomePage {}
    }
}

#[component]
fn Start(workspace: String) -> Element {
    use_effect(move || {
        navigator().replace(Route::first(workspace.clone()));
    });
    rsx! {}
}

#[component]
fn Issues(workspace: String, address: Address) -> Element {
    _ = workspace;
    rsx! {
        IssueList { address }
    }
}

#[component]
fn Teams(workspace: String) -> Element {
    rsx! {
        Settings { workspace, TeamsPage {} }
    }
}

#[component]
fn People(workspace: String) -> Element {
    rsx! {
        Settings { workspace, PeoplePage {} }
    }
}

#[component]
fn Tokens(workspace: String) -> Element {
    rsx! {
        Settings { workspace, TokensPage {} }
    }
}

#[component]
fn Integrations(workspace: String) -> Element {
    rsx! {
        Settings { workspace,
            GitHub {}
        }
    }
}

#[component]
fn NotFound(path: Vec<String>) -> Element {
    rsx! {
        main { class: "notice",
            h1 { "Page not found" }
            p { "No page at /{path.join(\"/\")}." }
            Link { to: Route::Home {}, "Back to workspaces" }
        }
    }
}
