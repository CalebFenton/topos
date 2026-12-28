//! The operations of `docs/openapi.json` as tools with flat arguments, for `toposctl mcp`.

use std::path::Path;
use std::sync::LazyLock;

use serde_json::{Map, Value, json};
use topos_api::{Answer, Call, Client, Method};

use crate::failure::Failure;
use crate::retry_key;

/// The document of the commit that this program is built from. A test of the server keeps it as
/// the server answers it.
const DOCUMENT: &str = include_str!("../../../../docs/openapi.json");

static OPERATIONS: LazyLock<Vec<Operation>> = LazyLock::new(|| {
    let document = serde_json::from_str(DOCUMENT).expect("docs/openapi.json is JSON");
    all(&document)
});

/// Operations that receive an automatic deterministic idempotency key so
/// identical retries within a day do not create duplicates.
const ONCE: [&str; 2] = ["createIssue", "createIssues"];

const BYTES: &str = "application/octet-stream";

fn a_path(about: &str) -> Value {
    json!({ "type": "string", "description": about })
}

#[derive(Debug, PartialEq, Eq)]
enum Body {
    Nothing,
    Json,
    /// Local file uploaded from the `path` argument.
    File,
}

#[derive(Debug)]
pub struct Operation {
    pub name: String,
    about: String,
    /// `create_issue` of `createIssue`, behind `topos_`.
    pub tool: String,
    method: Method,
    /// Path relative to `/api/v1`.
    path: String,
    in_query: Vec<String>,
    body: Body,
    /// Each is a set of what a token must be: a kind, and `admin`.
    callers: Vec<Vec<String>>,
    gives_file: bool,
    /// Flattened JSON Schema (`$ref`-free) combining path, query, and body parameters.
    pub schema: Map<String, Value>,
    example: Option<Value>,
}

pub enum Answered {
    Json(Answer<Value>),
    /// File text content, or a status message showing where bytes were saved.
    File(String),
}

