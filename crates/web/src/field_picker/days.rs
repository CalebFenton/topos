//! The days that a picker offers, and those that a person can type.

use jiff::ToSpan as _;
use jiff::civil::Date;

use super::Choices;
use crate::chooser::Choice;
use crate::format::date;
use crate::platform;

/// `now` has the day of each object that the choice changes, `clear` names the choice of no day,
/// and `set` makes the change out of a day.
pub fn day_choices<T: Clone + PartialEq + 'static>(
    now: &[Option<Date>],
    clear: &str,
    set: fn(Option<Date>) -> T,
) -> Choices<T> {
    let today = platform::today();
    let is_now = |day: Date| now.iter().all(|other| *other == Some(day));
    let choice = move |day: Date, name: &str, is_now| {
        let weekday = day.strftime("%a %-d %b").to_string();
        Choice::plain(set(Some(day)), name, weekday, is_now)
    };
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
        choice(day, name, is_now(day))
    });
    let mut list = Vec::from(quick);
    if let Some(day) = now.first().copied().flatten().filter(|day| is_now(*day))
        && list.iter().all(|choice| !choice.now)
    {
        list.insert(0, choice(day, &date(day), true));
    }
    if now.iter().any(Option::is_some) {
        list.push(Choice::plain(set(None), clear, "", false));
    }
    let typed = move |words: &str| {
        let day = typed_day(words, today)?;
        Some(choice(day, &date(day), false))
    };
    Choices {
        day: Some(set),
        ..Choices::from(list).or_typed(typed)
    }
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
