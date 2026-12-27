use dioxus::prelude::*;
use topos_api::{Email, Invitation, Invitations, NewInvitations, Role, User, UserPatch};

use crate::call::{Failure, use_calls};
use crate::icons::Avatar;
use crate::platform;
use crate::session::Workspace;
use crate::settings::day;

#[component]
pub fn People() -> Element {
    let Workspace { replica, .. } = use_context();
    let replica = replica.read();
    let names = replica.names();
    let Some(me) = names.me.and_then(|me| names.user_of(me)) else {
        return rsx! {};
    };
    let admin = me.role == Role::Admin;
    let members: Vec<_> = names.users.iter().filter(|user| user.active).collect();
    let invited = members.len();
    rsx! {
        section {
            h2 { "People" }
            table {
                thead {
                    tr {
                        th { "Name" }
                        th { "Username" }
                        th { "Email" }
                        th { "Role" }
                        th {}
                    }
                }
                tbody {
                    for user in members {
                        Member {
                            key: "{user.id}",
                            user: user.clone(),
                            admin,
                            itself: user.id == me.id,
                        }
                    }
                }
            }
        }
        // Pass member count so `Invited` refetches open invitations when someone joins.
        Invited { admin, members: invited }
        You { me: me.clone() }
    }
}

const fn role_name(role: Role) -> &'static str {
    match role {
        Role::Admin => "Admin",
        Role::Member => "Member",
    }
}

#[component]
fn Roles(id: String, label: String, role: Role, onchange: EventHandler<Role>) -> Element {
    rsx! {
        select {
            id,
            "aria-label": label,
            onchange: move |event| {
                let admin = event.value() == role_name(Role::Admin);
                onchange.call(if admin { Role::Admin } else { Role::Member });
            },
            for choice in [Role::Member, Role::Admin] {
                option { key: "{role_name(choice)}", selected: choice == role, "{role_name(choice)}" }
            }
        }
    }
}

#[component]
fn Member(user: User, admin: bool, itself: bool) -> Element {
    let calls = use_calls();
    let mut asking = use_signal(|| false);
    let handle: topos_api::Ref = user.id.to_string().into();
    let removed = handle.clone();
    let remove = move |_| {
        calls.send(User::remove(&removed), move |_| {
            if itself {
                platform::open("/");
            }
        });
    };
    let change = use_callback(move |role| {
        let patch = UserPatch {
            role: Some(role).into(),
            ..UserPatch::default()
        };
        calls.send(User::update(&handle, &patch), |_| {});
    });
    rsx! {
        tr {
            td {
                span { class: "who",
                    Avatar { name: user.name.clone(), username: user.username.clone() }
                    "{user.name}"
                }
            }
            td { "{user.username}" }
            td { "{user.email}" }
            td {
                if admin {
                    // Key on failure state so `<select>` remounts and reverts to `user.role` after a refusal.
                    for refused in [calls.failure().is_some()] {
                        Roles {
                            key: "{refused}",
                            id: "role-{user.id}",
                            label: "Role for {user.name}",
                            role: user.role,
                            onchange: change,
                        }
                    }
                } else {
                    "{role_name(user.role)}"
                }
            }
            td { class: "act",
                if asking() {
                    span {
                        if itself {
                            "You will lose access and your tokens will be revoked."
                        } else {
                            "{user.name} will lose access and their tokens will be revoked."
                        }
                    }
                    button { class: "danger", disabled: calls.busy(), onclick: remove,
                        if itself { "Leave" } else { "Remove" }
                    }
                    button { onclick: move |_| asking.set(false), "Cancel" }
                } else if itself {
                    button { onclick: move |_| asking.set(true), "Leave" }
                } else if admin {
                    button {
                        "aria-label": "Remove {user.name}",
                        onclick: move |_| asking.set(true),
                        "Remove"
                    }
                }
                Failure { calls }
            }
        }
    }
}