/// What a token can call. The rest is for browsers, for GitHub, or for nobody in particular.
fn all(document: &Value) -> Vec<Operation> {
    let mut all = Vec::new();
    for (path, item) in document["paths"].as_object().into_iter().flatten() {
        let Some(path) = path.strip_prefix("/api/v1") else {
            continue;
        };
        for (method, spec) in item.as_object().into_iter().flatten() {
            let ways = spec["security"].as_array().into_iter().flatten();
            let callers = ways.filter_map(|way| {
                let words = way.get("token")?.as_array()?.iter();
                Some(words.filter_map(Value::as_str).map(str::to_owned).collect())
            });
            let callers: Vec<_> = callers.collect();
            if !callers.is_empty() {
                all.push(Operation::new(document, path, method, spec, callers));
            }
        }
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// The names of the operations that `which` chooses, for a sentence.
pub fn names(which: impl Fn(&Operation) -> bool) -> String {
    let names = OPERATIONS.iter().filter(|operation| which(operation));
    let names: Vec<_> = names.map(|operation| operation.name.as_str()).collect();
    names.join(", ")
}

/// `create_issue` of `createIssue`.
fn snake_case(name: &str) -> String {
    let mut snake = String::with_capacity(name.len() + 4);
    for letter in name.chars() {
        if letter.is_ascii_uppercase() {
            snake.push('_');
        }
        snake.push(letter.to_ascii_lowercase());
    }
    snake
}

impl Operation {
    /// By its name, or by that of its tool: models write `create_label` for `createLabel`.
    pub fn find(name: &str) -> Option<&'static Self> {
        let is_named = |operation: &&Self| {
            operation.name == name
                || operation.tool == name
                || operation.tool.strip_prefix("topos_") == Some(name)
        };
        OPERATIONS.iter().find(is_named)
    }

    pub fn allows(&self, caller: &[&str]) -> bool {
        let is = |word: &String| caller.contains(&word.as_str());
        self.callers.iter().any(|words| words.iter().all(is))
    }

    fn new(
        document: &Value,
        path: &str,
        method: &str,
        spec: &Value,
        callers: Vec<Vec<String>>,
    ) -> Self {
        let method = match method {
            "get" => Method::Get,
            "post" => Method::Post,
            "put" => Method::Put,
            "patch" => Method::Patch,
            "delete" => Method::Delete,
            other => unreachable!("no operation has the method {other}"),
        };
        let sent = &spec["requestBody"]["content"];
        let done = &resolve(document, &spec["responses"]["200"])["content"];
        let gives_file = !done[BYTES].is_null();
        let mut properties = Map::new();
        let mut required = Vec::new();
        let mut in_query = Vec::new();
        let parameters = spec["parameters"].as_array().into_iter().flatten();
        for parameter in parameters.map(|one| resolve(document, one)) {
            let name = parameter["name"].as_str().unwrap_or_default();
            match parameter["in"].as_str() {
                Some("path") => {}
                Some("query") => in_query.push(name.to_owned()),
                // Skip header parameters; the HTTP client supplies them.
                _ => continue,
            }
            properties.insert(name.to_owned(), argument(document, parameter));
            if parameter["required"] == true {
                required.push(name.into());
            }
        }
        let fields = &sent["application/json"]["schema"];
        let body = if !sent[BYTES].is_null() {
            Body::File
        } else if !fields.is_null() {
            Body::Json
        } else {
            Body::Nothing
        };
        let mut json = plain(document, fields);
        let example = json.get_mut("example").map(Value::take);
        if let Some(Value::Object(fields)) = json.get_mut("properties").map(Value::take) {
            properties.extend(fields);
        }
        if let Some(Value::Array(names)) = json.get_mut("required").map(Value::take) {
            required.extend(names);
        }
        if body == Body::File {
            let about = "A file of this machine: its bytes are sent, under its own name \
                         when `name` is left out.";
            properties.insert("path".to_owned(), a_path(about));
            required.retain(|name| name != "name");
            required.push("path".into());
        }
        if gives_file {
            let about = "Where to save the file on this machine. Without it, a file that is \
                         text is the answer.";
            properties.insert("saveTo".to_owned(), a_path(about));
        }
        let schema = json!({ "type": "object", "properties": properties, "required": required });
        let Value::Object(schema) = schema else {
            unreachable!("made above")
        };
        let text = |name: &str| spec[name].as_str().unwrap_or_default();
        let name = text("operationId").to_owned();
        Self {
            tool: format!("topos_{}", snake_case(&name)),
            name,
            about: format!("{}\n{}", text("summary"), text("description"))
                .trim_end()
                .to_owned(),
            method,
            path: path.to_owned(),
            in_query,
            body,
            callers,
            gives_file,
            schema,
            example,
        }
    }

    pub fn describe(&self) -> String {
        let (name, about) = (&self.name, &self.about);
        let mut text = format!("{name}: {about}\narguments: {}", json!(self.schema));
        if let Some(example) = &self.example {
            text = format!("{text}\nexample, without what is in the path: {example}");
        }
        text
    }

    pub async fn run(
        &self,
        client: &Client,
        mut arguments: Map<String, Value>,
    ) -> Result<Answered, Failure> {
        let save_to = match arguments.remove("saveTo").filter(|_| self.gives_file) {
            None | Some(Value::Null) => None,
            Some(Value::String(path)) => Some(path),
            Some(_) => return Err(Failure::usage("`saveTo` is a file path string.")),
        };
        let mut call = self.call(arguments).map_err(Failure::usage)?;
        if self.writes_once() {
            call.key = Some(retry_key::of_create(&mut call, []));
        }
        if !self.gives_file {
            return Ok(Answered::Json(client.answer(&call).await?));
        }
        let save_to = save_to.as_deref().map(Path::new);
        let file = crate::file::fetch(client, &call, save_to).await?;
        Ok(Answered::File(file))
    }

    /// Builds a `Call` from flat arguments, forwarding unknown fields so the
    /// server reports them in validation errors.
    fn call(&self, mut arguments: Map<String, Value>) -> Result<Call<Value>, String> {
        let file = match arguments.remove("path").filter(|_| self.body == Body::File) {
            Some(Value::String(path)) => {
                let file = crate::file::read(&path).map_err(|why| format!("{path}: {why}"))?;
                if self.in_query.iter().any(|name| name == "name") {
                    let name = arguments.entry("name");
                    name.or_insert_with(|| json!(file.name));
                }
                Some(file.bytes)
            }
            _ if self.body == Body::File => return Err("`path` is missing.".to_owned()),
            _ => None,
        };
        let mut segments = Vec::new();
        for part in self.path.split('/').skip(1) {
            let name = part.strip_prefix('{').and_then(|p| p.strip_suffix('}'));
            segments.push(match name {
                None => part.to_owned(),
                Some(name) => match arguments.remove(name) {
                    None | Some(Value::Null) => return Err(format!("`{name}` is missing.")),
                    Some(Value::String(text)) => text,
                    Some(other) => other.to_string(),
                },
            });
        }
        let segments = segments.iter().map(String::as_str);
        let mut call = Call::<Value>::new(self.method, segments);
        let has_json = self.body == Body::Json;
        let (query, body) = arguments
            .into_iter()
            .partition::<Map<_, _>, _>(|(name, _)| !has_json || self.in_query.contains(name));
        call = call.query(&query);
        if has_json {
            call = call.body(&body);
        }
        call.file = file.map(Into::into);
        Ok(call)
    }

    pub fn writes_once(&self) -> bool {
        ONCE.contains(&self.name.as_str())
    }

    /// Whether it can answer with the issues that are like the one it writes.
    pub fn lists_similar(&self) -> bool {
        self.in_query.iter().any(|name| name == "similar")
    }

    pub fn reads(&self) -> bool {
        self.method == Method::Get
    }
}

/// The schema of a parameter, with what the parameter says of itself.
fn argument(document: &Value, parameter: &Value) -> Value {
    let mut schema = plain(document, &parameter["schema"]);
    for about in ["description", "example"] {
        if let Some(text) = parameter.get(about) {
            schema[about] = text.clone();
        }
    }
    schema
}

/// What the `$ref` of `value` points at. `None` without one.
fn referred<'a>(document: &'a Value, value: &Value) -> Option<&'a Value> {
    document.pointer(value["$ref"].as_str()?.strip_prefix('#')?)
}

