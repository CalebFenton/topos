use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use futures_channel::oneshot;
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use topos_api::replica::{
    Api, Edit, Event, Link, Replica, RequestError, Undone, Write, follow, send,
};
use topos_api::{
    Call, CommandTrigger, CommentId, IssueId, IssuePatch, IssueRow, Name, NewView, Notification,
    NotificationsPatch, Ref, View,
};

use crate::api::{api, client};
use crate::commands::Commands;
use crate::inline_field::Saved;
use crate::keys::{Command, shown};
use crate::platform;
use crate::route::{Anchor, Route};
use crate::saved_text::LiveTexts;
use crate::shell::Shell;
use crate::telemetry::{self, LinkWatch};

#[derive(Clone, Copy, PartialEq)]
pub struct Workspace {
    pub slug: Signal<String>,
    pub replica: Signal<Replica>,
    /// Every write but the texts and forms, which say themselves what came of them.
    writes: Coroutine<Write>,
    server: CopyValue<Server>,
    notice: Signal<Message>,
}

/// What reaches the server beside `writes`.
struct Server {
    api: Api,
    texts: Rc<LiveTexts>,
}

/// What the page says at its foot for some seconds.
#[derive(Clone, Default, PartialEq)]
struct Message {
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

    pub fn api(self) -> Api {
        self.server.peek().api.clone()
    }

    pub fn texts(self) -> Rc<LiveTexts> {
        self.server.peek().texts.clone()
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
            self.writes.send(Write::from(&edit));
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
            Some(Undone::Notifications(mark)) => {
                self.mark_notifications(&mark);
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
        self.notice.set(Message {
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

    /// Queues a write behind those that the person made before it, at once and not when the answer
    /// is awaited. `None` when it was refused, which the page says.
    pub fn write<T: DeserializeOwned>(
        mut self,
        issue: Option<IssueId>,
        call: Call<T>,
    ) -> impl Future<Output = Option<T>> {
        let (tell, told) = oneshot::channel();
        let key = self
            .replica
            .write()
            .await_write(issue.into_iter().collect());
        self.writes.send(Write {
            key,
            request: call.into_request(),
            // Nobody listens when the page that asked is gone.
            then: Some(Box::new(move |answer| _ = tell.send(answer))),
        });
        async move {
            let answer = told.await.ok()?.ok()?;
            let read = serde_json::from_value(answer);
            read.map_err(|error| self.refuse(format!("The answer cannot be read: {error}")))
                .ok()
        }
    }

    pub fn change<T: DeserializeOwned>(self, issue: Option<IssueId>, call: Call<T>) {
        drop(self.write(issue, call));
    }

    /// For an `InlineField`: `value` takes what the field shows out of the answer.
    pub fn save<T: DeserializeOwned + 'static>(
        self,
        call: Call<T>,
        value: impl FnOnce(T) -> String + 'static,
    ) -> Saved {
        let answer = self.write(None, call);
        Box::pin(async move { answer.await.map(value) })
    }

    pub fn save_name<T: DeserializeOwned + 'static>(
        self,
        typed: &str,
        call: impl FnOnce(Name) -> Call<T>,
        value: impl FnOnce(T) -> String + 'static,
    ) -> Saved {
        match Name::try_from(typed) {
            Ok(name) => self.save(call(name), value),
            Err(why) => {
                self.refuse(why);
                Box::pin(async { None })
            }
        }
    }

    /// Uses `spawn_forever` so that `then` runs even if the triggering component unmounts.
    pub fn change_then<T: DeserializeOwned + 'static>(
        self,
        issue: Option<IssueId>,
        call: Call<T>,
        then: impl FnOnce(T) + 'static,
    ) {
        let answer = self.write(issue, call);
        spawn_forever(async move {
            if let Some(answer) = answer.await {
                then(answer);
            }
        });
    }

    pub fn mark_notifications(self, mark: &NotificationsPatch) {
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

    /// Waits through a lost network, and ends when the server fails or refuses.
    pub async fn read<T: DeserializeOwned>(self, call: Call<T>) -> Result<T, RequestError> {
        self.api().read(&call).await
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

/// Takes in what the server says, and tells the telemetry how the link to it does.
fn use_events(mut replica: Signal<Replica>) -> Callback<Event> {
    let watch = use_hook(|| Rc::new(RefCell::new(LinkWatch::new(Timestamp::now()))));
    use_callback(move |event| {
        let loaded = match &event {
            Event::Loaded { rows, .. } => Some(rows.issues.len()),
            _ => None,
        };
        replica.write().apply(event);
        let mut watch = watch.borrow_mut();
        let told = watch.note(Timestamp::now(), replica.peek().link(), loaded);
        if let Some(told) = told {
            telemetry::record(told);
        }
    })
}

#[component]
pub fn Session(workspace: String) -> Element {
    let replica = use_signal(Replica::default);
    let client = use_hook(|| client().workspace(&workspace));
    let api = use_hook(|| api(client.clone()));
    let take = use_events(replica);
    telemetry::use_sender(api.clone(), replica);
    let sender = api.clone();
    let writes =
        use_coroutine(move |writes| send(sender.clone(), writes, move |event| take.call(event)));
    use_future(move || {
        follow(client.clone(), platform::online, move |event| {
            if !replica.peek().is_unmoved_by(&event) {
                take.call(event);
            }
        })
    });
    let shared = api.clone();
    use_context_provider(|| shared);
    let slug = use_signal(|| workspace);
    let server = use_hook(|| {
        CopyValue::new(Server {
            api,
            texts: Rc::default(),
        })
    });
    let notice = use_signal(Default::default);
    use_context_provider(|| Workspace {
        slug,
        replica,
        writes,
        server,
        notice,
    });
    platform::use_offline(move |()| {
        if *replica.peek().link() == Link::Live {
            take.call(Event::Link(Link::Lost));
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
                    // CSS `animation: appear 0s 3s both` delays visibility for 3 s per write.
                    for key in replica.unsaved().take(1) {
                        span { key: "{key}", class: "slow", "Saving…" }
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
    let Message {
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
                                commands.run(Command::Undo, CommandTrigger::Button);
                            },
                            "Undo"
                        }
                    }
                }
            }
        }
    }
}
