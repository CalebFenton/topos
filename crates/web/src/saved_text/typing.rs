//! What to send of a text that is edited, and what one from the server means.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    pub markdown: String,
    pub version: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Clean,
    Dirty,
    Saving,
    Saved,
    Offline,
    /// The server said no, or failed.
    Refused(String),
    /// Someone else saved this text after the one that `mine` began from.
    Conflict(Text),
}

impl Status {
    /// Whether the text waits for the person, and not for the server.
    pub const fn is_draft(&self) -> bool {
        matches!(self, Self::Dirty | Self::Refused(_) | Self::Conflict(_))
    }

    pub const fn words(&self) -> &'static str {
        match self {
            Self::Dirty | Self::Saving => "Saving…",
            Self::Saved => "Saved",
            Self::Offline => "Offline — saved locally",
            Self::Clean | Self::Refused(_) | Self::Conflict(_) => "",
        }
    }
}

pub enum Unsaved {
    Overtaken(Text),
    Refused(String),
}

#[derive(Debug)]
pub(super) struct Typing {
    /// The newest text of the server that `mine` builds on.
    pub(super) base: Text,
    pub(super) mine: String,
    pub(super) sent: Option<Sent>,
    /// A later text of someone else, which waits until it cannot take words from `mine`.
    newer: Option<Text>,
    /// A box on the page holds `mine`, so only the person who types may change it.
    is_open: bool,
    has_saved: bool,
    refused: Option<String>,
}

/// The request under way.
#[derive(Debug)]
pub(super) struct Sent {
    markdown: String,
    /// The page asked to send again before the answer came.
    is_asked: bool,
    /// No answer came, and it goes out again.
    pub(super) is_lost: bool,
}

impl Typing {
    pub(super) fn new(saved: Text, draft: Option<Text>) -> Self {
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

    /// The text for a reader: without a draft, and with what is on its way to the server.
    pub(super) fn shown(&self) -> &str {
        let sent = self.sent.as_ref().map(|sent| &sent.markdown);
        sent.unwrap_or(&self.base.markdown)
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.mine != self.base.markdown
    }

    pub(super) fn status(&self) -> Status {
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

    pub(super) fn write(&mut self, markdown: String) {
        self.mine = markdown;
        self.refused = None;
        self.settle();
    }

    pub(super) fn open(&mut self, is_open: bool) {
        self.is_open = is_open;
        // The note is about the last visit to the box.
        self.has_saved &= !is_open;
        self.settle();
    }

    /// The text to send now, if there is one. One request at a time.
    pub(super) fn next(&mut self) -> Option<Text> {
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
    pub(super) fn answered(&mut self, answer: Result<Text, Unsaved>) -> Option<Text> {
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
        }
        if sent.is_asked { self.next() } else { None }
    }

    /// Takes a text that the server has now. It can be the one that this page sent: the change
    /// stream can be faster than the answer to the request.
    pub(super) fn arrived(&mut self, text: Text) {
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

    pub(super) fn replace(&mut self) {
        if let Some(newer) = self.newer.take() {
            self.base = newer;
        }
    }

    pub(super) fn discard(&mut self) {
        self.replace();
        self.mine.clone_from(&self.base.markdown);
        self.refused = None;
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

    /// The page of a text can close and open again while a save waits for the network.
    #[test]
    fn a_text_that_is_opened_again_during_its_save_goes_on() {
        let mut typing = typed("ab");
        typing.next();
        typing.open(false);
        typing.arrived(text("a", 1));
        typing.open(true);
        assert_eq!(typing.mine, "ab");
        typing.write("abc".to_owned());
        assert_eq!(typing.next(), None, "one request at a time");
        assert_eq!(typing.answered(Ok(text("ab", 2))), Some(text("abc", 2)));
        assert_eq!(typing.answered(Ok(text("abc", 3))), None);
        assert_eq!(typing.status(), Status::Saved);
    }
}
