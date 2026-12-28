//! Sweep every published OpenAPI operation using its documented examples.

mod credentials;
mod effect;
mod seed;
mod signed;

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use topos_api::{FieldCode, IDEMPOTENCY_KEY, IDEMPOTENCY_REPLAYED, Method, Problem, TOPOS_SEQ};

use self::credentials::{Callers, Needs};
use self::seed::{seed, seed_foreign};
use crate::world::{Agent, Server};

#[derive(Clone)]
struct Operation {
    id: String,
    method: reqwest::Method,
    path: String,
    spec: Value,
    document: Arc<Value>,
    /// Cached per schema to avoid recompiling validators on every response.
    validators: Arc<Mutex<HashMap<String, Arc<jsonschema::Validator>>>>,
}

impl Operation {
    fn show(&mut self, parameter: &str, example: &str) {
        let parameters = self.spec["parameters"].as_array_mut().into_iter().flatten();
        for known in parameters.filter(|known| known["name"] == parameter) {
            known["example"] = example.into();
        }
    }

    fn uploads(&self) -> bool {
        !self.spec["requestBody"]["content"][BYTES].is_null()
    }
}

const BYTES: &str = "application/octet-stream";

/// One operation of each extractor in `src/request.rs` and `src/session.rs`: `Read`, `Write` with
/// a body and without one, `Upload`, `SignedIn` and `Anonymous`. What an extractor does before the
/// handler runs is tried on these alone.
const EXTRACTORS: [&str; 6] = [
    "getIssue",
    "updateIssue",
    "deleteLabel",
    "uploadFile",
    "deleteCurrentSession",
    "createSignInCode",
];

/// Operations whose example takes away the caller, or what an example of the same method needs.
const ALONE: [&str; 5] = [
    "deleteToken",
    "mergeIssue",
    "removeUser",
    "deleteCurrentSession",
    "updateIssues",
];

/// Substring shared by all foreign-workspace names so leak checks catch any exposure.
const FOREIGN: &str = "zebra";

fn operations() -> Vec<Operation> {
    let document = Arc::new(topos_server::document());
    let validators = Arc::default();
    let mut operations = Vec::new();
    // The shared parameters and responses where each operation refers to them.
    let whole = |value: &Value| match value["$ref"].as_str() {
        Some(name) => document.pointer(&name[1..]).unwrap().clone(),
        None => value.clone(),
    };
    for (path, item) in document["paths"].as_object().unwrap() {
        for (method, spec) in item.as_object().unwrap() {
            let mut spec = spec.clone();
            let parameters = spec["parameters"].as_array().unwrap().iter();
            spec["parameters"] = parameters.map(whole).collect();
            let responses = spec["responses"].as_object_mut().unwrap();
            responses.values_mut().for_each(|one| *one = whole(one));
            operations.push(Operation {
                id: spec["operationId"].as_str().unwrap().to_owned(),
                method: method.to_uppercase().parse().unwrap(),
                path: path.clone(),
                spec,
                document: document.clone(),
                validators: Arc::clone(&validators),
            });
        }
    }
    operations
}

