//! Multi-token, alias, and typo-tolerant command and choice scoring.

use std::cmp::Reverse;

/// Words that a query can hold and a match can lack.
const FILLER: &[&str] = &[
    "a", "an", "the", "to", "of", "this", "my", "it", "in", "on", "for",
];

const EXACT: i32 = 100;
const PREFIX: i32 = 80;
const INITIALS: i32 = 60;
const LETTERS: i32 = 40;
const TYPO: i32 = 30;

/// The shortest word in which one typo still leaves the word recognizable.
const TYPO_FROM: usize = 4;

pub struct Query {
    /// Each must match a word of one phrase.
    needed: Vec<String>,
    /// Raises a phrase that has it, and rejects none.
    filler: Vec<String>,
}

impl Query {
    pub fn new(text: &str) -> Self {
        let mut all = words(text);
        if all.is_empty() && !text.trim().is_empty() {
            // Signs alone match nothing, and only a blank query matches everything.
            all.push(text.trim().to_owned());
        }
        let is_filler = |word: &String| FILLER.contains(&word.as_str());
        if all.iter().all(is_filler) {
            return Self {
                needed: all,
                filler: Vec::new(),
            };
        }
        let (filler, needed) = all.into_iter().partition(is_filler);
        Self { needed, filler }
    }

    pub const fn is_blank(&self) -> bool {
        self.needed.is_empty()
    }

    /// The score of the best phrase, or `None` when no phrase has every needed
    /// word. The first phrase is the title and the others are its aliases.
    pub fn score<'a>(&self, phrases: impl IntoIterator<Item = &'a str>) -> Option<i32> {
        if self.is_blank() {
            return Some(0);
        }
        let phrases = phrases.into_iter().enumerate();
        let scores = phrases.filter_map(|(place, phrase)| {
            let title = if place == 0 { 10 } else { 0 };
            Some(self.score_phrase(phrase)? + title)
        });
        scores.max()
    }

    /// True when a needed word starts a word of `name`, or is its initials.
    pub fn names(&self, name: &str) -> bool {
        let words = words(name);
        let initials = initials(&words);
        let mut needed = self.needed.iter();
        needed.any(|typed| {
            let starts = words.iter().any(|word| word.starts_with(typed));
            starts || is_initials(typed, &initials)
        })
    }

    fn score_phrase(&self, phrase: &str) -> Option<i32> {
        let words = words(phrase);
        let initials = initials(&words);
        let mut total = 0;
        let mut places = Vec::with_capacity(self.needed.len());
        for typed in &self.needed {
            let of_words = words.iter().enumerate();
            let of_words = of_words
                .filter_map(|(place, word)| Some((score_word(typed, word)?, Reverse(place))));
            let of_initials = is_initials(typed, &initials).then_some((INITIALS, Reverse(0)));
            let (score, Reverse(place)) = of_words.chain(of_initials).max()?;
            total += score;
            places.push(place);
        }
        if places.is_sorted_by(|a, b| a < b) {
            total += 15;
        }
        if places.first() == Some(&0) {
            total += 10;
        }
        let filler = self.filler.iter().filter(|word| words.contains(word));
        total += 20 * count(filler.count());
        Some(total - count(phrase.chars().count() / 8))
    }
}

/// The items with a score, best first; equal scores keep their order.
pub fn ranked<'a, T>(
    items: impl IntoIterator<Item = &'a T>,
    score: impl Fn(&T) -> Option<i32>,
) -> Vec<&'a T> {
    let scored = items.into_iter();
    let mut scored: Vec<_> = scored
        .filter_map(|item| Some((score(item)?, item)))
        .collect();
    scored.sort_by_key(|(score, _)| Reverse(*score));
    scored.into_iter().map(|(_, item)| item).collect()
}

fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase();
    let words = text.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|word| !word.is_empty());
    words.map(str::to_owned).collect()
}

fn count(number: usize) -> i32 {
    i32::try_from(number).unwrap_or(i32::MAX)
}

fn score_word(typed: &str, word: &str) -> Option<i32> {
    if typed == word {
        return Some(EXACT);
    }
    if let Some(missing) = word.strip_prefix(typed) {
        return Some((PREFIX - 2 * count(missing.chars().count())).max(LETTERS + 1));
    }
    // One letter is inside nearly every word.
    typed.chars().nth(1)?;
    if word.contains(typed) {
        return Some(LETTERS);
    }
    let letters = gaps(typed, word).map(|gaps| LETTERS - 3 * gaps);
    let typo = is_typo(typed, word).then_some(TYPO);
    letters.max(typo).filter(|score| *score > 0)
}

fn initials(words: &[String]) -> String {
    let first = words.iter().filter_map(|word| word.chars().next());
    first.collect()
}

