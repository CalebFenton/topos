use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::replica::ask;
use topos_api::{
    Actor, Answer, Client, ClientError, Issue, IssueId, IssuePatch, Markdown as Written, Problem,
    ProblemType, Project, ProjectId, ProjectPatch, Ref,
};

use crate::attach::{AttachButton, Attaching, use_attaching};
use crate::autosave::{Autosave, Saving, Status, Unsaved, use_autosave};
use crate::call::{Failure, use_calls};
use crate::earlier::{Earlier, EarlierButton, Texts};
use crate::editor::{Conflict, Text};
use crate::fields::PAGE;
use crate::markdown::{Markdown, toggled};
use crate::platform;
use crate::text_box::{Typed, is_system};
use crate::written::{When, Who};

#[derive(Clone, Copy, PartialEq)]
pub enum Of {
    Issue(IssueId),
    Project(ProjectId),
}

impl Of {
    pub fn named(self) -> Ref {
        match self {
            Self::Issue(id) => id.to_string().into(),
            Self::Project(id) => id.to_string().into(),
        }
    }

    async fn replace(self, client: &Client, text: Text) -> Result<Text, ClientError> {
        let description = Some(Some(Written(text.markdown))).into();
        let description_version = Some(text.version).into();
        let (saved, version) = match self {
            Self::Issue(_) => {
                let patch = IssuePatch {
                    description,
                    description_version,
                    ..IssuePatch::default()
                };
                let answer = ask(client, &Issue::update(&self.named(), &patch)).await;
                let saved: Issue = answer.and_then(Answer::read)?;
                (saved.description, saved.description_version)
            }
            Self::Project(_) => {
                let patch = ProjectPatch {
                    description,
                    description_version,
                    ..ProjectPatch::default()
                };
                let answer = ask(client, &Project::update(&self.named(), &patch)).await;
                let saved: Project = answer.and_then(Answer::read)?;
                (saved.description, saved.description_version)
            }
        };
        Ok(Text {
            markdown: saved.unwrap_or_default(),
            version,
        })
    }
}

/// `merged` is how many issues were merged into this one: it holds their texts. `children` are the
/// tools of the reader.
#[component]
pub fn Description(
    of: Of,
    text: Signal<Option<Text>>,
    refused: Signal<Option<String>>,
    by: Option<(Actor, Timestamp)>,
    writing: Signal<bool>,
    #[props(default)] merged: usize,
    children: Element,
) -> Element {
    match text() {
        Some(saved) => rsx! {
            Live { of, saved, here: text, by, writing, merged, {children} }
        },
        None => rsx! {
            section { class: "description", "aria-busy": true,
                if let Some(why) = refused() {
                    p { class: "failure", role: "alert", "{why}" }
                } else {
                    p { class: "quiet", "Loading description…" }
                }
            }
        },
    }
}

/// Mounts once for a text and stays through its versions, so that a save never takes the caret away.
#[component]
fn Live(
    of: Of,
    saved: Text,
    here: Signal<Option<Text>>,
    by: Option<(Actor, Timestamp)>,
    writing: Signal<bool>,
    merged: usize,
    children: Element,
) -> Element {
    let mut writing = writing;
    let mut older = use_signal(|| false);
    // Where in the text the person clicked, in bytes.
    let mut caret = use_signal(|| None::<usize>);
    let (version, is_empty) = (saved.version, saved.markdown.is_empty());
    let client: Client = use_context();
    let send = move |text| Box::pin(save(client.clone(), of, text)) as Saving;
    let autosave = use_autosave(|| format!("description:{}", of.named()), saved, here, send);
    let calls = use_calls();
    let attaching = use_attaching(calls);
    use_effect(move || autosave.open(writing()));

    let leave = use_callback(move |()| {
        autosave.flush();
        // An upload still has to write into the box.
        if !attaching.is_busy() {
            writing.set(false);
            caret.set(None);
        }
    });
    let onkeydown = use_callback(move |event: KeyboardEvent| {
        let is_done = match event.key() {
            Key::Escape => true,
            Key::Enter => is_system(&event),
            _ => false,
        };
        if is_done && !event.is_composing() {
            event.prevent_default();
            leave.call(());
            platform::focus(PAGE);
        }
    });
    let onfocusout = move |event: FocusEvent| {
        if !writing() || platform::stays_in(&event.data(), ".description") {
            return;
        }
        // The person comes back to the box from another window or from the file dialog.
        if platform::has_focus() {
            leave.call(());
        } else {
            autosave.flush();
        }
    };
    let status = autosave.status();
    let is_writing = writing() || matches!(status, Status::Conflict(_));
    rsx! {
        section { class: "description", "aria-label": "Description", onfocusout,
            if let Status::Conflict(theirs) = &status {
                DescriptionConflict { autosave, saved: theirs.clone(), by: by.clone(), writing }
            }
            if is_writing {
                Writing { autosave, attaching, caret: caret(), focus: writing(), onkeydown }
            } else {
                Reading {
                    autosave,
                    onwrite: move |at| {
                        caret.set(at);
                        older.set(false);
                        writing.set(true);
                    },
                }
            }
            if let Status::Refused(why) = &status {
                p { class: "failure", role: "alert", "Could not save: {why}" }
            }
            Failure { calls }
            DescriptionFooter {
                is_empty,
                is_writing,
                by,
                status,
                attaching,
                onkeydown,
                has_history: version > 1 || merged > 0,
                older,
                {children}
            }
            if older() && !is_writing {
                Earlier {
                    of: Texts::Description(of),
                    edition: (version, merged),
                    older,
                    onagain: move |markdown| {
                        autosave.save(markdown);
                        older.set(false);
                    },
                }
            }
        }
    }
}

