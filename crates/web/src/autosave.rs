//! Saves a text while a person types it, with no button. [`Typing`] decides what to send and what
//! a text from the server means; [`Autosave`] joins it to the page, the draft and the network.

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use dioxus::core::{Task, spawn_forever};
use dioxus::prelude::*;

use crate::editor::{Text, take};
use crate::platform;
use crate::text_box::{Draft, forget_draft, use_draft};

/// How long nobody types before the text is sent.
const QUIET: Duration = Duration::from_millis(1200);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Clean,
    Dirty,
    Saving,
    Saved,
    Offline,
    Refused(String),
    /// Someone else saved this text after the one that `mine` began from.
    Conflict(Text),
}

pub enum Unsaved {
    Overtaken(Text),
    Refused(String),
    NoAnswer,
}

pub type Saving = Pin<Box<dyn Future<Output = Result<Text, Unsaved>>>>;

#[derive(Debug)]
struct Typing {
    /// The newest text of the server that `mine` builds on.
    base: Text,
    mine: String,
    sent: Option<Sent>,
    /// A later text of someone else, which waits until it cannot take words from `mine`.
    newer: Option<Text>,
    /// A box on the page holds `mine`, so only the person who types may change it.
    is_open: bool,
    has_saved: bool,
    refused: Option<String>,
}

/// The request under way.
#[derive(Debug)]
struct Sent {
    markdown: String,
    /// The page asked to send again before the answer came.
    is_asked: bool,
    /// No answer came, and it goes out again.
    is_lost: bool,
}

impl Typing {
    fn new(saved: Text, draft: Option<Text>) -> Self {
        let draft = draft.filter(|draft| draft.markdown != saved.markdown);
        let newer = draft
            .as_ref()
            .filter(|draft| draft.version < saved.version)
            .map(|_| saved.clone());
        let version = match (&draft, &newer) {
            (Some(draft), Some(_)) => draft.version,
            _ => saved.version,
        };
        let mine = draft.map_or_else(|| saved.markdown.clone(), |draft| draft.markdown);
        Self {
            base: Text { version, ..saved },
            mine,
            sent: None,
            newer,
            is_open: false,
            has_saved: false,
            refused: None,
        }
    }

    fn is_dirty(&self) -> bool {
        self.mine != self.base.markdown
    }

    fn status(&self) -> Status {
        if let Some(sent) = &self.sent {
            return if sent.is_lost {
                Status::Offline
            } else {
                Status::Saving
            };
        }
        match (&self.newer, &self.refused) {
            _ if !self.is_dirty() && self.has_saved => Status::Saved,
            _ if !self.is_dirty() => Status::Clean,
            (Some(newer), _) => Status::Conflict(newer.clone()),
            (None, Some(why)) => Status::Refused(why.clone()),
            (None, None) => Status::Dirty,
        }
    }

    fn write(&mut self, markdown: String) {
        self.mine = markdown;
        self.refused = None;
        self.settle();
    }

    fn open(&mut self, is_open: bool) {
        self.is_open = is_open;
        self.settle();
    }

    /// The text to send now, if there is one. One request at a time.
    fn next(&mut self) -> Option<Text> {
        if let Some(sent) = &mut self.sent {
            sent.is_asked = true;
            return None;
        }
        if !self.is_dirty() || self.newer.is_some() {
            return None;
        }
        self.sent = Some(Sent {
            markdown: self.mine.clone(),
            is_asked: false,
            is_lost: false,
        });
        Some(Text {
            markdown: self.mine.clone(),
            version: self.base.version,
        })
    }

