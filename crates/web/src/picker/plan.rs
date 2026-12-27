use std::iter;

use jiff::ToSpan as _;
use jiff::civil::Date;
use topos_api::{
    Cycle, CycleState, IssuePatch, IssueRow, Milestone, MilestoneId, Names, Project, ProjectId, Ref,
};

use super::{plain, teams, typed_first};
use crate::chooser::Choice;
use crate::written::date;

pub fn projects(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let patch = |project: Option<ProjectId>| IssuePatch {
        project: Some(project.map(|id| id.to_string().into())).into(),
        ..IssuePatch::default()
    };
    let is_now = |project| issues.iter().all(|issue| issue.project_id == project);
    let goes_on = |project: &&Project| project.goes_on() || is_now(Some(project.id));
    let projects = names.projects.iter().filter(goes_on).map(|project| {
        let id = Some(project.id);
        plain(
            patch(id),
            &project.name,
            project.teams.join(", "),
            is_now(id),
        )
    });
    let none = plain(patch(None), "No project", String::new(), is_now(None));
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
        plain(patch(id), &milestone.name, detail, is_now(id))
    });
    let none = plain(patch(None), "No milestone", String::new(), is_now(None));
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
            plain(patch(Some(id)), &name, detail, is_now(Some(cycle.id)))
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
            .map(|(word, name)| plain(patch(Some(word)), name, String::new(), false))
            .collect()
    };
    if found.is_empty() {
        return found;
    }
    let none = plain(patch(None), "No cycle", String::new(), is_now(None));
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

pub fn estimates(issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let is_now = |size| issues.iter().all(|issue| issue.estimate == size);
    let mut sizes = SIZES.to_vec();
    sizes.extend(issues.iter().filter_map(|issue| issue.estimate));
    sizes.sort_unstable();
    sizes.dedup();
    let sizes = sizes.into_iter().map(|size| {
        let (patch, now) = (estimate(Some(size)), is_now(Some(size)));
        plain(patch, &points(size), String::new(), now)
    });
    let none = plain(estimate(None), "No estimate", String::new(), is_now(None));
    iter::once(none).chain(sizes).collect()
}

pub fn typed_estimate(words: &str) -> Option<Choice<IssuePatch>> {
    let size = words.trim().parse::<i32>().ok();
    let size = size.filter(|size| (0..=1000).contains(size))?;
    Some(plain(
        estimate(Some(size)),
        &points(size),
        String::new(),
        false,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    Set(Option<Date>),
    /// Opens the browser's own date input.
    Browse,
}

fn weekday(day: Date) -> String {
    day.strftime("%a %-d %b").to_string()
}

/// `now` has the day of each object that the choice changes; `clear` names the choice of no day.
pub fn days(now: &[Option<Date>], clear: &str, today: Date) -> Vec<Choice<Day>> {
    let is_now = |day: Date| now.iter().all(|other| *other == Some(day));
    let quick = [
        ("Today", 0.days()),
        ("Tomorrow", 1.day()),
        ("In 3 days", 3.days()),
        ("Next week", 1.week()),
        ("In 2 weeks", 2.weeks()),
        ("Next month", 1.month()),
    ];
    let quick = quick.map(|(name, after)| {
        let day = today.saturating_add(after);
        plain(Day::Set(Some(day)), name, weekday(day), is_now(day))
    });
    let mut choices = Vec::from(quick);
    if let Some(day) = now.first().copied().flatten().filter(|day| is_now(*day))
        && choices.iter().all(|choice| !choice.now)
    {
        let present = plain(Day::Set(Some(day)), &date(day), weekday(day), true);
        choices.insert(0, present);
    }
    choices.push(plain(Day::Browse, "Pick a date…", String::new(), false));
    if now.iter().any(Option::is_some) {
        choices.push(plain(Day::Set(None), clear, String::new(), false));
    }
    choices
}

pub fn find_day(choices: &[Choice<Day>], words: &str, today: Date) -> Vec<Choice<Day>> {
    let typed = typed_day(words, today);
    let typed = typed.map(|day| plain(Day::Set(Some(day)), &date(day), weekday(day), false));
    typed_first(typed, choices, words)
}

/// Reads `2027-01-31`, `+3d`, `in 2 weeks`, `fri`, `31 Jan`, and `Jan 31 2027`.
fn typed_day(words: &str, today: Date) -> Option<Date> {
    let words = words.trim().to_lowercase();
    let whole = words.parse::<Date>().ok();
    whole
        .filter(|day| day.year() >= 1000)
        .or_else(|| later(&words, today))
        .or_else(|| next_weekday(&words, today))
        .or_else(|| in_a_month(&words, today))
}

fn later(words: &str, today: Date) -> Option<Date> {
    let words = words
        .strip_prefix('+')
        .or_else(|| words.strip_prefix("in "))
        .unwrap_or(words);
    let end = words.find(|c: char| !c.is_ascii_digit())?;
    let (count, unit) = words.split_at(end);
    // `i16` stays inside the range of a `Span`, which panics beyond it.
    let count = count.parse::<i16>().ok()?;
    let after = match unit.trim() {
        "d" | "day" | "days" => count.days(),
        "w" | "week" | "weeks" => count.weeks(),
        "m" | "month" | "months" => count.months(),
        _ => return None,
    };
    today.checked_add(after).ok()
}

/// The first such weekday after today.
fn next_weekday(words: &str, today: Date) -> Option<Date> {
    if words.len() < 3 {
        return None;
    }
    let mut week = (1..=7_i64).map(|after| today.saturating_add(after.days()));
    week.find(|day| {
        let name = day.strftime("%A").to_string().to_lowercase();
        name.starts_with(words)
    })
}

/// Without a year, the first such day from today on.
fn in_a_month(words: &str, today: Date) -> Option<Date> {
    let read = |text: &str| {
        let mut formats = ["%d %b %Y", "%b %d %Y"].into_iter();
        formats.find_map(|format| Date::strptime(format, text).ok())
    };
    let of = |year: i16| read(&format!("{words} {year}"));
    let coming = || of(today.year()).filter(|day| *day >= today);
    read(words)
        .filter(|day| day.year() >= 1000)
        .or_else(coming)
        .or_else(|| of(today.year() + 1))
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn a_typed_day_is_read_and_never_lies_in_the_past_without_a_year() {
        // A Friday.
        let today = date(2026, 12, 25);
        let cases = [
            ("2027-01-31", Some(date(2027, 1, 31))),
            ("+3d", Some(date(2026, 12, 28))),
            ("+2w", Some(date(2027, 1, 8))),
            ("in 2 weeks", Some(date(2027, 1, 8))),
            ("in 1 month", Some(date(2027, 1, 25))),
            ("mon", Some(date(2026, 12, 28))),
            ("Friday", Some(date(2027, 1, 1))),
            ("31 Dec", Some(date(2026, 12, 31))),
            ("dec 24", Some(date(2027, 12, 24))),
            ("31 dec 2030", Some(date(2030, 12, 31))),
            ("", None),
            ("3", None),
            ("fr", None),
            ("0099-01-01", None),
            ("30 feb", None),
            ("+99999d", None),
            ("month", None),
        ];
        for (words, expected) in cases {
            assert_eq!(typed_day(words, today), expected, "{words}");
        }
    }
}
