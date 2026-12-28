//! A text that a person edits while others can save it too. [`Typing`] decides what to send and
//! what a text from the server means; [`SavedText`] joins it to the page, the draft and the network.

mod typing;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use dioxus::core::{Task, spawn_forever};
use dioxus::prelude::*;
use topos_api::replica::Api;
use topos_api::{AutosaveOutcome, ClientEventKind, ConflictResolution};

use crate::draft::{forget, keep, stored, stored_name, use_kept};
use crate::platform;
use crate::session::Workspace;
use crate::telemetry;
use crate::text_of::TextOf;
use typing::Typing;
pub use typing::{Status, Text, Unsaved};

/// How long nobody types before the text is sent.
const QUIET: Duration = Duration::from_millis(1200);

/// Ignores older versions because responses can arrive out of order. The page of `here` can be
/// gone by then.
pub fn take(mut here: Signal<Option<Text>>, new: Text) {
    let is_new = here.try_peek().is_ok_and(|text| {
        let version = text.as_ref().map(|text| text.version);
        version.is_none_or(|version| version < new.version)
    });
    if is_new {
        here.set(Some(new));
    }
}

/// The texts of a workspace that are on the page, or not saved yet. A page that opens again finds
/// its text here with the save that is under way, so that no two of them write over each other.
#[derive(Default)]
pub struct LiveTexts(RefCell<HashMap<TextOf, Rc<Shared>>>);

impl LiveTexts {
    fn of(self: &Rc<Self>, of: TextOf, saved: Text, api: Api) -> Rc<Shared> {
        let mut texts = self.0.borrow_mut();
        let shared = texts.entry(of).or_insert_with(|| {
            let name = stored_name(&of.draft_name());
            let draft: Option<Text> = stored(&name);
            Rc::new(Shared {
                typing: RefCell::new(Typing::new(saved, draft.clone())),
                kept: RefCell::new(draft),
                views: RefCell::default(),
                told: Cell::new(None),
                live: Rc::downgrade(self),
                name,
                of,
                api,
            })
        });
        shared.clone()
    }
}

/// Outlives the page, so that a request under way when the person leaves can finish.
struct Shared {
    typing: RefCell<Typing>,
    /// The draft that this page wrote to `localStorage`.
    kept: RefCell<Option<Text>>,
    views: RefCell<Vec<View>>,
    /// What the telemetry heard last, so that it hears of each trouble once.
    told: Cell<Option<AutosaveOutcome>>,
    live: Weak<LiveTexts>,
    name: String,
    of: TextOf,
    api: Api,
}

/// A place on the page that shows the text.
#[derive(Clone, Copy, PartialEq)]
struct View {
    /// Brings the later texts of the server, and takes each saved one.
    here: Signal<Option<Text>>,
    /// Counts the changes of `typing`, for those who read it.
    changes: Signal<usize>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct SavedText {
    shared: CopyValue<Rc<Shared>>,
    changes: Signal<usize>,
    status: Memo<Status>,
}

/// `saved` is the text that `here` has now. `here` brings the later ones and takes each saved one.
pub fn use_saved_text(of: TextOf, saved: Text, here: Signal<Option<Text>>) -> SavedText {
    let workspace: Workspace = use_context();
    let changes = use_signal(|| 0);
    let view = View { here, changes };
    let shared = use_hook(|| {
        let shared = workspace.texts().of(of, saved, workspace.api());
        shared.views.borrow_mut().push(view);
        CopyValue::new(shared)
    });
    let status = use_memo(move || {
        changes.read();
        shared.peek().typing.borrow().status()
    });
    let has_draft = move || {
        changes.read();
        shared.peek().kept.borrow().is_some()
    };
    let name = use_signal(|| shared.peek().name.clone());
    use_kept(name, has_draft, move || shared.peek().kept.borrow().clone());
    use_drop(move || shared.peek().leave(view));
    let text = SavedText {
        shared,
        changes,
        status,
    };
    use_effect(move || {
        if let Some(newer) = here() {
            text.change(|typing| typing.arrived(newer));
        }
    });
    text
}

/// Saves `text` with no button: a draft from an earlier visit at once, and what the person types,
/// which goes into the callback, after a pause.
pub fn use_autosave(text: SavedText) -> Callback<String> {
    let mut timer = use_signal(|| None::<Task>);
    use_effect(move || text.flush());
    platform::use_hidden(move |()| text.flush());
    use_drop(move || text.start());
    use_callback(move |markdown| {
        text.write(markdown);
        let later = spawn(async move {
            platform::pause(QUIET).await;
            text.flush();
        });
        if let Some(earlier) = timer.replace(Some(later)) {
            earlier.cancel();
        }
    })
}

impl SavedText {
    pub fn status(self) -> Status {
        self.status.read().clone()
    }