/// Groups the operations that can run one after another in one workspace.
fn lanes() -> BTreeMap<String, Vec<Operation>> {
    let mut lanes = BTreeMap::<_, Vec<_>>::new();
    for operation in operations() {
        let lane = match &*operation.id {
            id if ALONE.contains(&id) => id.to_lowercase(),
            _ => operation.method.as_str().to_lowercase(),
        };
        lanes.entry(lane).or_default().push(operation);
    }
    // The parts of an object are deleted before the object.
    for lane in lanes.values_mut() {
        lane.sort_by_key(|operation| {
            let depth = operation.path.split('/').count();
            (Reverse(depth), operation.id == "trashIssue")
        });
    }
    lanes
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_operation_keeps_the_contract(owner: PgPool) {
    let server = Arc::new(Server::start(owner).await);
    let zebra = server.workspace("zebra-space", "zebra-user").await;
    let owner = server.sign_in("zebra-user@zebra-space.test").await;
    let owner = owner.open("zebra-space");
    let handles = seed_foreign(&zebra, &owner).await;
    let hook = owner
        .request(Method::Put, "/integrations/github", Value::Null)
        .await;
    let secret = hook.unwrap()["secret"].as_str().unwrap().to_owned();
    let foreign = Arc::new(Foreign {
        secrets: vec![secret, zebra.token.clone()],
        handles,
    });
    server.workspace("acme", "boss").await;
    let acme = Arc::new(server.sign_in("boss@acme.test").await.open("acme"));
    let ann = json!({ "emails": ["ann@example.com"], "role": "member" });
    acme.post("/invitations", ann).await;
    server.mail_to("ann@example.com").await;
    let ann = Arc::new(server.sign_in("ann@example.com").await);

    let mut sweeps = JoinSet::new();
    for (lane, operations) in lanes() {
        let (server, foreign) = (server.clone(), foreign.clone());
        let (acme, ann) = (acme.clone(), ann.clone());
        sweeps.spawn(async move {
            let slug = format!("acme-{lane}");
            let witness = server.workspace(&slug, "caleb").await;
            let email = format!("caleb@{slug}.test");
            let caleb = server.sign_in(&email).await.open(&slug);
            let agent = caleb.token("claude-code", "agent").await;
            let seeded = seed(&witness, &caleb, &ann, &slug).await;
            let member = ann.open(&slug);
            let callers = Callers {
                reader: caleb.token("reviewer", "read_only").await,
                agent,
                members_program: member.token("laptop", "person").await,
                member,
                admins_program: caleb.token("laptop", "person").await,
                admin: caleb,
            };
            let invite = json!({ "emails": [email], "role": "member" });
            acme.post("/invitations", invite).await;
            let place = Place {
                url: server.url.clone(),
                http: reqwest::Client::new(),
                witness,
                callers,
                foreign,
            };
            // The browser's own load is in no published document.
            let rows = place.witness.get("/sync/rows").await.to_string();
            place.foreign.assert_absent(&rows, "", "GET /sync/rows");
            for mut operation in operations {
                for (parameter, value) in &seeded {
                    operation.show(parameter, value);
                }
                let name = format!("{} {}", operation.method, operation.path);
                let sweep = Sweep {
                    name,
                    place: &place,
                    operation,
                };
                sweep.run().await;
            }
        });
    }
    while let Some(done) = sweeps.join_next().await {
        done.unwrap();
    }
}

#[test]
fn every_operation_has_a_name_of_its_own() {
    let mut names: Vec<_> = operations().into_iter().map(|known| known.id).collect();
    let tried = EXTRACTORS.iter().chain(&ALONE);
    let gone: Vec<_> = tried
        .filter(|id| !names.iter().any(|name| name == *id))
        .collect();
    assert!(gone.is_empty(), "no operation has this name: {gone:?}");
    let all = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), all);
}

/// What another workspace holds, and no answer here may.
struct Foreign {
    /// Names and ids, which a request can name.
    handles: Vec<String>,
    secrets: Vec<String>,
}

impl Foreign {
    /// `except` is what the request itself said.
    #[track_caller]
    fn assert_absent(&self, answer: &str, except: &str, what: &str) {
        let answer = answer.to_lowercase().replace(&except.to_lowercase(), "");
        let held = self.handles.iter().chain(&self.secrets);
        let mut held = held.map(|one| one.to_lowercase());
        let leaked = held.find(|one| answer.contains(one));
        assert!(
            leaked.is_none() && !answer.contains(FOREIGN),
            "{what} leaks {leaked:?}: {answer}"
        );
    }
}

/// A seeded workspace and those who call it.
struct Place {
    url: String,
    http: reqwest::Client,
    /// Read-only agent used to inspect `head()` without mutating the workspace.
    witness: Agent,
    callers: Callers,
    foreign: Arc<Foreign>,
}

struct Sweep<'a> {
    name: String,
    place: &'a Place,
    operation: Operation,
}

#[derive(Clone)]
struct Sent {
    path: String,
    query: Vec<(String, String)>,
    body: Option<Value>,
}

