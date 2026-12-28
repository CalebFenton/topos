mod row;

use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::replica::RequestError;
use topos_api::{
    ClientEventKind, DraftOutcome, Issue, IssueId, IssueRow, ProblemType, TeamId, Title,
};

use crate::api::{FormRequest, use_form_request};
use crate::commands::Commands;
use crate::dialog::Dialog;
use crate::draft::{Draft, use_draft};
use crate::field_picker::FieldButton;
use crate::icons::{Glyph, Icon};
use crate::issue_fields::Field;
use crate::platform;
use crate::preferences::{Preferences, Switch};
use crate::route::Route;
use crate::session::Workspace;
use crate::similar::{SimilarToDraft, draft_query};
use crate::telemetry;
use crate::text_box::TextBox;
use row::{begin, changed, fitted, next, request};

/// Where this browser keeps the team of the issue that was made last.
const TEAM: &str = "new-issue-team";

async fn create(form: FormRequest, row: IssueRow, has_team: bool) -> Result<Issue, String> {
    let title = Title::try_from(row.title.as_str()).map_err(|why| format!("Title: {why}"))?;
    if !has_team {
        return Err("No teams in this workspace. Create a team in Settings.".to_owned());
    }
    let (key, team) = (row.id.to_string(), row.team_id.to_string());
    match form.ask(Issue::create(&request(row, title)).key(key)).await {
        Ok(issue) => {
            platform::store(TEAM, &team);
            Ok(issue)
        }
        Err(RequestError::Refused(problem))
            if problem.r#type == ProblemType::IdempotencyKeyReused =>
        {
            Err(
                "Issue was already created without your latest edits. Update it in the list \
                 and discard this draft."
                    .to_owned(),
            )
        }
        Err(error) => Err(format!("Could not create issue: {error}")),
    }
}

/// What the telemetry hears of a draft when the dialog is done with it.
struct DraftVisit {
    began: Timestamp,
    similar_shown: usize,
    similar_opened: usize,
    is_over: bool,
}

impl DraftVisit {
    fn new() -> Self {
        Self {
            began: Timestamp::now(),
            similar_shown: 0,
            similar_opened: 0,
            is_over: false,
        }
    }

    fn end(&mut self, outcome: DraftOutcome) {
        if !std::mem::replace(&mut self.is_over, true) {
            telemetry::record(ClientEventKind::NewIssue {
                outcome,
                similar_shown: self.similar_shown,
                similar_opened: self.similar_opened,
                duration_ms: telemetry::milliseconds_since(self.began),
            });
        }
    }
}

/// The draft with what this dialog shows of it.
#[derive(Clone, Copy, PartialEq)]
struct NewDraft {
    row: Memo<IssueRow>,
    draft: Draft<IssueRow>,
    form: FormRequest,
    /// The dialog stays for another issue.
    more: Signal<bool>,
    visit: CopyValue<DraftVisit>,
}

impl NewDraft {
    fn change(self, change: impl FnOnce(&mut IssueRow)) {
        let mut row = self.row.peek().clone();
        change(&mut row);
        self.set(row);
    }

    fn set(mut self, row: IssueRow) {
        // Another issue after one that was created.
        if self.visit.peek().is_over {
            self.visit.set(DraftVisit::new());
        }
        self.draft.set(row);
    }
}

#[component]
pub fn CreateIssue(parent: Option<IssueId>) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let preferences: Signal<Preferences> = use_context();
    let draft: Draft<IssueRow> = use_draft(|| format!("new-issue:{}", workspace.slug()));
    let form = use_form_request();
    let more = use_signal(|| false);
    let mut start = use_signal(|| {
        let kept = draft.get();
        let replica = workspace.replica.peek();
        let team = platform::stored(TEAM).and_then(|id| id.parse().ok());
        let team = team.map(TeamId);
        let start = begin(kept.clone(), parent.and_then(|id| replica.issue(id)), team);
        if kept.is_some_and(|kept| kept != start) {
            draft.set(start.clone());
        }
        start
    });
    let row = use_memo(move || {
        let row = draft.get().unwrap_or_else(|| start.read().clone());
        fitted(row, &workspace.replica.read())
    });
    let mut visit = use_hook(|| CopyValue::new(DraftVisit::new()));
    use_drop(move || visit.write().end(DraftOutcome::Abandoned));
    let new = NewDraft {
        row,
        draft,
        form,
        more,
        visit,
    };
    let send = move || async move {
        if form.busy() {
            return;
        }
        let written = row.peek().clone();
        let has_team = {
            let replica = workspace.replica.peek();
            replica.names().team_of(written.team_id).is_some()
        };
        let created = create(form, written.clone(), has_team).await;
        if created.is_ok() {
            visit.write().end(DraftOutcome::Created);
        }
        match created {
            Ok(issue) if *more.peek() => {
                workspace.say(format!("Created {}.", issue.key));
                start.set(next(written));
                draft.clear();
            }
            Ok(issue) => {
                draft.clear();
                commands.close();
                if preferences.peek().is_on(Switch::OpenCreated) {
                    navigator().push(Route::issue(workspace.slug(), issue.key));
                } else {
                    commands.created(issue.key);
                }
            }
            Err(why) => form.fail(why),
        }
    };
    let onsend = use_callback(move |()| {
        spawn(send());
    });
    rsx! {
        Dialog { class: "create", label: "New issue", onclose: move |()| commands.close(),
            Top { new }
            // Key on the id so that the next issue of "Create more" starts with empty inputs.
            for id in [row.read().id] {
                Body { key: "{id}", new, onsend }
            }
        }
    }
}

