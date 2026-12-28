use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::replica::RequestError;
use topos_api::{
    Field as Given, Issue, IssueId, IssuePatch, IssueRow, Markdown, Names, NewIssue, Parts,
    Priority, ProblemType, ReadMark, Ref, StatusId, Team, TeamId, Times, Title,
};
use uuid::Uuid;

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
use crate::text_box::TextBox;

/// Where this browser keeps the team of the issue that was made last.
const TEAM: &str = "new-issue-team";

/// The issue that a person writes is a row like any other, so that the pickers and the rules of an
/// edit serve it too. Its `id` is also the `Idempotency-Key`: a create that is sent again after a
/// lost answer makes no second issue. [`fitted`] gives it a team and a status.
fn blank(team: Option<TeamId>) -> IssueRow {
    let now = Timestamp::now();
    IssueRow {
        id: IssueId::new(),
        team_id: team.unwrap_or(TeamId(Uuid::nil())),
        number: 0,
        title: String::new(),
        description: None,
        description_version: 0,
        status_id: StatusId(Uuid::nil()),
        priority: Priority::None,
        assignee_id: None,
        parent_id: None,
        project_id: None,
        milestone_id: None,
        cycle_id: None,
        due_date: None,
        estimate: None,
        rank: 0,
        created_by_user_id: None,
        created_by_is_agent: false,
        created_by_client: String::new(),
        created_at: now,
        updated_at: now,
        trashed_at: None,
        times: Times::default(),
        read: ReadMark::default(),
        parts: Parts::default(),
    }
}

fn default_status(team: &Team) -> Option<StatusId> {
    let mut statuses = team.statuses.iter();
    let default = statuses.find(|status| status.name == team.default_status);
    default.map(|status| status.id)
}

/// The draft as the workspace takes it now: its team, its status or a label can be gone since it
/// was written.
fn fitted(mut row: IssueRow, names: &Names) -> IssueRow {
    let known = names.team_of(row.team_id);
    if let Some(team) = known.or_else(|| names.teams.first()) {
        row.team_id = team.id;
        if team
            .statuses
            .iter()
            .all(|status| status.id != row.status_id)
        {
            row.status_id = default_status(team).unwrap_or(row.status_id);
        }
    }
    let known = &names.labels;
    let label_ids = &mut row.parts.label_ids;
    label_ids.retain(|id| known.iter().any(|label| label.id == *id));
    row
}

/// Follows the rules of an edit: another team maps the status, another project drops the
/// milestone. A status that nobody chose stays the default of whichever team.
fn changed(row: &IssueRow, patch: IssuePatch, names: &Names) -> Option<IssueRow> {
    let chooses_status = !patch.status.is_absent();
    let before = names.team_of(row.team_id).and_then(default_status);
    let mut after = patch
        .apply(row, names, |_| None, None, row.created_at)
        .ok()?;
    if after.team_id != row.team_id && before == Some(row.status_id) && !chooses_status {
        let default = names.team_of(after.team_id).and_then(default_status);
        after.status_id = default.unwrap_or(after.status_id);
    }
    Some(after)
}

/// A draft keeps its words under another parent, and takes that one's team and project.
fn begin(draft: Option<IssueRow>, parent: Option<&IssueRow>, team: Option<TeamId>) -> IssueRow {
    let start = draft.unwrap_or_else(|| blank(team));
    match parent {
        Some(parent) if start.parent_id != Some(parent.id) => IssueRow {
            parent_id: Some(parent.id),
            team_id: parent.team_id,
            status_id: StatusId(Uuid::nil()),
            project_id: parent.project_id,
            milestone_id: None,
            cycle_id: None,
            ..start
        },
        _ => start,
    }
}

/// Another issue with the same fields.
fn next(row: IssueRow) -> IssueRow {
    IssueRow {
        id: IssueId::new(),
        title: String::new(),
        description: None,
        ..row
    }
}

