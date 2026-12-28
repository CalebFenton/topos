use std::iter;
use std::ops::Range;

use serde::de::DeserializeOwned;
use serde_json::Value;
use strum::VariantArray as _;

use super::days::Compare;
use super::{Address, Filter, MAX_LENGTH, MAX_TERMS, MAX_VALUES, Scope, Span, Term, Test};
use crate::problem::name_of;
use crate::{Category, FieldCode, FieldViolation, LinkUrl, Names, Priority, Ref, UnresolvedRef};

pub const FIELDS: &[&str] = &[
    "key",
    "team",
    "status",
    "category",
    "priority",
    "assignee",
    "creator",
    "label",
    "by",
    "read",
    "parent",
    "project",
    "milestone",
    "cycle",
    "blocked",
    "blocking",
    "link",
    "created",
    "updated",
    "completed",
    "closed",
    "due",
    "estimate",
    "trashed",
];

const FILTER: &str = "filter";

enum Token {
    Term(Word),
    Or,
    Open { negated: bool },
    Close,
}

/// A token and the bytes that spell it.
type Spelled = (Token, Range<usize>);

struct Word {
    negated: bool,
    /// `None` for bare title-search terms.
    field: Option<String>,
    values: Vec<String>,
}

impl Filter {
    pub fn parse(text: &str, scope: &Scope<'_>) -> Result<Self, Vec<FieldViolation>> {
        Self::parse_all(&[text], scope)
    }