#[component]
fn Invited(admin: bool, members: ReadSignal<usize>) -> Element {
    let calls = use_calls();
    let mut open = use_signal(Vec::<Invitation>::new);
    let mut unsent = use_signal(String::new);
    let read = move || {
        calls.send(Invitation::list(), move |page| open.set(page.items));
    };
    use_effect(move || {
        members();
        read();
    });
    let invited = move |made: Invitations| {
        let failed = made
            .items
            .iter()
            .filter(|made| made.email_sent == Some(false));
        let failed: Vec<_> = failed.map(|made| made.email.as_str()).collect();
        unsent.set(failed.join(", "));
        read();
    };
    let withdraw = move |email: String| {
        calls.send(Invitation::delete(&email.into()), move |()| read());
    };
    rsx! {
        section {
            h2 { "Invitations" }
            if admin {
                Invite { oninvited: invited }
            }
            if !unsent.read().is_empty() {
                p { class: "failure", role: "alert",
                    "Could not send invitation email to {unsent}. They can still sign in directly at this URL."
                }
            }
            Failure { calls }
            if open.read().is_empty() {
                p { class: "soft", "No pending invitations." }
            } else {
                table {
                    thead {
                        tr {
                            th { "Email" }
                            th { "Role" }
                            th { "Invited by" }
                            th { "Expires" }
                            th {}
                        }
                    }
                    tbody {
                        for invitation in open() {
                            tr { key: "{invitation.email}",
                                td { "{invitation.email}" }
                                td { "{role_name(invitation.role)}" }
                                td { "{invitation.invited_by}" }
                                td { "{day(invitation.expires_at)}" }
                                td { class: "act",
                                    if admin {
                                        button {
                                            "aria-label": "Revoke invitation for {invitation.email}",
                                            onclick: move |_| withdraw(invitation.email.clone()),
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
    }
}

#[component]
fn Invite(oninvited: EventHandler<Invitations>) -> Element {
    let calls = use_calls();
    let mut addresses = use_signal(String::new);
    let mut role = use_signal(|| Role::Member);
    let invite = move |event: FormEvent| {
        event.prevent_default();
        let text = addresses.peek();
        let emails = text.split(|c: char| c.is_whitespace() || ",;".contains(c));
        let emails = emails.filter(|email| !email.is_empty());
        let new = NewInvitations {
            emails: emails.map(|email| Email::from(email.to_owned())).collect(),
            role: role(),
        };
        calls.send(Invitation::create(&new), move |made| {
            addresses.set(String::new());
            oninvited.call(made);
        });
    };
    rsx! {
        form { class: "line", onsubmit: invite,
            label { r#for: "emails", "Email addresses" }
            input {
                id: "emails",
                autocomplete: "off",
                placeholder: "ann@example.com, ben@example.com",
                required: true,
                value: "{addresses}",
                oninput: move |event| addresses.set(event.value()),
            }
            Roles {
                id: "new-role",
                label: "Role",
                role: role(),
                onchange: move |to| role.set(to),
            }
            button { class: "main", disabled: calls.busy(), "Invite" }
        }
        p { class: "soft", "Admins manage workspace settings and members. Members can create and edit all issues and projects." }
        Failure { calls }
    }
}

#[component]
fn You(me: User) -> Element {
    let calls = use_calls();
    let save_name = move |typed: String, taken: Callback<String>| {
        let Some(name) = calls.read(&typed) else {
            return;
        };
        let patch = UserPatch {
            name: Some(name).into(),
            ..UserPatch::default()
        };
        calls.send(User::update(&"me".into(), &patch), move |me| {
            taken.call(me.name);
        });
    };
    let save_username = move |typed: String, taken: Callback<String>| {
        let Some(username) = calls.read(&typed) else {
            return;
        };
        let patch = UserPatch {
            username: Some(username).into(),
            ..UserPatch::default()
        };
        calls.send(User::update(&"me".into(), &patch), move |me| {
            taken.call(me.username);
        });
    };
    rsx! {
        section {
            h2 { "Profile" }
            div { class: "line",
                Own {
                    id: "my-name",
                    label: "Name",
                    value: me.name,
                    autocomplete: "name",
                    maxlength: 100,
                    onsave: move |(typed, taken)| save_name(typed, taken),
                }
                Own {
                    id: "my-username",
                    label: "Username",
                    value: me.username,
                    autocomplete: "off",
                    maxlength: 32,
                    onsave: move |(typed, taken)| save_username(typed, taken),
                }
            }
            label {
                input {
                    r#type: "checkbox",
                    checked: me.mail,
                    onchange: move |event| {
                        let patch = UserPatch {
                            mail: Some(event.checked()).into(),
                            ..UserPatch::default()
                        };
                        calls.send(User::update(&"me".into(), &patch), |_| {});
                    },
                }
                " Email unread inbox notifications"
            }
            Failure { calls }
        }
    }
}

/// Saves when the person leaves it or presses Enter. `onsave` gets what is typed, and calls back
/// with the value that the server took. A refused one stays in the box, to be corrected.
#[component]
fn Own(
    id: &'static str,
    label: &'static str,
    value: String,
    autocomplete: &'static str,
    maxlength: usize,
    onsave: EventHandler<(String, Callback<String>)>,
) -> Element {
    let mut typed = use_signal(|| None::<String>);
    let mut is_saved = use_signal(|| false);
    let taken = use_callback(move |saved: String| {
        typed.set(Some(saved));
        is_saved.set(true);
    });
    let shown = typed().unwrap_or_else(|| value.clone());
    let saved = value.clone();
    // From here on the box follows the value of the server again.
    use_effect(use_reactive!(|value| {
        if typed.read().as_ref() == Some(&value) {
            typed.set(None);
        }
    }));
    rsx! {
        div { class: "line",
            label { r#for: id, "{label}" }
            input {
                id,
                autocomplete,
                spellcheck: false,
                maxlength,
                value: "{shown}",
                oninput: move |event| {
                    is_saved.set(false);
                    typed.set(Some(event.value()));
                },
                onchange: move |event| {
                    if event.value() != saved {
                        onsave.call((event.value(), taken));
                    }
                },
            }
            span { class: "save-state quiet", role: "status",
                if is_saved() {
                    "Saved"
                }
            }
        }
    }
}
