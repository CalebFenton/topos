use dioxus::prelude::*;
use topos_api::replica::RequestError;
use topos_api::{
    AcceptInvitation, Account, Call, CodeId, CodeRequest, Name, PendingInvitation, SignIn,
    SignInCode, SignOut,
};

use crate::api::{Failure, api, client, use_form_request};
use crate::platform;
use crate::route::Route;

#[derive(Clone, Debug, PartialEq)]
enum AuthState {
    Loading,
    SignedOut,
    Unreachable(String),
    SignedIn(Account),
}

#[component]
pub fn Gate(children: Element) -> Element {
    let mut state = use_signal(|| AuthState::Loading);
    use_future(move || async move {
        state.set(match api(client()).send(&Account::get()).await {
            Ok(account) => AuthState::SignedIn(account),
            Err(RequestError::Refused(problem)) if problem.status == 401 => AuthState::SignedOut,
            Err(error) => AuthState::Unreachable(error.to_string()),
        });
    });
    match state() {
        AuthState::Loading => rsx! {},
        AuthState::SignedOut => rsx! {
            SignInPage { onsignedin: move |account| state.set(AuthState::SignedIn(account)) }
        },
        AuthState::Unreachable(reason) => rsx! {
            main { class: "notice",
                h1 { "Cannot reach server" }
                p { role: "alert", "{reason}" }
                button { onclick: move |_| platform::reload(), "Try again" }
            }
        },
        AuthState::SignedIn(account) => rsx! {
            Inside { account, {children} }
        },
    }
}

#[component]
fn Inside(account: Account, children: Element) -> Element {
    use_context_provider(|| Signal::new(account));
    children
}

const CODE_LENGTH: usize = 8;

/// Leaves out the spaces of a code that is typed or pasted in groups.
fn digits(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

#[component]
fn SignInPage(onsignedin: EventHandler<Account>) -> Element {
    let form = use_form_request();
    let mut email = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut asked = use_signal(|| None::<CodeId>);
    let ask = move |event: FormEvent| {
        event.prevent_default();
        let request = CodeRequest {
            email: email.peek().trim().to_owned().into(),
        };
        form.send(Account::request_code(&request), move |sent| {
            code.set(String::new());
            asked.set(Some(sent.id));
        });
    };
    let sign_in = move || {
        let Some(id) = *asked.peek() else { return };
        if form.busy() {
            return;
        }
        let digits = digits(&code.peek());
        let sign_in = SignIn {
            id,
            code: SignInCode(digits),
        };
        form.send(Account::sign_in(&sign_in), move |account| {
            onsignedin.call(account);
        });
    };
    rsx! {
        main { class: "notice",
            p { class: "brand",
                img { src: platform::ICON, alt: "" }
                "Topos"
            }
            h1 { "Sign in" }
            if asked().is_none() {
                p { "Enter your email to receive a sign-in code." }
                form { onsubmit: ask,
                    label { r#for: "email", "Email address" }
                    input {
                        id: "email",
                        r#type: "email",
                        autocomplete: "email",
                        autofocus: true,
                        required: true,
                        value: "{email}",
                        oninput: move |event| email.set(event.value()),
                    }
                    button { class: "main", disabled: form.busy(), "Send sign-in code" }
                }
            } else {
                p {
                    "If "
                    strong { "{email}" }
                    " belongs to a workspace, we sent an 8-digit code. Codes expire in 10 minutes."
                }
                form {
                    onsubmit: move |event| {
                        event.prevent_default();
                        sign_in();
                    },
                    label { r#for: "code", "Code" }
                    input {
                        id: "code",
                        class: "code",
                        inputmode: "numeric",
                        autocomplete: "one-time-code",
                        maxlength: 11,
                        required: true,
                        value: "{code}",
                        onmounted: move |event| async move {
                            _ = event.data().set_focus(true).await;
                        },
                        oninput: move |event| {
                            let before = digits(&code.replace(event.value()));
                            let now = digits(&event.value());
                            if now.len() == CODE_LENGTH && now != before {
                                sign_in();
                            }
                        },
                    }
                    button { class: "main", disabled: form.busy(), "Sign in" }
                }
                button {
                    class: "quiet",
                    onclick: move |_| {
                        form.dismiss();
                        asked.set(None);
                    },
                    "Change email or resend code"
                }
            }
            Failure { form }
        }
    }
}

#[component]
pub fn Home() -> Element {
    let account: Signal<Account> = use_context();
    let Account {
        email,
        workspaces,
        invitations,
    } = account();
    let only = match (&workspaces[..], &invitations[..]) {
        ([only], []) => Some(only.slug.clone()),
        _ => None,
    };
    use_effect(move || {
        if let Some(workspace) = only.clone() {
            navigator().replace(Route::first(workspace));
        }
    });
    rsx! {
        main { class: "notice",
            if workspaces.is_empty() && invitations.is_empty() {
                h1 { "No workspaces" }
                p {
                    "No workspace invitation found for "
                    strong { "{email}" }
                    ". Ask a workspace admin to invite this address, then reload the page."
                }
            }
            for invitation in invitations {
                Invited { key: "{invitation.slug}", invitation }
            }
            if !workspaces.is_empty() {
                h1 { "Your workspaces" }
                ul { class: "workspaces",
                    for workspace in workspaces {
                        li { key: "{workspace.slug}",
                            a { href: "/{workspace.slug}", "{workspace.name}" }
                        }
                    }
                }
            }
            SignOutButton { everywhere: false }
        }
    }
}

#[component]
fn Invited(invitation: PendingInvitation) -> Element {
    let form = use_form_request();
    let mut name = use_signal(String::new);
    let slug = invitation.slug.clone();
    let join = move |event: FormEvent| {
        event.prevent_default();
        let Some(name) = form.parse::<Name>(&name.peek()) else {
            return;
        };
        let accept = AcceptInvitation {
            workspace_slug: slug.clone(),
            name,
            username: None.into(),
        };
        let page = format!("/{slug}");
        form.send(Account::join(&accept), move |_| platform::open(&page));
    };
    let slug = invitation.slug.clone();
    rsx! {
        section {
            h1 { "Join {invitation.name}" }
            p { "Invited by {invitation.invited_by}." }
            form { onsubmit: join,
                label { r#for: "name-{slug}", "Display name" }
                input {
                    id: "name-{slug}",
                    autocomplete: "name",
                    maxlength: 100,
                    required: true,
                    oninput: move |event| name.set(event.value()),
                }
                button { class: "main", disabled: form.busy(), "Join" }
            }
            button {
                class: "quiet",
                onclick: move |_| {
                    form.send(Account::decline(&slug), |()| platform::open("/"));
                },
                "Decline"
            }
            Failure { form }
        }
    }
}

#[component]
pub fn SignOutButton(everywhere: bool) -> Element {
    let form = use_form_request();
    let sign_out: Call<()> = Account::sign_out(&SignOut { everywhere });
    rsx! {
        button {
            class: "quiet",
            title: if everywhere { "Sign out of all browsers" },
            onclick: move |_| form.send(sign_out.clone(), |()| platform::open("/")),
            if everywhere {
                "Sign out everywhere"
            } else {
                "Sign out"
            }
        }
        Failure { form }
    }
}
