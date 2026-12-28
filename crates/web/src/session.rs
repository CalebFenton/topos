use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use serde::de::DeserializeOwned;
use topos_api::replica::{Edit, Event, Link, Replica, Undone, ask, follow, read, send};
use topos_api::{
    Answer, Call, Client, ClientError, CommentId, IssueId, IssuePatch, IssueRow, NewView,
    Notification, NotificationsPatch, Ref, View,
};

use crate::keys::{Command, shown};
use crate::overlay::Commands;
use crate::platform;
use crate::route::{Anchor, Route};
use crate::shell::Shell;

#[derive(Clone, Copy, PartialEq)]
pub struct Workspace {
    pub slug: Signal<String>,
    pub replica: Signal<Replica>,
    outbox: Coroutine<Edit>,
    client: Signal<Client>,
    notice: Signal<Said>,
}

/// What the page says at its foot for some seconds.
#[derive(Clone, Default, PartialEq)]
struct Said {
    /// Restarts the CSS animation, for a text that is said twice too.
    number: usize,
    text: String,
    /// The last change of the person is the one that the text names.
    can_undo: bool,
}

/// How often an outdated page looks for a moment to reload.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

/// Safety cap against accidental bulk edits (sent in server batches of 50).
const MOST: usize = 1000;

impl Workspace {
    pub fn slug(self) -> String {
        self.slug.read().clone()
    }

    pub fn edit(mut self, issues: &[IssueId], change: &IssuePatch) {
        if self.are_too_many(issues) {
            return;
        }
        let edits = self.replica.write().edit(issues, change);
        let changed: usize = edits.iter().map(|edit| edit.issues.len()).sum();
        self.say_done(if changed > 1 {
            format!("Changed {changed} issues.")
        } else {
            String::new()
        });
        self.send_edits(edits);
    }

    pub fn assign_to_me(self, issues: &[IssueId]) {
        let patch = IssuePatch {
            assignee: Some(Some("me".into())).into(),
            ..IssuePatch::default()
        };
        self.edit(issues, &patch);
    }

    /// No confirmation dialog because undo restores trashed issues.
    pub fn trash(mut self, issues: &[IssueId]) {
        if self.are_too_many(issues) {
            return;
        }
        let what = match *issues {
            [issue] => {
                let replica = self.replica.peek();
                let row = replica.issue(issue);
                row.map_or_else(String::new, |row| replica.key_of(row))
            }
            _ => format!("{} issues", issues.len()),
        };
        let edits = self.replica.write().trash(issues);
        if !edits.is_empty() {
            self.say_done(format!("Moved {what} to trash."));
        }
        self.send_edits(edits);
    }

    fn are_too_many(self, issues: &[IssueId]) -> bool {
        let count = issues.len();
        if count > MOST {
            self.refuse(format!(
                "Cannot update {count} issues at once. Select at most {MOST}."
            ));
        }
        count > MOST
    }

    fn send_edits(self, edits: Vec<Edit>) {
        for edit in edits {
            self.outbox.send(edit);
        }
    }

    pub fn undo(mut self) -> Vec<IssueId> {
        let undone = self.replica.write().undo();
        match undone {
            None => {
                self.say("Nothing to undo.".to_owned());
                Vec::new()
            }
            Some(Undone::View(view)) => {
                self.restore_view(view);
                Vec::new()
            }
            Some(Undone::Told(mark)) => {
                self.mark_told(&mark);
                let what = if mark.read { "read" } else { "unread" };
                self.say(format!("Marked as {what}."));
                Vec::new()
            }
            Some(Undone::Edits {
                edits,
                issues,
                kept,
            }) => {
                self.send_edits(edits);
                let back = match issues.len() {
                    1 => "Undid change to 1 issue.".to_owned(),
                    n => format!("Undid change to {n} issues."),
                };
                self.say(match kept {
                    0 => back,
                    1 => format!("{back} 1 skipped because it changed since."),
                    n => format!("{back} {n} skipped because they changed since."),
                });
                issues
            }
        }
    }

    pub fn say(self, text: String) {
        self.tell(text, false);
    }

