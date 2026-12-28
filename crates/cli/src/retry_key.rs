//! `Idempotency-Key`s that this program makes, so that a repeated command writes once.

use std::fmt::Write as _;

use sha2::{Digest as _, Sha256};
use topos_api::Request;

/// The key of what a create makes. The same create has the same key, in whatever order its JSON
/// was written and whichever `fields` of the answer it asks for.
///
/// `beside` is what else makes it another create, such as the bytes of its files. The body is sent
/// in the order that is hashed, because the server compares its bytes.
pub fn of_create<'a>(call: &mut Request, beside: impl IntoIterator<Item = &'a [u8]>) -> String {
    let (path, query) = call.path.split_once('?').unwrap_or((&call.path, ""));
    let query = query.split('&').filter(|pair| !pair.starts_with("fields="));
    let query: Vec<_> = query.collect();
    let mut hash = Sha256::new();
    hash.update(format!("{path}?{} ", query.join("&")));
    if let Some(body) = &mut call.body {
        body.sort_all_objects();
        hash.update(body.to_string());
    }
    for part in beside {
        // Hash each part to a fixed 32-byte digest to prevent boundary ambiguity.
        hash.update(Sha256::digest(part));
    }
    let mut key = "cli-".to_owned();
    for byte in &hash.finalize()[..16] {
        write!(key, "{byte:02x}").expect("writing to a string");
    }
    key
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use topos_api::Call;

    use super::*;

    fn create(query: &str, body: &serde_json::Value) -> Request {
        let mut call = Call::<()>::post(["issues"], body);
        call.path.push_str(query);
        call.into_request()
    }

    #[test]
    fn the_order_of_the_json_and_the_fields_do_not_matter() {
        let issue = json!({ "title": "x", "team": "ENG", "of": [{ "b": 1, "a": 2 }] });
        let again = json!({ "of": [{ "a": 2, "b": 1 }], "team": "ENG", "title": "x" });
        let mut first = create("?similar=true", &issue);
        let mut second = create("?fields=key%2Ctitle&similar=true", &again);
        assert_eq!(of_create(&mut first, []), of_create(&mut second, []));
        let sent = |call: &Request| call.body.as_ref().unwrap().to_string();
        assert_eq!(sent(&first), sent(&second), "the server compares the bytes");
        assert!(second.path.contains("fields="), "{}", second.path);
    }

    #[test]
    fn what_makes_another_issue_makes_another_key() {
        let key = |body: serde_json::Value, files: &[&[u8]]| {
            of_create(&mut create("", &body), files.iter().copied())
        };
        let issue = json!({ "title": "x", "labels": ["a", "b"] });
        let first = key(issue.clone(), &[]);
        assert_ne!(
            first,
            key(json!({ "title": "y", "labels": ["a", "b"] }), &[])
        );
        assert_ne!(
            first,
            key(json!({ "title": "x", "labels": ["b", "a"] }), &[])
        );
        assert_ne!(first, key(issue.clone(), &[b"ab"]));
        assert_ne!(key(issue.clone(), &[b"ab"]), key(issue, &[b"a", b"b"]));
    }
}
