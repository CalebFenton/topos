//! Converts OpenAPI operations into flat-argument tools shared by `toposctl mcp`
//! and `toposctl call`.

use std::path::Path;

use serde_json::{Map, Value, json};
use topos_api::{Answer, Call, Client, ClientError, Method, Problem, ProblemType};

use crate::topos::same_command;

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
    pub about: String,
    pub method: Method,
    /// Path relative to `/api/v1`.
    path: String,
    in_query: Vec<String>,
    body: Body,
    pub allowed: bool,
    gives_file: bool,
    /// Flattened JSON Schema (`$ref`-free) combining path, query, and body parameters.
    pub schema: Map<String, Value>,
    pub example: Option<Value>,
}

pub enum Answered {
    Json(Answer<Value>),
    /// File text content, or a status message showing where bytes were saved.
    File(String),
}

/// Extracts all token-authenticated JSON/file operations under `/api/v1`,
/// marking `allowed` against `caller` security scopes.
pub fn all(document: &Value, caller: &[&str]) -> Vec<Operation> {
    let mut all = Vec::new();
    for (path, item) in document["paths"].as_object().into_iter().flatten() {
        let Some(path) = path.strip_prefix("/api/v1") else {
            continue;
        };
        for (method, spec) in item.as_object().into_iter().flatten() {
            let keys = spec["security"].as_array().into_iter().flatten();
            let asked: Vec<_> = keys.filter_map(|key| key["token"].as_array()).collect();
            let is = |word: &Value| caller.iter().any(|mine| word == mine);
            let allowed = asked.iter().any(|words| words.iter().all(is));
            if !asked.is_empty() {
                all.extend(Operation::new(document, path, method, spec, allowed));
            }
        }
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

pub fn method(name: &str) -> Option<Method> {
    Some(match name {
        "get" => Method::Get,
        "post" => Method::Post,
        "put" => Method::Put,
        "patch" => Method::Patch,
        "delete" => Method::Delete,
        _ => return None,
    })
}

impl Operation {
    /// Returns `None` for unsupported HTTP methods or non-JSON/non-octet-stream
    /// bodies.
    fn new(
        document: &Value,
        path: &str,
        method: &str,
        spec: &Value,
        allowed: bool,
    ) -> Option<Self> {
        let method = self::method(method)?;
        let sent = &spec["requestBody"]["content"];
        let answers = spec["responses"].as_object().into_iter().flatten();
        let good = answers.filter(|(status, _)| status.starts_with('2'));
        let got = good.map(|(_, answer)| &resolve(document, answer)["content"]);
        let got: Vec<_> = got.filter(|content| !content.is_null()).collect();
        let gives_file = got.iter().any(|content| !content[BYTES].is_null());
        let known = |content: &&Value| {
            content.is_null() || !content["application/json"].is_null() || !content[BYTES].is_null()
        };
        if !got.iter().chain([&sent]).all(known) {
            return None;
        }
        let mut properties = Map::new();
        let mut required = Vec::new();
        let mut in_query = Vec::new();
        let parameters = spec["parameters"].as_array().into_iter().flatten();
        for parameter in parameters.map(|one| resolve(document, one)) {
            let name = parameter["name"].as_str()?;
            match parameter["in"].as_str()? {
                "path" => {}
                "query" => in_query.push(name.to_owned()),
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
        Some(Self {
            name: text("operationId").to_owned(),
            about: format!("{}\n{}", text("summary"), text("description"))
                .trim_end()
                .to_owned(),
            method,
            path: path.to_owned(),
            in_query,
            body,
            allowed,
            gives_file,
            schema,
            example,
        })
    }

    pub fn summary(&self) -> String {
        let summary = self.about.split("\n\n").next().unwrap_or_default();
        summary.replace('\n', " ")
    }

    pub fn describe(&self) -> String {
        let (name, about) = (&self.name, &self.about);
        let mut text = format!("{name}: {about}\narguments: {}", json!(self.schema));
        if let Some(example) = &self.example {
            text = format!("{text}\nexample, without what is in the path: {example}");
        }
        text
    }

    pub fn usage(&self) -> String {
        let mut lines = vec![format!("{}: {}", self.name, self.about)];
        let mut example = format!("toposctl call {}", self.name);
        let fields = self.schema["properties"].as_object();
        // `--dry-run` sets it.
        let fields = fields
            .into_iter()
            .flatten()
            .filter(|(name, _)| *name != "dryRun");
        for (name, schema) in fields {
            let needed = self.schema["required"].as_array();
            let needed = needed.is_some_and(|needed| needed.contains(&json!(name)));
            let kinds = schema["type"].as_array().into_iter().flatten();
            let kinds: Vec<_> = kinds
                .chain([&schema["type"]])
                .filter_map(Value::as_str)
                .collect();
            let kind = match (
                schema["enum"].as_array(),
                kinds.iter().find(|kind| **kind != "null"),
            ) {
                (Some(choices), _) => {
                    let choices = choices.iter().filter_map(Value::as_str);
                    format!("One of {}. ", choices.collect::<Vec<_>>().join(", "))
                }
                (None, Some(&("integer" | "number"))) => "A number. ".to_owned(),
                (None, Some(&"boolean")) => "true or false. ".to_owned(),
                (None, Some(&"array")) => {
                    format!("Once for each value. {}", json(&schema["items"]))
                }
                (None, Some(&"object")) => json(schema),
                (None, _) => String::new(),
            };
            let in_query = self.in_query.contains(name);
            if self.path.contains(&format!("{{{name}}}")) || (needed && in_query) {
                example += &shown(name, &schema["example"]);
            }
            let needed = if needed { "Needed. " } else { "" };
            let empties = if kinds.contains(&"null") {
                "`null` empties it. "
            } else {
                ""
            };
            let about = schema["description"].as_str().unwrap_or_default();
            let about = about.replace('\n', " ");
            lines.push(format!("  {name}=  {needed}{kind}{empties}{about}"));
        }
        if self.body == Body::File {
            example += " path=shot.png";
        }
        let body = self.example.iter().filter_map(Value::as_object).flatten();
        for (name, value) in body {
            example += &shown(name, value);
        }
        lines.push(format!("example: {example}"));
        lines.join("\n")
    }

    /// Converts CLI `name=value` pairs to typed JSON using the operation
    /// schema; repeated keys append to array fields unless the value starts
    /// with `[`.
    pub fn arguments(&self, pairs: Vec<(String, String)>) -> Map<String, Value> {
        let mut arguments = Map::new();
        for (name, text) in pairs {
            let schema = &self.schema["properties"][&name];
            if schema["type"] == "array" && !text.starts_with('[') {
                let value = typed(&schema["items"], text);
                let list = arguments.entry(name).or_insert_with(|| json!([]));
                list.as_array_mut()
                    .into_iter()
                    .for_each(|list| list.push(value.clone()));
            } else {
                arguments.insert(name, typed(schema, text));
            }
        }
        arguments
    }

    pub async fn run(
        &self,
        client: &Client,
        mut arguments: Map<String, Value>,
        key: Option<String>,
    ) -> Result<Answered, ClientError> {
        let refuse =
            |why| ClientError::Refused(Problem::new(ProblemType::MalformedRequest, why).into());
        let save_to = arguments.remove("saveTo").filter(|_| self.gives_file);
        let mut call = self.call(arguments).map_err(refuse)?;
        let once = || ONCE.contains(&self.name.as_str());
        call.key = key.or_else(|| once().then(|| same_command(&call, [])));
        if !self.gives_file {
            return client.answer(&call).await.map(Answered::Json);
        }
        let save_to = save_to.as_ref().and_then(Value::as_str).map(Path::new);
        let file = crate::file::fetch(client, &call, save_to).await?;
        Ok(Answered::File(file))
    }

    pub fn guessed(error: &ClientError) -> bool {
        let codes = [ProblemType::ValidationFailed, ProblemType::MalformedRequest];
        matches!(error, ClientError::Refused(problem) if codes.contains(&problem.r#type))
    }

    /// Builds a `Call` from flat arguments, forwarding unknown fields so the
    /// server reports them in validation errors.
    pub fn call(&self, mut arguments: Map<String, Value>) -> Result<Call<Value>, String> {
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

    pub fn can_be_dry(&self) -> bool {
        self.in_query.iter().any(|name| name == "dryRun")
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

fn json(schema: &Value) -> String {
    match schema["properties"].as_object() {
        Some(fields) => {
            let names: Vec<_> = fields.keys().map(String::as_str).collect();
            format!("JSON with {}. ", names.join(", "))
        }
        None if schema["type"] == "object" => "JSON. ".to_owned(),
        None => String::new(),
    }
}

fn shown(name: &str, value: &Value) -> String {
    let quoted = |text: &str| {
        let plain = |c: char| c.is_alphanumeric() || "-_.:/@,+".contains(c);
        if !text.is_empty() && text.chars().all(plain) {
            format!(" {name}={text}")
        } else {
            format!(" {name}='{}'", text.replace('\'', r"'\''"))
        }
    };
    match value {
        Value::Null => String::new(),
        Value::String(text) => quoted(text),
        Value::Array(list) if !list.is_empty() && list.iter().all(Value::is_string) => {
            let texts = list.iter().filter_map(Value::as_str);
            texts.map(quoted).collect()
        }
        other => quoted(&other.to_string()),
    }
}

fn typed(schema: &Value, text: String) -> Value {
    let kinds = &schema["type"];
    let is = |kind: &str| {
        kinds == kind
            || kinds
                .as_array()
                .is_some_and(|all| all.contains(&kind.into()))
    };
    if is("string") && !(is("null") && text == "null") {
        return text.into();
    }
    serde_json::from_str(&text).unwrap_or_else(|_| text.into())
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