    /// For a change that `undo` takes back. An empty text only ends the offer to undo an earlier
    /// one: the button always takes back the last change.
    pub fn say_done(self, text: String) {
        if !text.is_empty() || self.notice.peek().can_undo {
            self.tell(text, true);
        }
    }

    fn tell(mut self, text: String, can_undo: bool) {
        let number = self.notice.peek().number + 1;
        self.notice.set(Said {
            number,
            can_undo: can_undo && !text.is_empty(),
            text,
        });
    }

    pub fn dismiss(mut self) {
        self.replica.write().dismiss_refusals();
        self.say(String::new());
    }

    pub fn refuse(mut self, why: String) {
        self.replica.write().refuse(Vec::new(), why);
    }

    pub fn change<T: DeserializeOwned + 'static>(self, issue: Option<IssueId>, call: Call<T>) {
        self.change_then(issue, call, |_| {});
    }

    /// Uses `spawn_forever` so the request finishes even if the triggering component unmounts.
    pub fn change_then<T: DeserializeOwned + 'static>(
        mut self,
        issue: Option<IssueId>,
        call: Call<T>,
        then: impl FnOnce(T) + 'static,
    ) {
        spawn_forever(async move {
            let client = self.client.peek().clone();
            match ask(&client, &call).await.and_then(Answer::read) {
                Ok(answer) => then(answer),
                Err(error) => {
                    let issues = issue.into_iter().collect();
                    self.replica.write().refuse(issues, error.to_string());
                }
            }
        });
    }

    pub fn mark_told(self, mark: &NotificationsPatch) {
        self.change(None, Notification::update(mark));
    }

    pub fn saved_view(mut self, view: View) {
        self.replica.write().saved_view(view);
    }

    pub fn delete_view(mut self, view: View) {
        let call = View::delete(&Ref::from(view.id.to_string()));
        self.change_then(None, call, move |()| {
            self.say_done(format!("Deleted view “{}”.", view.name));
            self.replica.write().deleted_view(view);
        });
    }

    /// Recreates the deleted view with its original ID so existing `?view=` links keep working.
    fn restore_view(self, view: View) {
        let View {
            id,
            name,
            filter,
            sort,
            group_by,
            layout,
        } = view;
        let Ok(name) = topos_api::Name::try_from(name) else {
            return;
        };
        let new = NewView {
            id: Some(id).into(),
            name,
            filter: Some(filter).into(),
            sort: Some(sort).into(),
            group_by: Some(group_by).into(),
            layout: Some(layout).into(),
        };
        self.change_then(None, View::create(&new), move |view| {
            self.say(format!("Restored view “{}”.", view.name));
            self.saved_view(view);
        });
    }

    pub fn is_loaded(self) -> bool {
        self.replica.read().names().me.is_some()
    }

    pub async fn read<T: DeserializeOwned + 'static>(
        self,
        call: Call<T>,
    ) -> Result<T, ClientError> {
        let client = self.client.peek().clone();
        read(&client, &call).await?.read()
    }

    pub fn route(self, issue: &IssueRow) -> Route {
        self.route_at(issue, None)
    }

    pub fn route_at(self, issue: &IssueRow, comment: Option<CommentId>) -> Route {
        Route::IssuePage {
            workspace: self.slug(),
            issue: self.replica.peek().key_of(issue),
            comment: Anchor(comment),
        }
    }

    /// Leads to an issue in the trash too, when the inbox shows it.
    pub fn route_in_inbox(self, issue: IssueId) -> Option<Route> {
        let issue = self.replica.peek().key_in_inbox(issue)?;
        Some(Route::issue(self.slug(), issue))
    }
}