    /// Parses and conjoins multiple filter strings, reporting all validation errors.
    pub fn parse_all(texts: &[&str], scope: &Scope<'_>) -> Result<Self, Vec<FieldViolation>> {
        let trash = |(token, _): &Spelled| matches!(token, Token::Term(word) if word.field.as_deref() == Some("trashed"));
        let mut says = false;
        let (mut terms, mut errors) = (Vec::new(), Vec::new());
        for text in texts {
            let tokens = match tokens(text) {
                Ok(tokens) => tokens,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            says |= tokens.iter().any(trash);
            let mut any = alternatives(&mut tokens.into_iter(), scope, &mut errors);
            if any.len() == 1 {
                terms.append(&mut any[0].terms);
            } else {
                terms.push(Term {
                    negated: false,
                    test: Test::Any(any),
                });
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let mut filter = Self { terms };
        if !says {
            filter.terms.push(Term {
                negated: false,
                test: Test::Trashed(vec![false]),
            });
        }
        Ok(filter)
    }

    /// The terms at the top of `text`, each with the bytes of `text` that spell it. A filter with
    /// an `or` at the top is one term. The term about the trash that `parse` adds has no bytes, and
    /// is not here.
    pub fn parse_terms(
        text: &str,
        scope: &Scope<'_>,
    ) -> Result<Vec<(Term, Range<usize>)>, Vec<FieldViolation>> {
        let filter = Self::parse(text, scope)?;
        let tokens = tokens(text).map_err(|error| vec![error])?;
        Ok(filter.terms.into_iter().zip(top(&tokens)).collect())
    }

    /// Extracts issue references from `key:` and `parent:` terms for pre-fetching before `parse`.
    pub fn issues_named(text: &str) -> Vec<Ref> {
        tokens(text)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(token, _)| match token {
                Token::Term(word) => Some(word),
                Token::Or | Token::Open { .. } | Token::Close => None,
            })
            .filter(|word| matches!(word.field.as_deref(), Some("key" | "parent")))
            .flat_map(|word| word.values)
            .map(Ref::from)
            .collect()
    }
}

/// Where the terms and groups at the top begin and end.
fn top(tokens: &[Spelled]) -> Vec<Range<usize>> {
    let (mut found, mut depth, mut has_or) = (Vec::<Range<usize>>::new(), 0_usize, false);
    for (token, at) in tokens {
        match token {
            Token::Close => {
                depth -= 1;
                if depth == 0
                    && let Some(group) = found.last_mut()
                {
                    group.end = at.end;
                }
            }
            Token::Or => has_or |= depth == 0,
            Token::Term(_) | Token::Open { .. } => {
                if depth == 0 {
                    found.push(at.clone());
                }
                depth += usize::from(matches!(token, Token::Open { .. }));
            }
        }
    }
    match (&found[..], has_or) {
        ([first, .., last], true) => iter::once(first.start..last.end).collect(),
        _ => found,
    }
}

fn alternatives(
    tokens: &mut std::vec::IntoIter<Spelled>,
    scope: &Scope<'_>,
    errors: &mut Vec<FieldViolation>,
) -> Vec<Filter> {
    let mut done = Vec::new();
    let mut terms = Vec::new();
    while let Some((token, _)) = tokens.next() {
        let (negated, test) = match token {
            Token::Close => break,
            Token::Or => {
                done.push(Filter {
                    terms: std::mem::take(&mut terms),
                });
                continue;
            }
            Token::Open { negated } => (negated, Test::Any(alternatives(tokens, scope, errors))),
            Token::Term(word) => match meaning(&word, scope) {
                Ok(test) => (word.negated, test),
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            },
        };
        terms.push(Term { negated, test });
    }
    done.push(Filter { terms });
    done
}

fn meaning(word: &Word, scope: &Scope<'_>) -> Result<Test, FieldViolation> {
    let Some(field) = &word.field else {
        return Ok(Test::Title(word.values[0].to_lowercase()));
    };
    let names = scope.names;
    let issue = |value: &str| {
        let handle = Ref::from(value);
        known((scope.issue)(&handle).ok_or_else(|| UnresolvedRef::issue(&handle)))
    };
    let user = |value: &str| known(names.user(&value.into()).map(|user| user.id));
    let team = |value: &str| known(names.team(&value.into()).map(|team| team.id));
    let label = |value: &str| known(names.label(&value.into()).map(|label| label.id));
    let instants = |value: &str| {
        let (compare, rest) = Compare::split(value);
        let span = scope.clock.instants(compare, rest);
        span.ok_or_else(|| bad_day(field, value))
    };
    let days = |value: &str| {
        let (compare, rest) = Compare::split(value);
        let span = scope.clock.days(compare, rest);
        span.ok_or_else(|| bad_day(field, value))
    };
    Ok(match field.as_str() {
        "key" => Test::Key(each(word, issue)?),
        "team" => Test::Team(each(word, team)?),
        "status" => Test::Status(each(word, |v| known(names.statuses(&v.into())))?.concat()),
        "category" => Test::Category(each(word, |v| choice(field, v, Category::VARIANTS))?),
        "priority" => Test::Priority(each(word, |v| choice(field, v, Priority::VARIANTS))?),
        "assignee" => Test::Assignee(each(word, |v| or_none(v, user))?),
        "creator" => Test::Creator(each(word, user)?),
        "label" => Test::Label(each(word, |v| or_none(v, label))?),
        "by" => Test::ByAgent(each(word, |v| either(field, v, ["agent", "person"]))?),
        "read" => Test::Read(each(word, |v| either(field, v, ["yes", "no"]))?),
        "parent" => Test::Parent(each(word, |v| or_none(v, issue))?),
        "project" | "milestone" | "cycle" => planned(field, word, names)?,
        "blocked" => Test::Blocked(each(word, |v| either(field, v, ["yes", "no"]))?),
        "blocking" => Test::Blocking(each(word, |v| either(field, v, ["yes", "no"]))?),
        "link" => Test::Link(each(word, |v| or_none(v, address))?),
        "created" => Test::Created(each(word, instants)?),
        "updated" => Test::Updated(each(word, instants)?),
        "completed" => Test::Completed(each(word, instants)?),
        "closed" => Test::Closed(each(word, instants)?),
        "due" => Test::Due(each(word, |v| or_none(v, days))?),
        "estimate" => Test::Estimate(each(word, |v| or_none(v, size))?),
        "trashed" => Test::Trashed(each(word, |v| either(field, v, ["yes", "no"]))?),
        _ => {
            return Err(FieldViolation {
                allowed: FIELDS.iter().map(ToString::to_string).collect(),
                ..FieldViolation::new(
                    FILTER,
                    FieldCode::UnknownField,
                    format!("No filter field \"{field}\". Put a word with a colon in quotes."),
                )
            });
        }
    })
}

fn planned(field: &str, word: &Word, names: &Names) -> Result<Test, FieldViolation> {
    fn any<T>(found: Vec<Option<Vec<T>>>) -> Vec<Option<T>> {
        let each = |ids: Option<Vec<T>>| match ids {
            Some(ids) => ids.into_iter().map(Some).collect(),
            None => vec![None],
        };
        found.into_iter().flat_map(each).collect()
    }
    Ok(match field {
        "project" => Test::Project(each(word, |v| {
            or_none(v, |v| {
                known(names.project(&v.into()).map(|project| project.id))
            })
        })?),
        "milestone" => Test::Milestone(any(each(word, |v| {
            or_none(v, |v| known(names.milestones(&v.into())))
        })?)),
        _ => Test::Cycle(any(each(word, |v| {
            or_none(v, |v| known(names.cycles(&v.into())))
        })?)),
    })
}

fn known<T>(found: Result<T, UnresolvedRef>) -> Result<T, FieldViolation> {
    found.map_err(|unresolved| unresolved.in_field(FILTER))
}

fn each<T>(
    word: &Word,
    read: impl Fn(&str) -> Result<T, FieldViolation>,
) -> Result<Vec<T>, FieldViolation> {
    word.values.iter().map(|value| read(value)).collect()
}

fn or_none<T>(
    value: &str,
    read: impl Fn(&str) -> Result<T, FieldViolation>,
) -> Result<Option<T>, FieldViolation> {
    if value.eq_ignore_ascii_case("none") {
        Ok(None)
    } else {
        read(value).map(Some)
    }
}

fn choice<T: DeserializeOwned + serde::Serialize + Copy>(
    field: &str,
    value: &str,
    all: &[T],
) -> Result<T, FieldViolation> {
    serde_json::from_value(Value::String(value.to_lowercase())).map_err(|_| FieldViolation {
        allowed: all.iter().map(name_of).collect(),
        ..invalid(format!("\"{value}\" is not a {field}."))
    })
}

/// Matches `value` against `words`; returns `true` for `words[0]` and `false` for `words[1]`.
fn either(field: &str, value: &str, words: [&str; 2]) -> Result<bool, FieldViolation> {
    let found = words.iter().position(|word| *word == value.to_lowercase());
    found.map(|place| place == 0).ok_or_else(|| FieldViolation {
        allowed: words.map(str::to_owned).to_vec(),
        ..invalid(format!(
            "{field}: \"{value}\" is not {}.",
            words.join(" or ")
        ))
    })
}

fn size(value: &str) -> Result<Span<i32>, FieldViolation> {
    let (compare, rest) = Compare::split(value);
    let size: Option<i32> = rest.parse().ok();
    size.and_then(|size| Some(compare.span(size, size.checked_add(1)?)))
        .ok_or_else(|| invalid(format!("estimate: \"{value}\" is not a whole number.")))
}

fn address(value: &str) -> Result<Address, FieldViolation> {
    let bad = |why: &str| invalid(format!("link: \"{value}\" cannot be found. {why}"));
    if value.contains("://") {
        let url = LinkUrl::try_from(value.to_owned());
        return url.map(Address::Url).map_err(|why| bad(&why));
    }
    // Parse as a synthetic URL so host normalization matches stored LinkUrl values.
    let bare = !value.contains(['/', '\\', '?', '#', '@', ':']);
    let url = LinkUrl::try_from(format!("https://{value}/")).ok();
    let site = url.filter(|_| bare).map(|url| url.site().to_owned());
    site.map(Address::Site)
        .ok_or_else(|| bad("Write a site such as github.com, or a whole URL with https://."))
}

fn bad_day(field: &str, value: &str) -> FieldViolation {
    invalid(format!(
        "{field}: \"{value}\" is not a day. Write 2026-12-08, today, -7d, or a time in quotes such as \"2026-12-08T15:04:05Z\"."
    ))
}

fn invalid(message: String) -> FieldViolation {
    FieldViolation::new(FILTER, FieldCode::InvalidValue, message)
}

fn tokens(text: &str) -> Result<Vec<Spelled>, FieldViolation> {
    if text.chars().count() > MAX_LENGTH {
        return Err(FieldViolation::new(
            FILTER,
            FieldCode::TooLong,
            format!("The filter is longer than {MAX_LENGTH} characters."),
        ));
    }
    let mut tokens: Vec<Spelled> = Vec::new();
    let (mut terms, mut depth) = (0, 0_usize);
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let complete = matches!(tokens.last(), Some((Token::Term(_) | Token::Close, _)));
        let start = text.len() - rest.len();
        let ends = |c: char| c.is_whitespace() || c == '(' || c == ')';
        let bare = rest.split(ends).next().unwrap_or_default();
        if let Some(after) = rest.strip_prefix(')') {
            if depth == 0 {
                return Err(invalid(
                    "A `)` has no `(`. Put text with a bracket in quotes.".to_owned(),
                ));
            }
            if !complete {
                return Err(unfinished());
            }
            depth -= 1;
            rest = after;
            tokens.push((Token::Close, start..text.len() - rest.len()));
        } else if let Some(after) = rest.strip_prefix('-').unwrap_or(rest).strip_prefix('(') {
            let negated = rest.starts_with('-');
            depth += 1;
            terms += 1;
            rest = after;
            tokens.push((Token::Open { negated }, start..text.len() - rest.len()));
        } else if bare.eq_ignore_ascii_case("or") {
            if !complete {
                return Err(unfinished());
            }
            rest = &rest[bare.len()..];
            tokens.push((Token::Or, start..text.len() - rest.len()));
        } else if bare.eq_ignore_ascii_case("and") {
            rest = &rest[bare.len()..];
        } else {
            let (word, after) = word(rest)?;
            terms += 1;
            if word.values.len() > MAX_VALUES {
                return Err(too_large());
            }
            // `word` also takes the space behind it.
            let end = text[..text.len() - after.len()].trim_end().len();
            tokens.push((Token::Term(word), start..end));
            rest = after;
        }
        if terms > MAX_TERMS {
            return Err(too_large());
        }
        rest = rest.trim_start();
    }
    if depth > 0 {
        return Err(invalid("A `(` has no `)`.".to_owned()));
    }
    if matches!(tokens.last(), Some((Token::Or, _))) {
        return Err(unfinished());
    }
    Ok(tokens)
}

fn unfinished() -> FieldViolation {
    invalid("A group and each side of `or` need a term. Put the word \"or\" in quotes.".to_owned())
}

fn too_large() -> FieldViolation {
    invalid(format!(
        "A filter has at most {MAX_TERMS} terms and groups, and a term at most {MAX_VALUES} values."
    ))
}

fn word(text: &str) -> Result<(Word, &str), FieldViolation> {
    let (negated, body) = match text.strip_prefix('-') {
        Some(body) => (true, body),
        None => (false, text),
    };
    let name_end = body
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(body.len());
    let (field, mut rest) = match body[name_end..].strip_prefix(':') {
        Some(rest) if name_end > 0 => (Some(body[..name_end].to_lowercase()), rest),
        _ => (None, body),
    };
    let mut values = vec![String::new()];
    let mut quoted = false;
    while let Some(c) = rest.chars().next() {
        if c == ')' && !quoted {
            break;
        }
        rest = &rest[c.len_utf8()..];
        let value = values.last_mut().expect("it starts with one value");
        match c {
            '\\' if quoted && rest.starts_with('"') => {
                value.push('"');
                rest = &rest[1..];
            }
            '"' => quoted = !quoted,
            ',' if !quoted && field.is_some() => values.push(String::new()),
            c if c.is_whitespace() && !quoted => break,
            c => value.push(c),
        }
    }
    let term = text[..text.len() - rest.len()].trim_end();
    if quoted {
        return Err(invalid(format!("The quote in `{term}` has no end.")));
    }
    if values.iter().any(String::is_empty) {
        return Err(invalid(format!("`{term}` has an empty value.")));
    }
    let word = Word {
        negated,
        field,
        values,
    };
    Ok((word, rest))
}