    pub fn mine(self) -> String {
        self.changes.read();
        self.peek()
    }

    /// `mine` without a re-render of the reader at each key.
    pub fn peek(self) -> String {
        self.shared.peek().typing.borrow().mine.clone()
    }

    pub fn shown(self) -> String {
        self.changes.read();
        self.shared.peek().typing.borrow().shown().to_owned()
    }

    pub fn write(self, markdown: String) {
        self.change(|typing| typing.write(markdown));
    }

    /// Takes a whole new text, such as one with a box ticked, and sends it now.
    pub fn save(self, markdown: String) {
        self.write(markdown);
        self.flush();
    }

    pub fn flush(self) {
        self.start();
        self.change(|_| {});
    }

    pub fn open(self, is_open: bool) {
        self.change(|typing| typing.open(is_open));
    }

    /// Ends a conflict with the text of this page.
    pub fn replace(self) {
        self.resolve(ConflictResolution::Replaced);
        self.change(Typing::replace);
        self.flush();
    }

    /// Ends a conflict with the text of the server, or drops a draft.
    pub fn discard(self) {
        self.resolve(ConflictResolution::Discarded);
        self.change(Typing::discard);
    }

    fn resolve(self, how: ConflictResolution) {
        if matches!(*self.status.peek(), Status::Conflict(_)) {
            telemetry::record(ClientEventKind::Autosave {
                outcome: AutosaveOutcome::Conflict,
                resolution: Some(how),
            });
        }
    }

    fn start(self) {
        let shared = self.shared.peek().clone();
        let next = shared.typing.borrow_mut().next();
        if let Some(text) = next {
            spawn_forever(shared.send(text));
        }
    }

    fn change(self, change: impl FnOnce(&mut Typing)) {
        let shared = self.shared.peek().clone();
        change(&mut shared.typing.borrow_mut());
        shared.show();
    }
}

impl Shared {
    async fn send(self: Rc<Self>, first: Text) {
        let _held = platform::Held::new();
        let mut next = Some(first);
        while let Some(text) = next {
            let offline = || {
                if let Some(sent) = &mut self.typing.borrow_mut().sent {
                    sent.is_lost = true;
                }
                self.show();
            };
            let answer = self.of.save(&self.api, text, offline).await;
            let now = match &answer {
                Ok(text) | Err(Unsaved::Overtaken(text)) => Some(text.clone()),
                Err(Unsaved::Refused(_)) => None,
            };
            next = self.typing.borrow_mut().answered(answer);
            if let Some(now) = now {
                for view in self.views.borrow().iter() {
                    take(view.here, now.clone());
                }
            }
            self.show();
        }
        self.prune();
    }

    /// Stores the draft, or forgets it when all is saved, and tells the page if it is still there.
    fn show(&self) {
        self.store_draft();
        self.tell();
        for view in self.views.borrow().iter() {
            let mut changes = view.changes;
            if let Ok(mut changes) = changes.try_write() {
                *changes += 1;
            }
        }
    }

    fn tell(&self) {
        let outcome = match self.typing.borrow().status() {
            Status::Conflict(_) => Some(AutosaveOutcome::Conflict),
            Status::Refused(_) => Some(AutosaveOutcome::Refused),
            Status::Offline => Some(AutosaveOutcome::Offline),
            Status::Clean | Status::Dirty | Status::Saving | Status::Saved => None,
        };
        if self.told.replace(outcome) != outcome
            && let Some(outcome) = outcome
        {
            telemetry::record(ClientEventKind::Autosave {
                outcome,
                resolution: None,
            });
        }
    }

    fn leave(&self, view: View) {
        let mut views = self.views.borrow_mut();
        views.retain(|other| *other != view);
        let is_left = views.is_empty();
        drop(views);
        if is_left {
            self.typing.borrow_mut().open(false);
            self.prune();
        }
    }

    /// Lets go of a text that no page shows and that has nothing to save.
    fn prune(&self) {
        let is_done = {
            let typing = self.typing.borrow();
            self.views.borrow().is_empty() && typing.sent.is_none() && !typing.is_dirty()
        };
        if is_done && let Some(live) = self.live.upgrade() {
            live.0.borrow_mut().remove(&self.of);
        }
    }

    fn store_draft(&self) {
        let typing = self.typing.borrow();
        let mut kept = self.kept.borrow_mut();
        if !typing.is_dirty() {
            if let Some(kept) = kept.take() {
                forget(&self.name, &kept);
            }
            return;
        }
        let version = typing.base.version;
        let is_kept = |kept: &Text| kept.version == version && kept.markdown == typing.mine;
        if !kept.as_ref().is_some_and(is_kept) {
            let markdown = typing.mine.clone();
            let draft = kept.insert(Text { markdown, version });
            keep(&self.name, draft);
        }
    }
}