/// The document shares parameters and responses: the value itself, or what its `$ref` points at.
fn resolve<'a>(document: &'a Value, value: &'a Value) -> &'a Value {
    referred(document, value).unwrap_or(value)
}

/// Strips `null` and empty-array fields to shrink responses, keeping empty
/// `items` arrays.
pub fn compact(value: Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .filter(|(name, field)| name == "items" || !(field.is_null() || *field == json!([])))
            .map(|(name, field)| (name, compact(field)))
            .collect(),
        Value::Array(items) => items.into_iter().map(compact).collect(),
        other => other,
    }
}

/// Inlines `$ref`s, simplifies nullable `oneOf`s, and strips noisy schema
/// keywords.
fn plain(document: &Value, whole: &Value) -> Value {
    let Value::Object(schema) = whole else {
        return whole.clone();
    };
    if let Some(found) = referred(document, whole) {
        let mut found = plain(document, found);
        if let Some(about) = schema.get("description") {
            found["description"] = about.clone();
        }
        return found;
    }
    if let Some([null, other]) = schema
        .get("oneOf")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        && let Some(other) = match (null["type"] == "null", other["type"] == "null") {
            (true, false) => Some(other),
            (false, true) => Some(null),
            _ => None,
        }
    {
        let mut found = plain(document, other);
        if let Some(about) = schema.get("description") {
            found["description"] = about.clone();
        }
        if let Some(kind) = found["type"].as_str() {
            found["type"] = json!([kind, "null"]);
        }
        if let Some(choices) = found.get_mut("enum").and_then(Value::as_array_mut) {
            choices.push(Value::Null);
        }
        return found;
    }
    let mut plainer = Map::new();
    for (name, value) in schema {
        let value = match name.as_str() {
            "properties" => {
                let fields = value.as_object().into_iter().flatten();
                // Hide client-generated `id` fields; they are only for browser optimistic updates.
                let fields = fields.filter(|(name, _)| *name != "id");
                fields
                    .map(|(name, field)| (name.clone(), plain(document, field)))
                    .collect()
            }
            "items" => plain(document, value),
            // Omit validation keywords to shrink tool schemas; the server enforces them.
            "additionalProperties" | "propertyNames" | "minLength" | "maxLength" => continue,
            _ => value.clone(),
        };
        plainer.insert(name.clone(), value);
    }
    plainer.into()
}

#[cfg(test)]
mod tests;
