use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use topos_api::{FieldCode, FieldViolation, Page, Problem};
use uuid::Uuid;

use crate::store::tx::Tx;

#[derive(Serialize, Deserialize)]
struct Cursor {
    list: String,
    head: i64,
    after: Option<String>,
    id: Uuid,
}

pub(super) struct Paged {
    list: String,
    head: i64,
    limit: usize,
    pub after: Option<(Option<String>, Uuid)>,
}

pub(super) fn limit(asked: Option<u32>) -> i64 {
    i64::from(asked.unwrap_or(50))
}

pub(super) fn whole<T>(tx: &Tx, items: Vec<T>) -> Page<T> {
    Page {
        items,
        next_cursor: None,
        head: tx.seq,
    }
}

impl Paged {
    /// `list` identifies query parameters; cursors from a different list are rejected.
    pub fn new(
        tx: &Tx,
        asked: Option<u32>,
        cursor: Option<&str>,
        list: &str,
    ) -> Result<Self, Problem> {
        let list = BASE64_URL_SAFE_NO_PAD.encode(&Sha256::digest(list)[..9]);
        let cursor = match cursor {
            None => None,
            Some(text) => {
                let cursor = BASE64_URL_SAFE_NO_PAD
                    .decode(text)
                    .ok()
                    .and_then(|json| serde_json::from_slice(&json).ok())
                    .filter(|cursor: &Cursor| cursor.list == list);
                Some(cursor.ok_or_else(|| {
                    Problem::invalid(vec![FieldViolation::new(
                        "cursor",
                        FieldCode::InvalidValue,
                        "Send `nextCursor` as it was, with the same path, filter and sort.",
                    )])
                })?)
            }
        };
        Ok(Self {
            list,
            head: cursor.as_ref().map_or(tx.seq, |cursor| cursor.head),
            limit: usize::try_from(limit(asked)).expect("a limit is small"),
            after: cursor.map(|cursor| (cursor.after, cursor.id)),
        })
    }

    /// Requests `limit + 1` rows to detect whether another page exists.
    pub fn fetch(&self) -> i64 {
        i64::try_from(self.limit + 1).expect("a limit is small")
    }

    pub fn page<T>(
        self,
        mut rows: Vec<T>,
        place: impl FnOnce(&T) -> (Option<String>, Uuid),
    ) -> Page<T> {
        let more = rows.len() > self.limit;
        rows.truncate(self.limit);
        let last = rows.last().filter(|_| more);
        let next_cursor = last.map(|last| {
            let (after, id) = place(last);
            let cursor = Cursor {
                list: self.list,
                head: self.head,
                after,
                id,
            };
            BASE64_URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&cursor).expect("a cursor serializes to JSON"))
        });
        Page {
            items: rows,
            next_cursor,
            head: self.head,
        }
    }
}