    /// Takes the final answer to the request under way, and returns the text to send after it.
    fn answered(&mut self, answer: Result<Text, Unsaved>) -> Option<Text> {
        let sent = self.sent.take()?;
        match answer {
            Ok(saved) => {
                self.has_saved = true;
                if sent.markdown == self.mine {
                    self.mine.clone_from(&saved.markdown);
                }
                if saved.version >= self.base.version {
                    self.base = saved;
                }
                self.settle();
            }
            Err(Unsaved::Overtaken(current)) => self.arrived(current),
            Err(Unsaved::Refused(why)) => self.refused = Some(why),
            Err(Unsaved::NoAnswer) => {}
        }
        if sent.is_asked { self.next() } else { None }
    }

    /// Takes a text that the server has now. It can be the one that this page sent: the change
    /// stream can be faster than the answer to the request.
    fn arrived(&mut self, text: Text) {
        let known = self.newer.as_ref().unwrap_or(&self.base).version;
        if text.version > known {
            if self
                .sent
                .as_ref()
                .is_some_and(|sent| sent.markdown == text.markdown)
            {
                self.newer = None;
                self.base = text;
            } else {
                self.newer = Some(text);
            }
        }
        self.settle();
    }

    /// Takes in the later text when that loses nothing of `mine`.
    fn settle(&mut self) {
        if self.sent.is_some() {
            return;
        }
        let Some(newer) = self.newer.take() else {
            return;
        };
        if newer.version <= self.base.version {
            return;
        }
        if newer.markdown == self.mine || (!self.is_dirty() && !self.is_open) {
            self.has_saved &= newer.markdown == self.mine;
            self.mine.clone_from(&newer.markdown);
            self.base = newer;
        } else {
            self.newer = Some(newer);
        }
    }

    fn replace(&mut self) {
        if let Some(newer) = self.newer.take() {
            self.base = newer;
        }
    }

    fn discard(&mut self) {
        self.replace();
        self.mine.clone_from(&self.base.markdown);
        self.refused = None;
    }
}

/// Outlives the page, so that a request under way when the person leaves can finish.
struct Shared {
    typing: RefCell<Typing>,
    send: Box<dyn Fn(Text) -> Saving>,
    name: String,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Autosave {
    shared: CopyValue<Rc<Shared>>,
    here: Signal<Option<Text>>,
    draft: Draft<Text>,
    status: Signal<Status>,
    mine: Signal<String>,
    timer: CopyValue<Option<Task>>,
}

/// `saved` is the text that `here` has now. `here` brings the later ones and takes each saved one.
/// A draft from an earlier visit goes out at once.
pub fn use_autosave(
    name: impl FnOnce() -> String,
    saved: Text,
    here: Signal<Option<Text>>,
    send: impl Fn(Text) -> Saving + 'static,
) -> Autosave {
    let name = use_hook(name);
    let draft: Draft<Text> = use_draft(|| name.clone());
    let shared = use_hook(|| {
        CopyValue::new(Rc::new(Shared {
            typing: RefCell::new(Typing::new(saved, draft.peek())),
            send: Box::new(send),
            name,
        }))
    });
    let autosave = Autosave {
        shared,
        here,
        draft,
        status: use_signal(|| shared.peek().typing.borrow().status()),
        mine: use_signal(|| shared.peek().typing.borrow().mine.clone()),
        timer: use_hook(|| CopyValue::new(None)),
    };
    use_effect(move || {
        if let Some(text) = here() {
            autosave.change(|typing| typing.arrived(text));
        }
    });
    use_effect(move || autosave.flush());
    platform::use_hidden(move |()| autosave.flush());
    use_drop(move || {
        autosave.start();
    });
    autosave
}

impl Autosave {
    pub fn status(self) -> Status {
        self.status.read().clone()
    }

    pub fn mine(self) -> String {
        self.mine.read().clone()
    }

    /// `mine` without a re-render of the reader at each key.
    pub fn peek(self) -> String {
        self.mine.peek().clone()
    }

    /// Takes what the person typed, and sends it after a pause.
    pub fn write(mut self, markdown: String) {
        self.change(|typing| typing.write(markdown));
        let later = spawn(async move {
            platform::pause(QUIET).await;
            self.flush();
        });
        if let Some(earlier) = self.timer.replace(Some(later)) {
            earlier.cancel();
        }
    }

