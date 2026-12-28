use std::iter;

use topos_api::{
    Cycle, CycleState, IssuePatch, IssueRow, Milestone, MilestoneId, Names, Project, ProjectId, Ref,
};

use super::teams;
use crate::chooser::Choice;
use crate::field_picker::Choices;
use crate::format::date;

pub fn projects(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let patch = |project: Option<ProjectId>| IssuePatch {
        project: Some(project.map(|id| id.to_string().into())).into(),
        ..IssuePatch::default()
    };
    let is_now = |project| issues.iter().all(|issue| issue.project_id == project);
    let goes_on = |project: &&Project| project.goes_on() || is_now(Some(project.id));
    let projects = names.projects.iter().filter(goes_on).map(|project| {
        let id = Some(project.id);
        Choice::plain(
            patch(id),
            &project.name,
            project.teams.join(", "),
            is_now(id),
        )
    });
    let none = Choice::plain(patch(None), "No project", "", is_now(None));
    iter::once(none).chain(projects).collect()
}

pub fn milestones(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let patch = |milestone: Option<MilestoneId>| IssuePatch {
        milestone: Some(milestone.map(|id| id.to_string().into())).into(),
        ..IssuePatch::default()
    };
    let project = issues.first().and_then(|issue| issue.project_id);
    let one = issues.iter().all(|issue| issue.project_id == project);
    let Some(project) = project.filter(|_| one).and_then(|id| names.project_of(id)) else {
        return Vec::new();
    };
    let is_now = |milestone| issues.iter().all(|issue| issue.milestone_id == milestone);
    let milestones = project.milestones.iter().map(|milestone: &Milestone| {
        let detail = milestone.target_date.map_or_default(date);
        let id = Some(milestone.id);
        Choice::plain(patch(id), &milestone.name, detail, is_now(id))
    });
    let none = Choice::plain(patch(None), "No milestone", "", is_now(None));
    iter::once(none).chain(milestones).collect()
}

pub fn cycles(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let patch = |cycle: Option<Ref>| IssuePatch {
        cycle: Some(cycle).into(),
        ..IssuePatch::default()
    };
    let is_now = |cycle| issues.iter().all(|issue| issue.cycle_id == cycle);
    let teams = teams(names, issues);
    let found: Vec<_> = if let [team] = teams[..] {
        let one = |cycle: &Cycle| {
            let days = format!("{} – {}", date(cycle.starts_on), date(cycle.ends_on));
            let detail = match cycle.state {
                CycleState::Active => format!("{days}, active"),
                CycleState::Completed => format!("{days}, completed"),
                CycleState::Upcoming => days,
            };
            let name = format!("Cycle {}", cycle.number);
            let id = cycle.id.to_string().into();
            Choice::plain(patch(Some(id)), &name, detail, is_now(Some(cycle.id)))
        };
        let open = |cycle: &&Cycle| cycle.state != CycleState::Completed || is_now(Some(cycle.id));
        names.cycles_of(team).filter(open).map(one).collect()
    } else {
        let words = [("active", "This cycle"), ("next", "Next cycle")];
        let words = words.map(|(word, name)| (Ref::from(word), name));
        let every = |(word, _): &(Ref, &str)| {
            let mut teams = teams.iter();
            teams.all(|team| names.cycle(team, word).is_ok())
        };
        let shared = words.into_iter().filter(every);
        shared
            .map(|(word, name)| Choice::plain(patch(Some(word)), name, "", false))
            .collect()
    };
    if found.is_empty() {
        return found;
    }
    let none = Choice::plain(patch(None), "No cycle", "", is_now(None));
    iter::once(none).chain(found).collect()
}

const SIZES: [i32; 7] = [1, 2, 3, 5, 8, 13, 21];

pub fn points(size: i32) -> String {
    match size {
        1 => "1 pt".to_owned(),
        size => format!("{size} pts"),
    }
}

fn estimate(size: Option<i32>) -> IssuePatch {
    IssuePatch {
        estimate: Some(size).into(),
        ..IssuePatch::default()
    }
}

pub fn estimates(issues: &[IssueRow]) -> Choices<IssuePatch> {
    let is_now = |size| issues.iter().all(|issue| issue.estimate == size);
    let mut sizes = SIZES.to_vec();
    sizes.extend(issues.iter().filter_map(|issue| issue.estimate));
    sizes.sort_unstable();
    sizes.dedup();
    let sizes = sizes.into_iter().map(|size| {
        let (patch, now) = (estimate(Some(size)), is_now(Some(size)));
        Choice::plain(patch, points(size), "", now)
    });
    let none = Choice::plain(estimate(None), "No estimate", "", is_now(None));
    Choices::from(iter::once(none).chain(sizes).collect::<Vec<_>>()).or_typed(typed_estimate)
}

fn typed_estimate(words: &str) -> Option<Choice<IssuePatch>> {
    let size = words.trim().parse::<i32>().ok();
    let size = size.filter(|size| (0..=1000).contains(size))?;
    Some(Choice::plain(estimate(Some(size)), points(size), "", false))
}
