use dioxus::prelude::*;
use jiff::Timestamp;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use topos_api::{
    ClientError, CycleId, Field as Given, Issue, IssueId, IssuePatch, IssueRow, LabelId, Markdown,
    MilestoneId, Names, NewIssue, Parts, Priority, ProblemType, ProjectId, ReadMark, Ref, StatusId,
    Team, TeamId, Times, Title, UserId,
};

use crate::call::{Calls, use_calls};
use crate::fields;
use crate::icons::{Avatar, Dot, Glyph, Icon, PriorityIcon, StatusIcon, priority_name};
use crate::options::{Preferences, Switch};
use crate::overlay::Commands;
use crate::picker::{Field, FieldPicker, points};
use crate::platform;
use crate::route::Route;
use crate::session::Workspace;
use crate::similar::{SimilarToDraft, draft_query};
use crate::text_box::{Draft, TextBox, use_draft};
use crate::written::date;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Writing {
    /// Reused as `Idempotency-Key` so retrying after a lost response does not
    /// duplicate the issue.
    id: IssueId,
    title: String,
    markdown: String,
    team: Option<TeamId>,
    status: Option<StatusId>,
    priority: Priority,
    assignee: Option<UserId>,
    project: Option<ProjectId>,
    parent: Option<IssueId>,
    // A draft from before labels were in this dialog has none.
    #[serde(default)]
    labels: Vec<LabelId>,
    milestone: Option<MilestoneId>,
    cycle: Option<CycleId>,
    due_date: Option<Date>,
    estimate: Option<i32>,
}

const TEAM: &str = "new-issue-team";

fn blank() -> Writing {
    Writing {
        id: IssueId::new(),
        title: String::new(),
        markdown: String::new(),
        team: platform::stored(TEAM).and_then(|id| Some(TeamId(id.parse().ok()?))),
        status: None,
        priority: Priority::None,
        assignee: None,
        project: None,
        parent: None,
        labels: Vec::new(),
        milestone: None,
        cycle: None,
        due_date: None,
        estimate: None,
    }
}

fn named(id: Option<impl ToString>) -> Given<Option<Ref>> {
    Some(id.map(|id| id.to_string().into())).into()
}

impl Writing {
    fn request(self, team: TeamId, title: Title) -> NewIssue {
        NewIssue {
            r#ref: None.into(),
            id: Some(self.id).into(),
            team: team.to_string().into(),
            number: None.into(),
            title,
            description: Some(Some(Markdown(self.markdown))).into(),
            status: self.status.map(|id| id.to_string().into()).into(),
            priority: Some(self.priority).into(),
            assignee: named(self.assignee),
            project: named(self.project),
            milestone: named(self.milestone),
            cycle: named(self.cycle),
            parent: named(self.parent),
            due_date: Some(self.due_date).into(),
            estimate: Some(self.estimate).into(),
            labels: Some(self.labels.iter().map(|id| id.to_string().into()).collect()).into(),
            blocks: None.into(),
            blocked_by: None.into(),
        }
    }