fn is_initials(typed: &str, initials: &str) -> bool {
    typed.chars().nth(1).is_some() && initials.starts_with(typed)
}

/// Letters skipped when `typed` is read out of `word` from its first letter on.
fn gaps(typed: &str, word: &str) -> Option<i32> {
    let mut rest = word.chars();
    let mut gaps = 0;
    for (place, letter) in typed.chars().enumerate() {
        let skipped = rest.position(|c| c == letter)?;
        if place == 0 && skipped > 0 {
            return None;
        }
        gaps += count(skipped);
    }
    Some(gaps)
}

/// True when one letter is wrong, missing or extra, or two neighbors are swapped.
fn is_typo(typed: &str, word: &str) -> bool {
    let typed: Vec<char> = typed.chars().collect();
    let word: Vec<char> = word.chars().collect();
    if typed.len() < TYPO_FROM {
        return false;
    }
    let same = typed.iter().zip(&word).take_while(|(a, b)| a == b).count();
    match (&typed[same..], &word[same..]) {
        ([_, a @ ..], [_, b @ ..]) if a == b => true,
        ([_, a @ ..], b) if a == b => true,
        (a, [_, b @ ..]) if a == b => true,
        ([a, b, rest @ ..], [c, d, end @ ..]) => a == d && b == c && rest == end,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{BINDINGS, Binding};

    fn commands(words: &str) -> Vec<&'static str> {
        let query = Query::new(words);
        let bindings = BINDINGS.iter().filter(|binding| !binding.repeats);
        let found = ranked(bindings, |binding: &Binding| query.score(binding.phrases()));
        found.into_iter().map(|binding| binding.title).collect()
    }

    fn best<'a>(names: &[&'a str], words: &str) -> Vec<&'a str> {
        let query = Query::new(words);
        let found = ranked(names, |name| query.score([*name]));
        found.into_iter().copied().collect()
    }

    #[test]
    fn a_command_is_found_by_the_words_that_people_type() {
        for (words, title) in [
            ("create an issue", "Create issue"),
            ("create issue", "Create issue"),
            ("new issue", "Create issue"),
            ("issue new", "Create issue"),
            ("new isseu", "Create issue"),
            ("report bug", "Create issue"),
            ("subtask", "Create sub-issue"),
            ("copy link", "Copy issue link"),
            ("copy url", "Copy issue link"),
            ("copy id", "Copy issue ID"),
            ("git branch", "Copy git branch"),
            ("assign me", "Assign to me"),
            ("undo", "Undo"),
            ("delete", "Move to trash"),
            ("dleete", "Move to trash"),
            ("shortcuts", "Keyboard shortcuts"),
            ("help", "Keyboard shortcuts"),
            ("kanban", "Switch to board"),
            ("star", "Add to favorites"),
            ("unsubscribe", "Subscribe"),
            ("go inbox", "Go to Inbox"),
            ("set the parent", "Set parent issue"),
            ("log out", "Sign out"),
        ] {
            assert_eq!(commands(words).first(), Some(&title), "{words}");
        }
        assert_eq!(commands("zeppelin").first(), None);
        assert_eq!(commands("create zeppelin").first(), None);
    }

    #[test]
    fn a_value_is_found_by_its_start_its_initials_and_its_letters() {
        let names = ["Backlog", "Todo", "In Progress", "In Review", "Paused"];
        for words in ["ip", "prog", "in p", "progress in", "prgrs", "rpogress"] {
            assert_eq!(best(&names, words).first(), Some(&"In Progress"), "{words}");
        }
        assert_eq!(best(&names, "in"), ["In Progress", "In Review"]);
        assert_eq!(best(&names, " "), names);
        assert_eq!(best(&names, "?").first(), None);
    }

    #[test]
    fn one_typo_passes_in_a_long_word_and_two_do_not() {
        for typed in ["abde", "abcdee", "abxde", "abced"] {
            assert!(is_typo(typed, "abcde"), "{typed}");
        }
        for (typed, word) in [("xyz", "wxyz"), ("abed", "abcde"), ("bug", "tug")] {
            assert!(!is_typo(typed, word), "{typed}");
        }
    }

    #[test]
    fn a_better_match_ranks_higher() {
        let names = ["Debugging", "Bugfix", "Bug", "Big ugly gap"];
        assert_eq!(
            best(&names, "bug"),
            ["Bug", "Bugfix", "Big ugly gap", "Debugging"]
        );
        assert!(Query::new("set to back").names("Backlog"));
        assert!(Query::new("ip").names("In Progress"));
        assert!(!Query::new("status log").names("Backlog"));
        let filler = ["Notes", "To the point"];
        assert_eq!(best(&filler, "to"), ["To the point"]);
    }
}
