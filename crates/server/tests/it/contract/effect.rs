//! What a write leaves behind: nothing after a dry run, and an object that can be read after a
//! create.

use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde_json::Value;

use super::credentials::Needs;
use super::{Sent, Sweep};

impl Sweep<'_> {
    /// With `dry_run`, an operation answers as it would and saves nothing.
    pub async fn saves_nothing_when_dry(&self, valid: &Sent) {
        let parameters = self.operation.spec["parameters"].as_array().unwrap();
        if !parameters.iter().any(|known| known["name"] == "dry_run") {
            return;
        }
        let what = format!("{}: a dry run", self.name);
        let before = self.place.witness.head().await;
        let mut dry = valid.clone();
        dry.query.push(("dry_run".to_owned(), "true".to_owned()));
        let answer = self.request(&dry).send().await.unwrap();
        assert!(answer.status().is_success(), "{what}: {}", answer.status());
        assert!(!answer.headers().contains_key("location"), "{what}");
        assert_eq!(self.place.witness.head().await, before, "{what}");
    }

    /// An operation that creates one object says where it is, and there it is.
    pub async fn is_where_it_says(&self, headers: &HeaderMap, status: StatusCode, created: &str) {
        let what = &self.name;
        let id = serde_json::from_str::<Value>(created).unwrap_or_default()["id"].clone();
        let is_one = status == StatusCode::CREATED && !id.is_null();
        let location = headers.get("location");
        assert_eq!(location.is_some(), is_one, "{what}: Location");
        let documented = &self.success()["headers"]["Location"];
        assert_eq!(!documented.is_null(), is_one, "{what}: Location");
        let Some(location) = location else { return };
        let url = format!("{}{}", self.place.url, location.to_str().unwrap());
        let read = self.place.http.get(url);
        let read = match self.needs() {
            // The person who joined reads it in the workspace that they joined.
            Needs::Session => self.place.callers.admin.open("acme").sign(read),
            _ => self.signed(read),
        };
        let read = read.send().await.unwrap();
        assert_eq!(read.status(), StatusCode::OK, "{what}: {location:?}");
        let read: Value = read.json().await.unwrap();
        assert_eq!(read["id"], id, "{what}: {location:?}");
    }
}