    fn team_in<'a>(&self, names: &'a Names) -> Option<&'a Team> {
        let chosen = self.team.and_then(|id| names.team_of(id));
        chosen.or_else(|| names.teams.first())
    }

    /// Leaves out labels that are deleted since: the picker has no line to take them off.
    fn checked(mut self, names: &Names) -> (Self, Option<TeamId>) {
        let is_known = |id: &LabelId| names.labels.iter().any(|label| label.id == *id);
        self.labels.retain(is_known);
        let team = self.team_in(names).map(|team| team.id);
        (self, team)
    }

    /// Another issue with the same fields.
    fn next(self) -> Self {
        Self {
            id: IssueId::new(),
            title: String::new(),
            markdown: String::new(),
            ..self
        }
    }

    /// The issue as it would be in `team`, so that the pickers of an issue serve a draft too.
    fn row(&self, team: &Team) -> Option<IssueRow> {
        let mut statuses = team.statuses.iter();
        let default = statuses.find(|status| status.name == team.default_status);
        let now = Timestamp::now();
        Some(IssueRow {
            id: self.id,
            team_id: team.id,
            number: 0,
            title: String::new(),
            description: None,
            description_version: 0,
            status_id: self.status.or(default.map(|status| status.id))?,
            priority: self.priority,
            assignee_id: self.assignee,
            parent_id: self.parent,
            project_id: self.project,
            milestone_id: self.milestone,
            cycle_id: self.cycle,
            due_date: self.due_date,
            estimate: self.estimate,
            rank: 0,
            created_by_user_id: None,
            created_by_is_agent: false,
            created_by_client: String::new(),
            created_at: now,
            updated_at: now,
            trashed_at: None,
            times: Times::default(),
            read: ReadMark::default(),
            parts: Parts {
                label_ids: self.labels.clone(),
                ..Parts::default()
            },
        })
    }

    /// Follows the rules of an edit: another team maps the status, another project drops the milestone.
    fn changed(self, patch: IssuePatch, names: &Names) -> Option<Self> {
        // A status that nobody chose stays the default of whichever team.
        let is_default = self.status.is_none() && patch.status.is_absent();
        let before = self.row(self.team_in(names)?)?;
        let row = patch.apply(&before, names, |_| None, None, before.created_at);
        let row = row.ok()?;
        Some(Self {
            team: Some(row.team_id),
            status: (!is_default).then_some(row.status_id),
            priority: row.priority,
            assignee: row.assignee_id,
            project: row.project_id,
            labels: row.parts.label_ids,
            milestone: row.milestone_id,
            cycle: row.cycle_id,
            due_date: row.due_date,
            estimate: row.estimate,
            ..self
        })
    }
}

/// A draft keeps its words under another parent, and takes that one's team and project.
fn begin(draft: Option<Writing>, parent: Option<&IssueRow>) -> Writing {
    let start = draft.unwrap_or_else(blank);
    match parent {
        Some(parent) if start.parent != Some(parent.id) => Writing {
            parent: Some(parent.id),
            team: Some(parent.team_id),
            status: None,
            project: parent.project_id,
            milestone: None,
            cycle: None,
            ..start
        },
        _ => start,
    }
}

