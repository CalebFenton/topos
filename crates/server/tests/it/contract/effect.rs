//! What a write leaves behind: nothing after a dry run, and an object that can be read after a
//! create. What goes to the trash is in no list.

use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde_json::Value;

use super::credentials::Needs;
use super::{Sent, Sweep, operations};

impl Sweep<'_> {
    /// With `dryRun`, an operation answers as it would and saves nothing.
    pub async fn saves_nothing_when_dry(&self, valid: &Sent) {
        let parameters = self.operation.spec["parameters"].as_array().unwrap();
        if !parameters.iter().any(|known| known["name"] == "dryRun") {
            return;
        }
        let what = format!("{}: a dry run", self.name);
        let before = self.place.witness.head().await;
        let mut dry = valid.clone();
        dry.query.push(("dryRun".to_owned(), "true".to_owned()));
        let answer = self.request(&dry).send().await.unwrap();
        assert!(answer.status().is_success(), "{what}: {}", answer.status());
        assert!(!answer.headers().contains_key("location"), "{what}");
        assert_eq!(self.place.witness.head().await, before, "{what}");
    }

    /// The reads that show the object at `path`, apart from the log and the read of that object.
    pub async fn reads_that_show(&self, path: &str) -> Vec<String> {
        let token = &self.place.witness.token;
        let read = async |request: reqwest::RequestBuilder| {
            let read = request.bearer_auth(token).send().await.unwrap();
            read.status().is_success().then_some(read)
        };
        let object = self.place.http.get(format!("{}{path}", self.place.url));
        let Some(object) = read(object).await else {
            return Vec::new();
        };
        let object: Value = object.json().await.unwrap_or_default();
        let Some(id) = object["id"].as_str() else {
            return Vec::new();
        };
        // A text may still name a file by its id.
        let shown = format!("\"id\":\"{id}\"");
        let mut showing = Vec::new();
        let reads = operations().into_iter().filter(|other| {
            let is_page = !other.spec["responses"]["200"]["content"]["application/json"].is_null();
            other.method == "GET" && is_page && other.id != "listChanges"
        });
        for operation in reads {
            let name = operation.id.clone();
            let other = Sweep {
                name: name.clone(),
                place: self.place,
                operation,
            };
            if other.needs() == Needs::Nothing {
                continue;
            }
            let sent = other.example();
            if sent.path.starts_with(path) {
                continue;
            }
            if let Some(answer) = read(other.bare(&sent)).await
                && answer.text().await.unwrap().contains(&shown)
            {
                showing.push(name);
            }
        }
        showing
    }

    /// An object that a `DELETE` left in the trash is in none of the reads that showed it.
    pub async fn is_out_of_sight(&self, valid: &Sent, showed: &[String]) {
        let url = format!("{}{}", self.place.url, valid.path);
        let left = self.place.http.get(url);
        let left = left.bearer_auth(&self.place.witness.token).send().await;
        let left = left.unwrap().json::<Value>().await.unwrap_or_default();
        if !left["trashedAt"].is_string() {
            return;
        }
        assert!(
            !showed.is_empty(),
            "{}: nothing showed it before",
            self.name
        );
        let shows = self.reads_that_show(&valid.path).await;
        assert!(shows.is_empty(), "{}: {shows:?} still show it", self.name);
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