#[component]
pub fn Session(workspace: String) -> Element {
    let mut replica = use_signal(Replica::default);
    let client = use_hook(|| Client::new(&platform::server(), None).workspace(&workspace));
    let sender = client.clone();
    let outbox = use_coroutine(move |edits| {
        send(sender.clone(), edits, platform::online, move |event| {
            replica.write().apply(event);
        })
    });
    let follower = client.clone();
    use_future(move || {
        follow(follower.clone(), platform::online, move |event| {
            if !replica.peek().is_unmoved_by(&event) {
                replica.write().apply(event);
            }
        })
    });
    use_context_provider(|| client.clone());
    let slug = use_signal(|| workspace);
    let client = use_signal(|| client);
    let notice = use_signal(Default::default);
    use_context_provider(|| Workspace {
        slug,
        replica,
        outbox,
        client,
        notice,
    });
    platform::use_offline(move |()| {
        if *replica.peek().link() == Link::Live {
            replica.write().apply(Event::Link(Link::Lost));
        }
    });
    let is_outdated = use_memo(move || *replica.read().link() == Link::Outdated);
    use_resource(move || {
        let is_outdated = is_outdated();
        async move {
            if is_outdated {
                loop {
                    platform::reload_unnoticed();
                    platform::pause(LOOK_AGAIN).await;
                }
            }
        }
    });
    let has_unsaved = move || replica.read().unsaved().next().is_some();
    platform::use_leave_warning(has_unsaved, |()| true);

    let refused = use_memo(move || match replica.read().link() {
        Link::Refused(detail) => Some(detail.clone()),
        _ => None,
    });
    rsx! {
        if let Some(detail) = refused() {
            main { class: "notice",
                h1 { "Access denied" }
                p { role: "alert", "{detail}" }
                // Full page load (not `<Link>`) so `Gate` re-checks the session.
                a { href: "/", "Back to workspaces" }
            }
        } else {
            Shell {}
            Refusals {}
        }
    }
}

#[component]
pub fn Connection() -> Element {
    let Workspace { replica, .. } = use_context();
    let replica = replica.read();
    let waiting = match replica.unsaved().count() {
        0 => String::new(),
        1 => " Syncing 1 change…".to_owned(),
        n => format!(" Syncing {n} changes…"),
    };
    rsx! {
        p { class: "connection", role: "status",
            match replica.link() {
                Link::Loading(0) => rsx! { "Loading issues…" },
                Link::Loading(read) => rsx! { "Loading issues… {read}" },
                Link::Lost => rsx! {
                    span { class: "lost", "Offline. Reconnecting…{waiting}" }
                },
                Link::Outdated => rsx! {
                    span { class: "lost", "Update available." }
                    button { onclick: move |_| platform::reload(), "Reload" }
                },
                Link::Live | Link::Refused(_) => rsx! {
                    // CSS `animation: appear 0s 3s both` delays visibility for 3 s per `edit.key`.
                    for edit in replica.unsaved().take(1) {
                        span { key: "{edit.key}", class: "slow", "Saving…" }
                    }
                },
            }
        }
    }
}

#[component]
fn Refusals() -> Element {
    let Workspace { mut replica, .. } = use_context();
    let refused = use_memo(move || {
        let replica = replica.read();
        let named = replica.refusals().iter().map(|refusal| {
            let what = match refusal.issues[..] {
                [] => String::new(),
                [issue] => {
                    let issue = replica.issue(issue);
                    let key = issue.map_or_else(String::new, |issue| replica.key_of(issue));
                    format!("Could not update {key}: ")
                }
                _ => format!("Could not update {} issues: ", refusal.issues.len()),
            };
            (what, refusal.detail.clone())
        });
        named.collect::<Vec<_>>()
    });
    rsx! {
        div { class: "refusals", role: "alert",
            for (what, detail) in refused() {
                p {
                    strong { "{what}" }
                    "{detail}"
                }
            }
            if !refused.read().is_empty() {
                button { onclick: move |_| replica.write().dismiss_refusals(), "Dismiss" }
            }
        }
    }
}

#[component]
pub fn Notice() -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let Said {
        number,
        text,
        can_undo,
    } = (workspace.notice)();
    rsx! {
        div { "aria-live": "polite",
            if !text.is_empty() {
                div { key: "{number}", class: "said",
                    p { "{text}" }
                    if can_undo {
                        button {
                            title: "Undo ({shown(\"Mod+z\")})",
                            onclick: move |_| {
                                // Ends this offer, also when nothing is said about the undo.
                                workspace.say(String::new());
                                commands.run(Command::Undo);
                            },
                            "Undo"
                        }
                    }
                }
            }
        }
    }
}
