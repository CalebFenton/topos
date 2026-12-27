use crate::Username;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Url(&'a str),
    /// Issue-key-shaped token (including false positives like `UTF-8`); callers check validity.
    Key(&'a str),
    /// `@username`-shaped token; callers check whether the user exists.
    Mention(&'a str),
}

/// Splits plain text into literal spans, bare URLs, issue keys, and `@mentions`.
pub fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut at = 0;
    let mut in_word = false;
    while let Some(next) = text[at..].chars().next() {
        let rest = &text[at..];
        let found = if in_word {
            None
        } else {
            url(rest)
                .map(Piece::Url)
                .or_else(|| key(rest).map(Piece::Key))
                .or_else(|| mention(rest).map(Piece::Mention))
        };
        if let Some(piece) = found {
            if start < at {
                pieces.push(Piece::Text(&text[start..at]));
            }
            let (Piece::Text(found)
            | Piece::Url(found)
            | Piece::Key(found)
            | Piece::Mention(found)) = piece;
            at += found.len();
            start = at;
            pieces.push(piece);
            in_word = true;
        } else {
            at += next.len_utf8();
            in_word = next.is_alphanumeric();
        }
    }
    if start < text.len() {
        pieces.push(Piece::Text(&text[start..]));
    }
    pieces
}

/// Matches a leading URL, trimming trailing sentence punctuation and unmatched closing brackets.
fn url(text: &str) -> Option<&str> {
    let host = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))?;
    if !host.starts_with(char::is_alphanumeric) {
        return None;
    }
    let end = text.find(|c: char| c.is_whitespace() || c.is_control() || "<>\"`".contains(c));
    let mut url = &text[..end.unwrap_or(text.len())];
    while let Some(last) = url.chars().last() {
        let count = |wanted| url.chars().filter(|c| *c == wanted).count();
        let outside = match last {
            '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '*' | '_' | '~' | '|' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            _ => false,
        };
        if !outside {
            break;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
    Some(url)
}

fn key(text: &str) -> Option<&str> {
    let (team, rest) = text.split_once('-')?;
    let is_team = (1..=10).contains(&team.len())
        && team.starts_with(|c: char| c.is_ascii_uppercase())
        && team
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let ends = !rest[digits..].starts_with(|c: char| c.is_alphanumeric() || c == '_');
    (is_team && (1..=9).contains(&digits) && ends).then(|| &text[..=team.len() + digits])
}

fn mention(text: &str) -> Option<&str> {
    let name = text.strip_prefix('@')?;
    let in_name = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    let end = name.find(|c| !in_name(c)).unwrap_or(name.len());
    let ends = !name[end..].starts_with(|c: char| c.is_alphanumeric() || c == '@');
    let name = name[..end].trim_end_matches(['.', '_', '-']);
    let starts = name.starts_with(|c: char| c.is_ascii_alphanumeric());
    (starts && ends && name.len() <= Username::MAX).then(|| &text[..=name.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_keys_and_mentions_are_found_in_a_sentence() {
        use Piece::{Key, Mention, Text, Url};
        let cases: [(&str, &[Piece]); 10] = [
            (
                "See https://a.test/x(1), then ENG-12.",
                &[
                    Text("See "),
                    Url("https://a.test/x(1)"),
                    Text(", then "),
                    Key("ENG-12"),
                    Text("."),
                ],
            ),
            (
                "(https://a.test/)",
                &[Text("("), Url("https://a.test/"), Text(")")],
            ),
            ("xENG-1 ENG-1x ENG-", &[Text("xENG-1 ENG-1x ENG-")]),
            ("https:// é ENG-1é", &[Text("https:// é ENG-1é")]),
            ("ENG-1/OPS2-3", &[Key("ENG-1"), Text("/"), Key("OPS2-3")]),
            ("https://a.test/ENG-1", &[Url("https://a.test/ENG-1")]),
            (
                "(@Ann.b): ask @ben-, not a@ann or @é",
                &[
                    Text("("),
                    Mention("@Ann.b"),
                    Text("): ask "),
                    Mention("@ben"),
                    Text("-, not a@ann or @é"),
                ],
            ),
            ("https://a.test/@ann", &[Url("https://a.test/@ann")]),
            (
                "@ann@example.com @annø @_a",
                &[Text("@ann@example.com @annø @_a")],
            ),
            ("", &[]),
        ];
        for (text, expected) in cases {
            assert_eq!(pieces(text), expected, "{text}");
        }
    }
}