async fn create(calls: Calls, writing: Writing, team: Option<TeamId>) -> Result<Issue, String> {
    let title = Title::try_from(writing.title.as_str()).map_err(|why| format!("Title: {why}"))?;
    let team = team.ok_or("No teams in this workspace. Create a team in Settings.")?;
    let key = writing.id.to_string();
    let call = Issue::create(&writing.request(team, title)).key(key);
    match calls.ask(call).await {
        Ok(issue) => {
            platform::store(TEAM, &team.to_string());
            Ok(issue)
        }
        Err(ClientError::Refused(problem))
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

/// The field that is asked for, and the corner of its chip.
type Asked = Option<(Field, f64, f64)>;

#[component]
pub fn CreateIssue(parent: Option<IssueId>) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let preferences: Signal<Preferences> = use_context();
    let draft: Draft<Writing> = use_draft(|| format!("new-issue:{}", workspace.slug()));
    let calls = use_calls();
    let more = use_signal(|| false);
    let asking = use_signal(|| None);
    let start = use_signal(|| {
        let kept = draft.get();
        let replica = workspace.replica.peek();
        let start = begin(kept.clone(), parent.and_then(|id| replica.issue(id)));
        if kept.is_some_and(|kept| kept != start) {
            draft.set(start.clone());
        }
        start
    });
    let writing = use_memo(move || draft.get().unwrap_or_else(|| start.read().clone()));

    let send = move || async move {
        if calls.busy() {
            return;
        }
        let (written, team) = {
            let replica = workspace.replica.peek();
            writing.peek().clone().checked(replica.names())
        };
        match create(calls, written.clone(), team).await {
            Ok(issue) if *more.peek() => {
                workspace.say(format!("Created {}.", issue.key));
                let mut start = start;
                start.set(written.next());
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
            Err(why) => calls.fail(why),
        }
    };
    let onsend = use_callback(move |()| {
        spawn(send());
    });
    rsx! {
        dialog {
            class: "create",
            "aria-label": "New issue",
            onmounted: move |event| platform::show_modal(&event.data()),
            oncancel: move |event| {
                event.prevent_default();
                commands.close();
            },
            Top { writing, draft }
            // Key on the id so that the next issue of "Create more" starts with empty inputs.
            for id in [writing.read().id] {
                Body { key: "{id}", writing, draft, calls, more, asking, onsend }
            }
        }
        // Beside the dialog, not in it: keys pressed in a picker must not bubble into the title.
        ChipPicker { writing, draft, asking }
    }
}

#[component]
fn Top(writing: Memo<Writing>, draft: Draft<Writing>) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let replica = workspace.replica.read();
    let above = writing.read().parent.and_then(|id| replica.issue(id));
    rsx! {
        div { class: "top",
            if let Some(above) = above {
                p { class: "target",
                    "Sub-issue of {replica.key_of(above)} {above.title} "
                    button {
                        r#type: "button",
                        class: "quiet",
                        "aria-label": "Remove parent",
                        onclick: move |_| draft.set(Writing { parent: None, ..writing() }),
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
fn Body(
    writing: Memo<Writing>,
    draft: Draft<Writing>,
    calls: Calls,
    more: Signal<bool>,
    asking: Signal<Asked>,
    onsend: EventHandler,
) -> Element {
    let commands: Commands = use_context();
    let mut more = more;
    let query = use_memo(move || {
        let writing = writing.read();
        draft_query(&writing.title, &writing.markdown)
    });
    rsx! {
        input {
            class: "title",
            "aria-label": "Title",
            placeholder: "Title",
            autofocus: true,
            autocomplete: "off",
            maxlength: 255,
            initial_value: "{writing.peek().title}",
            // `autofocus` counts only when the dialog opens, not for the next issue.
            onmounted: move |event| async move {
                _ = event.set_focus(true).await;
            },
            oninput: move |event| {
                draft.set(Writing { title: event.value(), ..writing() });
            },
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
            text: writing.read().markdown.clone(),
            save: "Create",
            calls,
            oninput: move |markdown| draft.set(Writing { markdown, ..writing() }),
            onsave: move |()| onsend.call(()),
            onleave: move |()| commands.close(),
            Chips { writing, asking }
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

fn chip_id(field: Field) -> String {
    format!("new-{}", fields::id(field))
}

/// `children` are the icons in front of the value.
#[component]
fn Chip(
    field: Field,
    name: &'static str,
    value: Option<String>,
    asking: Signal<Asked>,
    children: Element,
) -> Element {
    let mut asking = asking;
    let said = value.as_deref().unwrap_or("none");
    rsx! {
        button {
            id: chip_id(field),
            r#type: "button",
            class: "chip",
            title: field.title(),
            "aria-label": "{name}: {said}",
            "aria-haspopup": "dialog",
            onclick: move |_| {
                let corner = platform::corner(&chip_id(field));
                let (x, y) = corner.unwrap_or_else(platform::middle);
                asking.set(Some((field, x, y + 4.0)));
            },
            span { class: "label",
                {children}
                if let Some(value) = &value {
                    "{value}"
                } else {
                    span { class: "quiet", "{name}" }
                }
            }
        }
    }
}

#[component]
fn Chips(writing: Memo<Writing>, asking: Signal<Asked>) -> Element {
    let Workspace { replica, .. } = use_context();
    let replica = replica.read();
    let names = replica.names();
    let writing = writing.read();
    let Some(team) = writing.team_in(names) else {
        return rsx! {};
    };
    let Some(row) = writing.row(team) else {
        return rsx! {};
    };
    let status = names.status_of(row.status_id);
    let priority = row.priority;
    let assignee = row.assignee_id.and_then(|id| names.user_of(id));
    let labels = names.labels.iter();
    let labels: Vec<_> = labels
        .filter(|label| writing.labels.contains(&label.id))
        .collect();
    let label_names: Vec<_> = labels.iter().map(|label| label.name.as_str()).collect();
    rsx! {
        div { class: "chips line",
            Chip { field: Field::Team, name: "Team", value: format!("{} {}", team.key, team.name), asking }
            Chip {
                field: Field::Status,
                name: "Status",
                value: status.map(|status| status.name.clone()),
                asking,
                if let Some(status) = status {
                    StatusIcon { category: status.category, color: status.color.clone() }
                }
            }
            Chip {
                field: Field::Priority,
                name: "Priority",
                value: (priority != Priority::None).then(|| priority_name(priority).to_owned()),
                asking,
                PriorityIcon { priority }
            }
            Chip {
                field: Field::Assignee,
                name: "Assignee",
                value: assignee.map(|user| user.name.clone()),
                asking,
                if let Some(user) = assignee {
                    Avatar { name: user.name.clone(), username: user.username.clone() }
                }
            }
            if !names.labels.is_empty() {
                Chip {
                    field: Field::Labels,
                    name: "Labels",
                    value: (!labels.is_empty()).then(|| label_names.join(", ")),
                    asking,
                    for label in labels {
                        Dot { key: "{label.id}", color: label.color.clone() }
                    }
                }
            }
            Planned { row: row.clone(), asking }
            Chip {
                field: Field::DueDate,
                name: "Due date",
                value: row.due_date.map(date),
                asking,
            }
            Chip {
                field: Field::Estimate,
                name: "Estimate",
                value: row.estimate.map(points),
                asking,
            }
        }
    }
}

#[component]
fn Planned(row: IssueRow, asking: Signal<Asked>) -> Element {
    let Workspace { replica, .. } = use_context();
    let replica = replica.read();
    let names = replica.names();
    let project = row.project_id.and_then(|id| names.project_of(id));
    let milestone = row.milestone_id.and_then(|id| names.milestone_of(id));
    let cycle = row.cycle_id.and_then(|id| names.cycle_of(id));
    let team = names.team_of(row.team_id);
    rsx! {
        if !names.projects.is_empty() {
            Chip {
                field: Field::Project,
                name: "Project",
                value: project.map(|project| project.name.clone()),
                asking,
            }
        }
        if project.is_some_and(|project| !project.milestones.is_empty()) {
            Chip {
                field: Field::Milestone,
                name: "Milestone",
                value: milestone.map(|milestone| milestone.name.clone()),
                asking,
            }
        }
        if team.is_some_and(|team| names.cycles_of(team).next().is_some()) {
            Chip {
                field: Field::Cycle,
                name: "Cycle",
                value: cycle.map(|cycle| format!("Cycle {}", cycle.number)),
                asking,
            }
        }
    }
}

#[component]
fn ChipPicker(writing: Memo<Writing>, draft: Draft<Writing>, asking: Signal<Asked>) -> Element {
    let Workspace { replica, .. } = use_context();
    let mut asking = asking;
    let Some((field, x, y)) = asking() else {
        return rsx! {};
    };
    let rows = move |()| {
        let replica = replica.read();
        let writing = writing.read();
        let team = writing.team_in(replica.names());
        let row = team.and_then(|team| writing.row(team));
        row.into_iter().collect::<Vec<_>>()
    };
    let onpick = move |patch: IssuePatch| {
        // Keep label picker open so multiple labels can be toggled in one pass.
        if field != Field::Labels {
            asking.set(None);
        }
        let after = {
            let replica = replica.peek();
            writing.peek().clone().changed(patch, replica.names())
        };
        if let Some(after) = after {
            draft.set(after);
        }
    };
    rsx! {
        FieldPicker {
            key: "{field:?}",
            field,
            x,
            y,
            rows,
            onpick,
            onclose: move |()| asking.set(None),
        }
    }
}