#[component]
fn Top(new: NewDraft) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let replica = workspace.replica.read();
    let above = new.row.read().parent_id.and_then(|id| replica.issue(id));
    rsx! {
        div { class: "top",
            if let Some(above) = above {
                p { class: "target",
                    "Sub-issue of {replica.key_of(above)} {above.title} "
                    button {
                        r#type: "button",
                        class: "quiet",
                        "aria-label": "Remove parent",
                        onclick: move |_| new.change(|row| row.parent_id = None),
                        "Remove"
                    }
                }
            } else {
                h2 { "New issue" }
            }
            button {
                r#type: "button",
                class: "quiet close",
                "aria-label": "Close",
                title: "Close (Esc)",
                onclick: move |_| commands.close(),
                Icon { glyph: Glyph::Close }
            }
        }
    }
}

#[component]
fn Body(new: NewDraft, onsend: EventHandler) -> Element {
    let commands: Commands = use_context();
    let NewDraft {
        row,
        draft,
        form,
        mut more,
        mut visit,
    } = new;
    let query = use_memo(move || {
        let row = row.read();
        draft_query(&row.title, row.description.as_deref().unwrap_or_default())
    });
    rsx! {
        input {
            class: "title",
            "aria-label": "Title",
            placeholder: "Title",
            autofocus: true,
            autocomplete: "off",
            maxlength: 255,
            initial_value: "{row.peek().title}",
            // `autofocus` counts only when the dialog opens, not for the next issue.
            onmounted: move |event| async move {
                _ = event.set_focus(true).await;
            },
            oninput: move |event| new.change(|row| row.title = event.value()),
            onkeydown: move |event| {
                let system = event.modifiers().intersects(Modifiers::CONTROL | Modifiers::META);
                if system && event.key() == Key::Enter && !event.is_composing() {
                    event.prevent_default();
                    onsend.call(());
                }
            },
        }
        TextBox {
            label: "Description",
            placeholder: "Add description…",
            text: row.peek().description.clone().unwrap_or_default(),
            save: "Create",
            form,
            oninput: move |text: String| {
                new.change(|row| row.description = (!text.is_empty()).then_some(text));
            },
            onsave: move |()| onsend.call(()),
            onleave: move |()| commands.close(),
            Chips { new }
            label { class: "toggle",
                input {
                    r#type: "checkbox",
                    role: "switch",
                    checked: more(),
                    onchange: move |event| more.set(event.checked()),
                }
                " Create more"
            }
            if draft.is_some() {
                button {
                    r#type: "button",
                    class: "quiet",
                    onclick: move |_| {
                        visit.write().end(DraftOutcome::Discarded);
                        draft.clear();
                        commands.close();
                    },
                    "Discard"
                }
            }
        }
        // Shown below the title, and last here so that Tab leads from the title to the description.
        // The draft stays for the next time.
        SimilarToDraft {
            query,
            onshow: move |shown| {
                let mut visit = visit.write();
                visit.similar_shown = visit.similar_shown.max(shown);
            },
            onopen: move |()| {
                visit.write().similar_opened += 1;
                commands.close();
            },
        }
    }
}

#[component]
fn Chips(new: NewDraft) -> Element {
    let Workspace { replica, .. } = use_context();
    let NewDraft { row, .. } = new;
    let shown = replica.read();
    let names = shown.names();
    let now = row.read();
    let is_offered = |field: &Field| match field {
        Field::Labels => !names.labels.is_empty(),
        Field::Project => !names.projects.is_empty(),
        _ => names.team_of(now.team_id).is_some(),
    };
    let mut fields = Field::of(&now, names);
    // The team is the last of an issue that is there, and the first to choose for a new one.
    fields.rotate_right(1);
    fields.retain(is_offered);
    rsx! {
        div { class: "chips line",
            for field in fields {
                FieldButton {
                    key: "{field:?}",
                    id: "new-{field.id()}",
                    title: field.title(),
                    label: "{field.name()}: {field.value(&now, names).as_deref().unwrap_or(\"none\")}",
                    choices: move |()| {
                        field.choices(replica.read().names(), &[row.read().clone()])
                    },
                    stays_open: field.holds_several(),
                    onpick: move |patch| {
                        let after = changed(&row.peek(), patch, replica.peek().names());
                        if let Some(after) = after {
                            new.set(after);
                        }
                    },
                    {field.draw(&now, names, field.name())}
                }
            }
        }
    }
}