fn request(row: IssueRow, title: Title) -> NewIssue {
    fn named(id: Option<impl ToString>) -> Given<Option<Ref>> {
        Some(id.map(|id| id.to_string().into())).into()
    }
    let labels = row.parts.label_ids.iter();
    NewIssue {
        r#ref: None.into(),
        id: Some(row.id).into(),
        team: row.team_id.to_string().into(),
        number: None.into(),
        title,
        description: Some(row.description.map(Markdown)).into(),
        status: Some(row.status_id.to_string().into()).into(),
        priority: Some(row.priority).into(),
        assignee: named(row.assignee_id),
        project: named(row.project_id),
        milestone: named(row.milestone_id),
        cycle: named(row.cycle_id),
        parent: named(row.parent_id),
        due_date: Some(row.due_date).into(),
        estimate: Some(row.estimate).into(),
        labels: Some(labels.map(|id| id.to_string().into()).collect()).into(),
        blocks: None.into(),
        blocked_by: None.into(),
    }
}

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

/// The draft with what this dialog shows of it.
#[derive(Clone, Copy, PartialEq)]
struct NewDraft {
    row: Memo<IssueRow>,
    draft: Draft<IssueRow>,
    form: FormRequest,
    /// The dialog stays for another issue.
    more: Signal<bool>,
}

impl NewDraft {
    fn change(self, change: impl FnOnce(&mut IssueRow)) {
        let mut row = self.row.peek().clone();
        change(&mut row);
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
        fitted(row, workspace.replica.read().names())
    });
    let new = NewDraft {
        row,
        draft,
        form,
        more,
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
        match create(form, written.clone(), has_team).await {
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
                        draft.clear();
                        commands.close();
                    },
                    "Discard"
                }
            }
        }
        // Shown below the title, and last here so that Tab leads from the title to the description.
        // The draft stays for the next time.
        SimilarToDraft { query, onopen: move |()| commands.close() }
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
                            new.draft.set(after);
                        }
                    },
                    {field.draw(&now, names, field.name())}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use topos_api::{Category, Color, Status};

    use super::*;

    fn team(key: &str, default_status: &str) -> Team {
        let status = |(position, name): (i32, &str)| Status {
            id: StatusId::new(),
            name: name.to_owned(),
            category: Category::Unstarted,
            position,
            color: Color(String::new()),
            review: false,
        };
        Team {
            id: TeamId::new(),
            key: key.to_owned(),
            name: key.to_owned(),
            default_status: default_status.to_owned(),
            cycles: None,
            statuses: (0..).zip(["Todo", "Ready"]).map(status).collect(),
        }
    }

    #[test]
    fn a_draft_takes_the_default_status_of_its_team_until_a_person_chooses_one() {
        let names = Names {
            teams: vec![team("ENG", "Todo"), team("OPS", "Ready")],
            ..Names::default()
        };
        let [eng, ops] = &names.teams[..] else {
            panic!("two teams");
        };
        let gone = IssueRow {
            team_id: TeamId::new(),
            status_id: StatusId::new(),
            ..begin(None, None, None)
        };
        let row = fitted(gone, &names);
        assert_eq!((row.team_id, row.status_id), (eng.id, eng.statuses[0].id));

        let to_ops = || IssuePatch {
            team: Some("OPS".into()).into(),
            ..IssuePatch::default()
        };
        let moved = changed(&row, to_ops(), &names).unwrap();
        assert_eq!(
            (moved.team_id, moved.status_id),
            (ops.id, ops.statuses[1].id)
        );

        let chosen = IssuePatch {
            status: Some("Ready".into()).into(),
            ..IssuePatch::default()
        };
        let chosen = changed(&row, chosen, &names).unwrap();
        let moved = changed(&chosen, to_ops(), &names).unwrap();
        assert_eq!(moved.status_id, ops.statuses[1].id);
        let back = IssuePatch {
            team: Some("ENG".into()).into(),
            status: Some("Ready".into()).into(),
            ..IssuePatch::default()
        };
        let back = changed(&moved, back, &names).unwrap();
        assert_eq!(back.status_id, eng.statuses[1].id);
    }
}