#[component]
fn DescriptionConflict(
    autosave: Autosave,
    saved: Text,
    by: Option<(Actor, Timestamp)>,
    writing: Signal<bool>,
) -> Element {
    let mut writing = writing;
    rsx! {
        Conflict {
            mine: autosave.mine(),
            saved,
            by,
            onreplace: move |()| {
                autosave.replace();
                writing.set(false);
                platform::focus(PAGE);
            },
            ondiscard: move |()| {
                autosave.discard();
                writing.set(false);
                platform::focus(PAGE);
            },
        }
    }
}

#[component]
fn DescriptionFooter(
    is_empty: bool,
    is_writing: bool,
    by: Option<(Actor, Timestamp)>,
    status: Status,
    attaching: Attaching,
    onkeydown: EventHandler<KeyboardEvent>,
    has_history: bool,
    older: Signal<bool>,
    children: Element,
) -> Element {
    rsx! {
        footer {
            if !is_empty && let Some((actor, at)) = by {
                span { class: "by",
                    Who { actor }
                    When { at }
                }
            }
            span { class: "tools",
                span { class: "save-state quiet", role: "status", {said(&status)} }
                if is_writing {
                    // Safari gives a clicked button no focus, so the box keeps it.
                    span { onmousedown: move |event| event.prevent_default(), onkeydown,
                        AttachButton { attaching }
                    }
                } else {
                    if has_history {
                        EarlierButton { older }
                    }
                    {children}
                }
            }
        }
    }
}

const fn said(status: &Status) -> &'static str {
    match status {
        Status::Dirty | Status::Saving => "Saving…",
        Status::Saved => "Saved",
        Status::Offline => "Offline — saved locally",
        Status::Clean | Status::Refused(_) | Status::Conflict(_) => "",
    }
}

const EMPTY: &str = "Add description…";

#[component]
fn Writing(
    autosave: Autosave,
    attaching: Attaching,
    caret: Option<usize>,
    focus: bool,
    onkeydown: EventHandler<KeyboardEvent>,
) -> Element {
    let first = use_hook(|| autosave.peek());
    let caret = caret.filter(|at| first.is_char_boundary(*at));
    rsx! {
        Typed {
            label: "Description",
            class: "live-description",
            placeholder: "{EMPTY}",
            caret: caret.unwrap_or(first.len()),
            first,
            focus,
            attaching,
            oninput: move |markdown| autosave.write(markdown),
            onkeydown,
        }
    }
}

/// `onwrite` gets the byte of the text where the clicked block begins.
#[component]
fn Reading(autosave: Autosave, onwrite: EventHandler<Option<usize>>) -> Element {
    let mut pressed = use_signal(|| None);
    let text = autosave.mine();
    if text.trim().is_empty() {
        return rsx! {
            button { class: "quiet add-description", title: "Edit description (E)", onclick: move |_| onwrite.call(None), {EMPTY} }
        };
    }
    rsx! {
        div {
            class: "live-text",
            onmousedown: move |event| pressed.set(Some(event.client_coordinates())),
            onclick: move |event| {
                let at = event.client_coordinates();
                // A person who drags selects text to copy it.
                let is_drag = pressed.take().is_some_and(|from| (at - from).length() > 4.0);
                if !is_drag && !platform::is_on_control(&event.data()) {
                    let block = platform::clicked_attribute(&event.data(), "data-at");
                    onwrite.call(block.and_then(|at| at.parse().ok()));
                }
            },
            Markdown {
                text,
                has_places: true,
                ontoggle: move |nth| {
                    if let Some(text) = toggled(&autosave.peek(), nth) {
                        autosave.save(text);
                    }
                },
            }
        }
    }
}

async fn save(client: Client, of: Of, text: Text) -> Result<Text, Unsaved> {
    of.replace(&client, text)
        .await
        .map_err(|error| match error {
            ClientError::Refused(problem) => {
                let is_overtaken = problem.r#type == ProblemType::DescriptionChanged;
                match newer_text(&problem).filter(|_| is_overtaken) {
                    Some(newer) => Unsaved::Overtaken(newer),
                    None => Unsaved::Refused(problem.to_string()),
                }
            }
            ClientError::NoAnswer { .. } => Unsaved::NoAnswer,
        })
}

fn newer_text(problem: &Problem) -> Option<Text> {
    let current = problem.current.as_ref()?;
    let version = current.get("descriptionVersion")?.as_i64()?;
    let text = current.get("description")?;
    Some(Text {
        markdown: text.as_str().unwrap_or_default().to_owned(),
        version: version.try_into().ok()?,
    })
}
