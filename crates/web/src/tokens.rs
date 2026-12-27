use dioxus::prelude::*;
use jiff::{SignedDuration, Timestamp};
use topos_api::{NewToken, Token, TokenKind};

use crate::call::{Failure, use_calls};
use crate::platform;
use crate::settings::day;

struct Words {
    kind: TokenKind,
    name: &'static str,
    about: &'static str,
}

const KINDS: [Words; 3] = [
    Words {
        kind: TokenKind::Agent,
        name: "Agent",
        about: "Read and write issues. Actions are marked as agent activity. Cannot manage people or tokens.",
    },
    Words {
        kind: TokenKind::ReadOnly,
        name: "Read only",
        about: "Read-only access to the workspace. Suitable for review agents.",
    },
    Words {
        kind: TokenKind::Person,
        name: "Person",
        about: "Full access as your user account. Do not use for untrusted agents.",
    },
];

fn kind_name(kind: TokenKind) -> &'static str {
    let mut kinds = KINDS.iter();
    kinds
        .find(|words| words.kind == kind)
        .map_or("", |words| words.name)
}

/// Token lifetimes in days (`None` = no expiry).
const LIVES: [(Option<i64>, &str); 4] = [
    (None, "Never"),
    (Some(30), "30 days"),
    (Some(90), "90 days"),
    (Some(365), "1 year"),
];

#[component]
pub fn Tokens() -> Element {
    let calls = use_calls();
    let mut tokens = use_signal(|| None::<Vec<Token>>);
    let mut made = use_signal(|| None::<Token>);
    let read = move || calls.send(Token::list(), move |page| tokens.set(Some(page.items)));
    use_hook(read);
    let revoke = move |token: Token| {
        calls.send(Token::delete(&token.id.to_string().into()), move |()| {
            if made.peek().as_ref().is_some_and(|made| made.id == token.id) {
                made.set(None);
            }
            read();
        });
    };
    rsx! {
        section {
            h2 { "Tokens" }
            p { class: "soft", "API tokens grant CLI and agent access to this workspace." }
            Failure { calls }
            if let Some(token) = made() {
                Made { token }
            }
            if let Some(tokens) = tokens() {
                if tokens.is_empty() {
                    p { class: "soft", "No API tokens." }
                } else {
                    table {
                        thead {
                            tr {
                                th { "Name" }
                                th { "Kind" }
                                th { "Created" }
                                th { "Last used" }
                                th { "Expires" }
                                th {}
                            }
                        }
                        tbody {
                            for token in tokens {
                                tr { key: "{token.id}",
                                    td { "{token.name}" }
                                    td { "{kind_name(token.kind)}" }
                                    td { "{day(token.created_at)}" }
                                    td { "{token.last_used_at.map_or_else(|| \"Never\".to_owned(), day)}" }
                                    td { "{ends(&token)}" }
                                    td { class: "act",
                                        button {
                                            "aria-label": "Revoke {token.name}",
                                            onclick: move |_| revoke(token.clone()),
                                            "Revoke"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        New {
            onmade: move |token| {
                made.set(Some(token));
                read();
            },
        }
    }
}

fn ends(token: &Token) -> String {
    match token.expires_at {
        None => "Never".to_owned(),
        Some(at) if at <= Timestamp::now() => format!("Expired {}", day(at)),
        Some(at) => day(at),
    }
}

#[component]
fn Made(token: Token) -> Element {
    let secret = token.secret.unwrap_or_default();
    let mut copied = use_signal(|| false);
    let text = secret.clone();
    rsx! {
        div { class: "made", role: "status",
            p {
                strong { "Copy this token now." }
                " It will not be shown again."
            }
            code { class: "secret", "{secret}" }
            button {
                class: "main",
                onclick: move |_| {
                    let text = text.clone();
                    async move { copied.set(platform::copy(&text).await) }
                },
                if copied() { "Copied" } else { "Copy" }
            }
            p {
                "Run "
                code { "toposctl auth login {platform::server()}" }
                " and paste the token."
            }
        }
    }
}

#[component]
fn New(onmade: EventHandler<Token>) -> Element {
    let calls = use_calls();
    let mut name = use_signal(String::new);
    let mut kind = use_signal(|| TokenKind::Agent);
    let mut life = use_signal(|| 0);
    let make = move |event: FormEvent| {
        event.prevent_default();
        let Some(name_) = calls.read(&name.peek()) else {
            return;
        };
        let days = LIVES.get(life()).and_then(|(days, _)| *days);
        let new = NewToken {
            name: name_,
            kind: kind(),
            expires_at: days
                .map(|days| Timestamp::now() + SignedDuration::from_hours(24 * days))
                .into(),
        };
        calls.send(Token::create(&new), move |token| {
            name.set(String::new());
            onmade.call(token);
        });
    };
    rsx! {
        section {
            h2 { "New token" }
            form { class: "stack", onsubmit: make,
                label { r#for: "token-name", "Name" }
                input {
                    id: "token-name",
                    autocomplete: "off",
                    spellcheck: false,
                    maxlength: 100,
                    placeholder: "claude-code@laptop",
                    required: true,
                    value: "{name}",
                    oninput: move |event| name.set(event.value()),
                }
                fieldset {
                    legend { "Kind" }
                    for words in &KINDS {
                        label { key: "{words.name}",
                            input {
                                r#type: "radio",
                                name: "kind",
                                checked: kind() == words.kind,
                                onchange: move |_| kind.set(words.kind),
                            }
                            span {
                                strong { "{words.name}" }
                                " {words.about}"
                            }
                        }
                    }
                }
                label { r#for: "token-life", "Expiration" }
                select {
                    id: "token-life",
                    onchange: move |event| life.set(event.value().parse().unwrap_or(0)),
                    for (place, (_, name)) in LIVES.iter().enumerate() {
                        option { key: "{place}", value: "{place}", selected: place == life(), "{name}" }
                    }
                }
                button { class: "main", disabled: calls.busy(), "Create token" }
            }
            Failure { calls }
        }
    }
}