    /// Takes a whole new text, such as one with a box ticked, and sends it now.
    pub fn save(self, markdown: String) {
        self.change(|typing| typing.write(markdown));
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
        self.change(Typing::replace);
        self.flush();
    }

    /// Ends a conflict with the text of the server.
    pub fn discard(self) {
        self.change(Typing::discard);
    }

    fn start(self) {
        let shared = self.shared.peek().clone();
        let next = shared.typing.borrow_mut().next();
        if let Some(text) = next {
            spawn_forever(self.send(shared, text));
        }
    }

    async fn send(self, shared: Rc<Shared>, first: Text) {
        let mut next = Some(first);
        let mut pause = FIRST_PAUSE;
        while let Some(text) = next {
            let answer = (shared.send)(text.clone()).await;
            if matches!(answer, Err(Unsaved::NoAnswer)) {
                if let Some(sent) = &mut shared.typing.borrow_mut().sent {
                    sent.is_lost = true;
                }
                self.show(&shared);
                platform::pause_offline(pause).await;
                pause = LONGEST_PAUSE.min(pause * 2);
                // The same text again: if the first try did arrive, saving it twice changes nothing.
                next = Some(text);
                continue;
            }
            pause = FIRST_PAUSE;
            let now = match &answer {
                Ok(text) | Err(Unsaved::Overtaken(text)) => Some(text.clone()),
                Err(Unsaved::Refused(_) | Unsaved::NoAnswer) => None,
            };
            next = shared.typing.borrow_mut().answered(answer);
            if let Some(now) = now {
                take(self.here, now);
            }
            self.show(&shared);
        }
    }

    fn change(self, change: impl FnOnce(&mut Typing)) {
        let shared = self.shared.peek().clone();
        change(&mut shared.typing.borrow_mut());
        self.show(&shared);
    }

