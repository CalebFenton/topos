use dioxus::prelude::*;
use topos_api::GitHub as Connection;

use crate::api::{Failure, use_form_request};
use crate::delete::Delete;
use crate::format::When;
use crate::platform;
use crate::settings::{day, use_admin};

#[component]
pub fn GitHub() -> Element {
    let admin = use_admin();
    let form = use_form_request();
    let mut now = use_signal(|| None::<Connection>);
    let read = move || {
        form.send(Connection::get(), move |read| {
            // Preserve the one-time secret across refreshes while `connectedAt` matches.
            let shown = now.peek().clone();
            let same = shown.filter(|shown| shown.connected_at == read.connected_at);
            let secret = same.and_then(|shown| shown.secret);
            now.set(Some(Connection { secret, ..read }));
        });
    };
    use_hook(read);
    let connect = move |_| form.send(Connection::connect(), move |made| now.set(Some(made)));
    rsx! {
        section {
            h2 { "GitHub" }
            p { class: "soft",
                "Pull requests referencing an issue key (e.g. ENG-12) in the title or branch are linked automatically. Draft PRs move issues to the first started status, open PRs to the first review status (or started status if none exists), and merged PRs to the first completed status. Fork pull requests are ignored."
            }
            Failure { form }
            if let Some(github) = now() {
                ConnectionState { github: github.clone(), onlook: move |()| read() }
                if admin() {
                    if let Some(secret) = github.secret.clone() {
                        WebhookSetup { url: github.url.clone(), secret }
                    }
                    if github.connected_at.is_none() {
                        button {
                            class: "main",
                            disabled: form.busy(),
                            onclick: connect,
                            "Connect GitHub"
                        }
                    } else {
                        Delete {
                            what: "GitHub integration",
                            ondelete: move |()| form.send(Connection::disconnect(), move |()| read()),
                            "Revokes the webhook secret. Reconnecting requires updating all GitHub webhooks."
                        }
                    }
                } else {
                    p { class: "soft", "Requires admin permissions." }
                }
            }
        }
    }
}

#[component]
fn ConnectionState(github: Connection, onlook: EventHandler) -> Element {
    rsx! {
        p { role: "status",
            match (github.connected_at, github.last_call_at) {
                (None, _) => rsx! { "Not connected." },
                (Some(since), None) => rsx! {
                    "Created {day(since)}. Waiting for first webhook delivery. "
                    button { onclick: move |_| onlook.call(()), "Refresh status" }
                },
                (Some(_), Some(last)) => rsx! {
                    "Connected. Last webhook "
                    When { at: last }
                    "."
                },
            }
        }
    }
}

#[component]
fn WebhookSetup(url: String, secret: String) -> Element {
    rsx! {
        div { class: "made", role: "status",
            p {
                strong { "Copy this secret now." }
                " It will not be shown again."
            }
            p { "In GitHub, go to organization or repository Settings → Webhooks → Add webhook and enter:" }
            Copied { name: "Payload URL", text: url }
            p { "Content type: " code { "application/json" } }
            Copied { name: "Secret", text: secret }
            p { "Events: Select individual events → Pull requests." }
            p { class: "soft",
                "GitHub must reach this URL from the public internet. Replace the host if Topos uses a different external address."
            }
        }
    }
}

#[component]
pub fn Copied(name: &'static str, text: String) -> Element {
    let mut copied = use_signal(|| false);
    let shown = text.clone();
    rsx! {
        p { "{name}" }
        code { class: "secret", "{shown}" }
        button {
            "aria-label": "Copy {name}",
            onclick: move |_| {
                let text = text.clone();
                async move { copied.set(platform::copy(&text).await) }
            },
            if copied() { "Copied" } else { "Copy" }
        }
    }
}
