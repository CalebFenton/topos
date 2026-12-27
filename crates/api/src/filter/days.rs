use jiff::civil::Date;
use jiff::{Timestamp, ToSpan as _};

/// Half-open interval `[from, until)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span<T> {
    pub from: Option<T>,
    pub until: Option<T>,
}

impl<T: PartialOrd + Copy> Span<T> {
    pub fn contains(&self, value: T) -> bool {
        self.from.is_none_or(|from| from <= value) && self.until.is_none_or(|until| value < until)
    }
}

/// Caller's calendar day and midnight resolver, supplied by the host time zone source.
#[derive(Clone, Copy)]
pub struct Clock<'a> {
    pub today: Date,
    pub day_start: &'a dyn Fn(Date) -> Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Compare {
    Equal,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl Compare {
    pub fn split(text: &str) -> (Self, &str) {
        let signs = [
            (">=", Self::GreaterOrEqual),
            ("<=", Self::LessOrEqual),
            (">", Self::Greater),
            ("<", Self::Less),
        ];
        signs
            .into_iter()
            .find_map(|(sign, compare)| Some((compare, text.strip_prefix(sign)?)))
            .unwrap_or((Self::Equal, text))
    }

    /// Maps a comparison against a `[start, end)` quantum (such as a day) to a half-open span.
    pub fn span<T>(self, start: T, end: T) -> Span<T> {
        let (from, until) = match self {
            Self::Equal => (Some(start), Some(end)),
            Self::Greater => (Some(end), None),
            Self::GreaterOrEqual => (Some(start), None),
            Self::Less => (None, Some(start)),
            Self::LessOrEqual => (None, Some(end)),
        };
        Span { from, until }
    }
}

impl Clock<'_> {
    pub(super) fn instants(&self, compare: Compare, text: &str) -> Option<Span<Timestamp>> {
        if let Some(day) = self.day(text) {
            let next = day.tomorrow().ok()?;
            return Some(compare.span((self.day_start)(day), (self.day_start)(next)));
        }
        // PostgreSQL timestamps have microsecond precision.
        let start = Timestamp::from_microsecond(text.parse::<Timestamp>().ok()?.as_microsecond());
        let start = start.ok()?;
        Some(compare.span(start, start.checked_add(1.microsecond()).ok()?))
    }

    pub(super) fn days(&self, compare: Compare, text: &str) -> Option<Span<Date>> {
        let day = self.day(text)?;
        Some(compare.span(day, day.tomorrow().ok()?))
    }

    fn day(&self, text: &str) -> Option<Date> {
        if text.eq_ignore_ascii_case("today") {
            return Some(self.today);
        }
        if let Some(offset) = text.strip_suffix(['d', 'D'])
            && offset.starts_with(['+', '-'])
        {
            let days: i32 = offset.parse().ok()?;
            return self
                .today
                .checked_add(jiff::Span::new().try_days(days).ok()?)
                .ok();
        }
        // Require `YYYY-MM-DD`; longer strings are RFC 3339 timestamps.
        (text.len() == 10).then(|| text.parse().ok()).flatten()
    }
}