impl Sweep<'_> {
    async fn run(&self) {
        let valid = self.example();
        if self.needs() == Needs::Nothing && self.operation.method == "GET" {
            let answer = self.request(&valid).send().await;
            assert_eq!(answer.unwrap().status(), StatusCode::OK, "{}", self.name);
            return;
        }
        if self.needs() == Needs::Signature {
            self.takes_only_what_github_signed().await;
            return;
        }
        let before = self.place.witness.head().await;
        match self.needs() {
            Needs::Nothing | Needs::Signature => {}
            Needs::Session => self.refuses_all_but_a_session(&valid).await,
            Needs::Workspace => self.refuses_strangers(&valid).await,
        }
        if EXTRACTORS.contains(&&*self.operation.id) {
            self.refuses_before_the_handler(&valid).await;
        }
        if valid.body.is_some() {
            self.refuses_an_unknown_field(&valid).await;
        }
        self.refuses_what_is_foreign(&valid).await;
        let after = self.place.witness.head().await;
        assert_eq!(
            after, before,
            "{}: a refused request changed something",
            self.name
        );
        // `createSession` needs a live emailed code; `sign_in.rs` covers its success path.
        if self.operation.id != "createSession" {
            self.does_what_it_says(&valid).await;
        }
    }

    fn example(&self) -> Sent {
        let spec = &self.operation.spec;
        let mut path = self.operation.path.clone();
        let mut query = Vec::new();
        for parameter in spec["parameters"].as_array().into_iter().flatten() {
            let name = parameter["name"].as_str().unwrap();
            let example = match &parameter["example"] {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            match parameter["in"].as_str().unwrap() {
                "path" => path = path.replace(&format!("{{{name}}}"), &encoded(&example)),
                "query" if !parameter["example"].is_null() => {
                    query.push((name.to_owned(), example));
                }
                _ => assert!(
                    parameter["required"] != true,
                    "{}: the required parameter `{name}` has no example",
                    self.name
                ),
            }
        }
        let schema = &spec["requestBody"]["content"]["application/json"]["schema"];
        let body = (!schema.is_null()).then(|| {
            let example = self.resolve(schema)["example"].clone();
            assert!(
                !example.is_null(),
                "{}: its body type has no example",
                self.name
            );
            example
        });
        Sent { path, query, body }
    }

    fn success(&self) -> &Value {
        let mut responses = self.operation.spec["responses"].as_object().unwrap().iter();
        let (_, success) = responses
            .find(|(status, _)| status.starts_with('2'))
            .unwrap();
        success
    }

    fn resolve<'a>(&'a self, schema: &'a Value) -> &'a Value {
        match schema["$ref"].as_str() {
            Some(name) => self.operation.document.pointer(&name[1..]).unwrap(),
            None => schema,
        }
    }

    async fn refused(&self, request: reqwest::RequestBuilder, status: u16, case: &str) -> Problem {
        let answer = request.send().await.unwrap();
        self.is_problem(answer, status, case).await
    }

    async fn is_problem(&self, answer: Response, status: u16, case: &str) -> Problem {
        let what = format!("{}: {case}", self.name);
        let got = answer.status().as_u16();
        let headers = answer.headers().clone();
        let body = answer.text().await.unwrap();
        assert_eq!(got, status, "{what}: {body}");
        assert_eq!(
            headers["content-type"], "application/problem+json",
            "{what}"
        );
        let problem: Problem = serde_json::from_str(&body).unwrap();
        assert_eq!(problem.status, status, "{what}");
        let asks_for_a_token = headers.get("www-authenticate");
        assert_eq!(asks_for_a_token.is_some(), status == 401, "{what}");
        assert_eq!(
            headers["x-request-id"],
            problem.request_id.to_string(),
            "{what}"
        );
        let schema = json!({ "$ref": "#/components/schemas/Problem" });
        self.is_documented(&schema, &serde_json::from_str(&body).unwrap(), &what);
        problem
    }

    fn is_documented(&self, schema: &Value, value: &Value, what: &str) {
        let mut known = self.operation.validators.lock().unwrap();
        let validator = known.entry(schema.to_string()).or_insert_with(|| {
            let mut schema = schema.clone();
            schema["components"] = self.operation.document["components"].clone();
            Arc::new(jsonschema::validator_for(&schema).unwrap())
        });
        let validator = Arc::clone(validator);
        drop(known);
        let errors: Vec<_> = validator
            .iter_errors(value)
            .map(|e| e.to_string())
            .collect();
        assert!(
            errors.is_empty(),
            "{what}: not as documented: {errors:?}\n{value}"
        );
    }

    async fn refuses_before_the_handler(&self, valid: &Sent) {
        if self.needs() != Needs::Nothing {
            self.refuses_an_unknown_session(valid).await;
        }
        if self.needs() == Needs::Workspace {
            self.refuses_other_workspaces(valid).await;
        }
        let picky = self.request(valid).header("accept", "text/html, image/*");
        if !self.success()["content"].is_null() {
            self.refused(picky, 406, "an answer of another type").await;
        }
        self.refuses_an_unknown_parameter(valid).await;
        if valid.body.is_some() {
            self.refuses_a_wrong_body(valid).await;
        }
    }

    async fn refuses_an_unknown_parameter(&self, valid: &Sent) {
        let mut sent = valid.clone();
        sent.query.push(("colour".to_owned(), "red".to_owned()));
        let problem = self
            .refused(self.request(&sent), 422, "an unknown parameter")
            .await;
        assert_eq!(first_error(&problem), ("colour", FieldCode::UnknownField));
        let mut sent = valid.clone();
        sent.query.push(("fields".to_owned(), "colour".to_owned()));
        let problem = self
            .refused(self.request(&sent), 422, "an unknown field to show")
            .await;
        let code = match self.needs() {
            Needs::Workspace => FieldCode::InvalidValue,
            Needs::Nothing | Needs::Session | Needs::Signature => FieldCode::UnknownField,
        };
        assert_eq!(first_error(&problem), ("fields", code));
    }

    async fn refuses_a_wrong_body(&self, valid: &Sent) {
        let bare = Sent {
            body: None,
            ..valid.clone()
        };
        let with = |media: &str, body: String| {
            self.request(&bare).header("content-type", media).body(body)
        };
        self.refused(with("text/plain", "{}".to_owned()), 415, "a body of text")
            .await;
        self.refused(with("application/json", "{".to_owned()), 400, "broken JSON")
            .await;
        let large = format!("{{\"x\":\"{}\"}}", "x".repeat(3 << 20));
        // Server may close the connection early on an oversized body.
        if let Ok(answer) = with("application/json", large).send().await {
            self.is_problem(answer, 413, "a body of 3 MiB").await;
        }
        for body in [json!("hello"), json!([]), Value::Null] {
            let sent = Sent {
                body: Some(body),
                ..valid.clone()
            };
            let problem = self
                .refused(self.request(&sent), 422, "a body that is no object")
                .await;
            assert_eq!(first_error(&problem), ("", FieldCode::InvalidValue));
        }
    }

    async fn refuses_an_unknown_field(&self, valid: &Sent) {
        let mut sent = valid.clone();
        sent.body.as_mut().unwrap()["colour"] = json!(1);
        let problem = self
            .refused(self.request(&sent), 422, "an unknown field")
            .await;
        assert_eq!(first_error(&problem), ("colour", FieldCode::UnknownField));
    }

    fn names_an_object(schema: &Value) -> bool {
        schema.to_string().contains("#/components/schemas/Ref\"")
    }

    async fn refuses_what_is_foreign(&self, valid: &Sent) {
        let foreign = &self.place.foreign.handles;
        let spec = &self.operation.spec;
        let parameters = spec["parameters"].as_array().into_iter().flatten();
        for parameter in parameters.filter(|p| Self::names_an_object(&p["schema"])) {
            let name = parameter["name"].as_str().unwrap();
            let in_path = parameter["in"] == "path";
            let mut places = self.operation.path.split('/');
            let place = places.position(|part| part == format!("{{{name}}}"));
            for handle in foreign {
                let mut sent = valid.clone();
                if in_path {
                    let mut parts: Vec<_> = valid.path.split('/').collect();
                    let handle = encoded(handle);
                    parts[place.unwrap()] = &handle;
                    sent.path = parts.join("/");
                } else {
                    sent.query.retain(|(known, _)| known != name);
                    sent.query.push((name.to_owned(), handle.clone()));
                }
                let status = if in_path { 404 } else { 422 };
                self.is_unknown(&sent, status, name, handle).await;
            }
        }
        let schema = &spec["requestBody"]["content"]["application/json"]["schema"];
        let properties = self.resolve(schema)["properties"].as_object();
        let properties = properties.into_iter().flatten();
        for (name, property) in properties.filter(|(_, property)| Self::names_an_object(property)) {
            let is_list = self.resolve(property)["type"] == "array";
            for handle in foreign {
                let (value, field) = if is_list {
                    (json!([handle]), format!("{name}[0]"))
                } else {
                    (json!(handle), name.clone())
                };
                let mut sent = valid.clone();
                sent.body.as_mut().unwrap()[name] = value;
                self.is_unknown(&sent, 422, &field, handle).await;
            }
        }
    }

    async fn is_unknown(&self, sent: &Sent, status: u16, name: &str, handle: &str) {
        let case = format!("{name}={handle} of another workspace");
        let problem = self.refused(self.request(sent), status, &case).await;
        if status == 422 {
            assert_eq!(
                first_error(&problem),
                (name, FieldCode::UnknownReference),
                "{}: {case}",
                self.name
            );
        }
        // Error detail may echo the sent handle, but must not reveal other foreign data.
        let (text, what) = (json!(problem).to_string(), format!("{}: {case}", self.name));
        self.place.foreign.assert_absent(&text, handle, &what);
    }

    async fn does_what_it_says(&self, valid: &Sent) {
        let what = &self.name;
        let key = &*self.operation.id;
        self.saves_nothing_when_dry(valid).await;
        let showed = match self.operation.method.as_str() {
            "DELETE" => self.reads_that_show(&valid.path).await,
            _ => Vec::new(),
        };
        let answer = self
            .request(valid)
            .header(IDEMPOTENCY_KEY, key)
            .send()
            .await
            .unwrap();
        let (status, headers) = (answer.status(), answer.headers().clone());
        let first = answer.text().await.unwrap();
        assert!(
            status.is_success(),
            "{what}: the example is refused: {first}"
        );
        self.place.foreign.assert_absent(&first, "", what);
        let documented = &self.operation.spec["responses"][status.as_str()];
        assert!(!documented.is_null(), "{what}: {status} is not documented");
        let schema = &documented["content"]["application/json"]["schema"];
        if !documented["content"][BYTES].is_null() {
            assert!(!first.is_empty(), "{what}: no bytes");
        } else if schema.is_null() {
            assert_eq!(first, "", "{what}: a body that is not documented");
        } else {
            self.is_documented(schema, &serde_json::from_str(&first).unwrap(), what);
        }
        self.is_where_it_says(&headers, status, &first).await;
        if self.operation.method == "DELETE" {
            self.is_out_of_sight(valid, &showed).await;
        }
        assert!(headers.contains_key("ratelimit"), "{what}");
        if self.needs() != Needs::Workspace {
            return;
        }
        let seq: i64 = headers[TOPOS_SEQ].to_str().unwrap().parse().unwrap();
        assert_eq!(seq, self.place.witness.head().await, "{what}");
        let parameters = self.operation.spec["parameters"].as_array().unwrap();
        if !parameters.iter().any(|p| p["name"] == IDEMPOTENCY_KEY) {
            return;
        }
        let answer = self
            .request(valid)
            .header(IDEMPOTENCY_KEY, key)
            .send()
            .await
            .unwrap();
        if answer.status() != status && self.caller_is_gone().await {
            return;
        }
        assert_eq!(answer.status(), status, "{what}: the same request again");
        assert_eq!(answer.headers()[IDEMPOTENCY_REPLAYED], "true", "{what}");
        assert_eq!(answer.headers()[TOPOS_SEQ], headers[TOPOS_SEQ], "{what}");
        assert_eq!(answer.text().await.unwrap(), first, "{what}");
        assert_eq!(
            seq,
            self.place.witness.head().await,
            "{what}: the second one changed something"
        );
    }
}

fn first_error(problem: &Problem) -> (&str, FieldCode) {
    let error = problem.violations.first();
    let error = error.unwrap_or_else(|| panic!("no errors[] in {problem:?}"));
    (&error.field, error.code)
}

fn encoded(segment: &str) -> String {
    let mut url = reqwest::Url::parse("http://topos.test").unwrap();
    url.path_segments_mut().unwrap().push(segment);
    url.path()[1..].to_owned()
}