    fn show(mut self, shared: &Shared) {
        let typing = shared.typing.borrow();
        if self.status.try_peek().is_err() {
            // The person has left the page. A draft that is not saved waits for the next visit.
            if !typing.is_dirty() {
                forget_draft(&shared.name, |kept: &Text| kept.markdown == typing.mine);
            }
            return;
        }
        let status = typing.status();
        if *self.status.peek() != status {
            self.status.set(status);
        }
        if *self.mine.peek() != typing.mine {
            self.mine.set(typing.mine.clone());
        }
        if typing.is_dirty() {
            let draft = Text {
                markdown: typing.mine.clone(),
                version: typing.base.version,
            };
            if self.draft.peek().as_ref() != Some(&draft) {
                self.draft.set(draft);
            }
        } else if self.draft.peek().is_some() {
            self.draft.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(markdown: &str, version: i32) -> Text {
        Text {
            markdown: markdown.to_owned(),
            version,
        }
    }

    fn typed(markdown: &str) -> Typing {
        let mut typing = Typing::new(text("a", 1), None);
        typing.open(true);
        typing.write(markdown.to_owned());
        typing
    }

    #[test]
    fn a_text_is_sent_once_and_what_came_after_it_goes_next() {
        let mut typing = typed("ab");
        assert_eq!(typing.status(), Status::Dirty);
        assert_eq!(typing.next(), Some(text("ab", 1)));
        assert_eq!(typing.status(), Status::Saving);
        typing.write("abc".to_owned());
        assert_eq!(typing.next(), None, "one request at a time");
        assert_eq!(typing.answered(Ok(text("ab", 2))), Some(text("abc", 2)));
        assert_eq!(typing.answered(Ok(text("abc", 3))), None);
        assert_eq!(typing.status(), Status::Saved);
    }

    #[test]
    fn an_answer_sends_nothing_that_nobody_asked_to_send() {
        let mut typing = typed("ab");
        typing.next();
        typing.write("abc".to_owned());
        assert_eq!(typing.answered(Ok(text("ab", 2))), None);
        assert_eq!(typing.status(), Status::Dirty);
        assert_eq!(typing.next(), Some(text("abc", 2)));
    }

    #[test]
    fn the_echo_of_an_own_save_is_no_conflict() {
        let mut typing = typed("ab");
        typing.next();
        typing.write("abc".to_owned());
        typing.arrived(text("ab", 2));
        assert_eq!(typing.answered(Ok(text("ab", 2))), None);
        assert_eq!(typing.status(), Status::Dirty);
        assert_eq!(typing.next(), Some(text("abc", 2)));
        typing.answered(Ok(text("abc", 3)));
        // Read before the second save, and here after it.
        typing.arrived(text("ab", 2));
        typing.arrived(text("abc", 3));
        assert_eq!(typing.mine, "abc");
        assert_eq!(typing.status(), Status::Saved);
    }

    #[test]
    fn a_text_of_someone_else_is_taken_in_only_when_nobody_types() {
        let mut typing = Typing::new(text("a", 1), None);
        typing.arrived(text("b", 2));
        assert_eq!((&*typing.mine, typing.status()), ("b", Status::Clean));

        typing.open(true);
        typing.arrived(text("c", 3));
        assert_eq!((&*typing.mine, typing.status()), ("b", Status::Clean));
        typing.write("b!".to_owned());
        assert_eq!(typing.status(), Status::Conflict(text("c", 3)));
        assert_eq!(typing.next(), None);
        typing.write("b".to_owned());
        typing.open(false);
        assert_eq!((&*typing.mine, typing.status()), ("c", Status::Clean));
    }

    #[test]
    fn a_conflict_ends_with_one_of_the_two_texts() {
        let overtaken = || {
            let mut typing = typed("mine");
            typing.next();
            let theirs = Err(Unsaved::Overtaken(text("theirs", 2)));
            assert_eq!(typing.answered(theirs), None);
            assert_eq!(typing.status(), Status::Conflict(text("theirs", 2)));
            typing
        };
        let mut typing = overtaken();
        typing.replace();
        assert_eq!(typing.next(), Some(text("mine", 2)));
        let mut typing = overtaken();
        typing.discard();
        assert_eq!((&*typing.mine, typing.status()), ("theirs", Status::Clean));
        assert_eq!(typing.next(), None);
    }

    #[test]
    fn a_text_of_someone_else_that_comes_before_the_answer_waits_for_it() {
        let mut typing = typed("mine");
        typing.next();
        typing.arrived(text("theirs", 3));
        assert_eq!(typing.status(), Status::Saving);
        typing.open(false);
        assert_eq!(typing.answered(Ok(text("mine", 2))), None);
        assert_eq!((&*typing.mine, typing.base.version), ("theirs", 3));
    }

    #[test]
    fn a_draft_goes_on_unless_the_text_moved() {
        let mut typing = Typing::new(text("a", 2), Some(text("mine", 2)));
        assert_eq!(typing.next(), Some(text("mine", 2)));

        let mut typing = Typing::new(text("a", 2), Some(text("mine", 1)));
        assert_eq!(typing.status(), Status::Conflict(text("a", 2)));
        assert_eq!(typing.next(), None);

        let typing = Typing::new(text("a", 2), Some(text("a", 1)));
        assert_eq!(typing.status(), Status::Clean);
    }

    #[test]
    fn a_refused_text_stays_and_goes_again_when_asked() {
        let mut typing = typed("mine");
        typing.next();
        typing.answered(Err(Unsaved::Refused("Too long.".to_owned())));
        assert_eq!(typing.status(), Status::Refused("Too long.".to_owned()));
        assert_eq!(typing.mine, "mine");
        assert_eq!(typing.next(), Some(text("mine", 1)));
    }
}
