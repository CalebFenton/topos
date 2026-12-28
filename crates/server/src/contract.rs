//! Validates requests against the published OpenAPI document so schema and enforcement match.

use std::collections::HashMap;

use axum::http::Method;
use jsonschema::Validator;
use jsonschema::error::{TypeKind, ValidationErrorKind};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use topos_api::{FieldCode, FieldViolation, IDEMPOTENCY_KEY, Problem, ProblemType, SignInCode};

use crate::document::{Location, location, resolve};

pub struct Contract {
    document: Value,
    operations: HashMap<(Method, String), Operation>,
}

pub struct Operation {
    id: String,
    body: Option<Validator>,
    query: Validator,
    /// Query parameters with integer schemas, parsed from URL strings before validation.
    numbers: Vec<String>,
    /// The same for boolean schemas.
    booleans: Vec<String>,
    success: u16,
    /// Media types of the answer; empty when it has no body.
    media_types: Vec<String>,
    /// Where what it creates is.
    location: Option<Location>,
    replays: bool,
    /// Response object (or list-item) field schemas for `fields` selection and read-only hints.
    fields: Map<String, Value>,
}

/// What the query string of a request says.
pub struct Query {
    /// The operation's own parameters.
    pub input: Value,
    pub fields: Fields,
    pub dry_run: bool,
}

impl Contract {
    pub fn new(document: Value) -> Self {
        let mut operations = HashMap::new();
        for (path, item) in document["paths"].as_object().into_iter().flatten() {
            for (method, operation) in item.as_object().into_iter().flatten() {
                let method = method
                    .to_uppercase()
                    .parse()
                    .expect("the document has methods");
                let operation = Operation::new(&document, path, operation);
                operations.insert((method, path.clone()), operation);
            }
        }
        Self {
            document: crate::document::publish(document),
            operations,
        }
    }

    pub fn document(&self) -> &Value {
        &self.document
    }

    pub fn operation(&self, method: &Method, route: &str) -> &Operation {
        self.find(method, route)
            .expect("every route is in the document")
    }

    /// `None` for a method that the route does not have.
    pub fn find(&self, method: &Method, route: &str) -> Option<&Operation> {
        let method = if method == Method::HEAD {
            &Method::GET
        } else {
            method
        };
        self.operations.get(&(method.clone(), route.to_owned()))
    }
}

impl Operation {
    fn new(document: &Value, path: &str, operation: &Value) -> Self {
        let validator = |mut schema: Value| {
            schema["components"] = document["components"].clone();
            jsonschema::options()
                .should_validate_formats(true)
                .build(&schema)
                .expect("the document has valid schemas")
        };
        let mut query = json!({ "type": "object", "properties": {}, "required": [],
                                "additionalProperties": false });
        let (mut numbers, mut booleans) = (Vec::new(), Vec::new());
        let parameters = operation["parameters"].as_array().into_iter().flatten();
        let parameters: Vec<_> = parameters.map(|one| resolve(document, one)).collect();
        for parameter in parameters.iter().filter(|one| one["in"] == "query") {
            let name = parameter["name"].as_str().expect("a parameter has a name");
            let schema = &parameter["schema"];
            if schema["type"].to_string().contains("integer") {
                numbers.push(name.to_owned());
            }
            if schema["type"].to_string().contains("boolean") {
                booleans.push(name.to_owned());
            }
            query["properties"][name] = schema.clone();
            if parameter["required"] == true {
                query["required"]
                    .as_array_mut()
                    .expect("made above")
                    .push(json!(name));
            }
        }
        let replays = parameters.iter().any(|one| one["name"] == IDEMPOTENCY_KEY);
        let body = &operation["requestBody"]["content"]["application/json"]["schema"];
        let (success, answer) = operation["responses"]
            .as_object()
            .into_iter()
            .flatten()
            .find(|(status, _)| status.starts_with('2'))
            .expect("every operation documents its success");
        let content = &resolve(document, answer)["content"];
        let media_types = content.as_object().into_iter().flatten();
        let media_types = media_types.map(|(name, _)| name.clone()).collect();
        let answer = &content["application/json"]["schema"];
        let id = operation["operationId"].as_str();
        Self {
            id: id.expect("every operation has an ID").to_owned(),
            body: (!body.is_null()).then(|| validator(body.clone())),
            query: validator(query),
            numbers,
            booleans,
            success: success.parse().expect("a status is a number"),
            media_types,
            location: location(&document["paths"], path).filter(|_| success == "201"),
            replays,
            fields: answer_fields(document, answer),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn takes_body(&self) -> bool {
        self.body.is_some()
    }

    pub fn success(&self) -> u16 {
        self.success
    }

    pub fn replays(&self) -> bool {
        self.replays
    }

    pub fn location(&self) -> Option<&Location> {
        self.location.as_ref()
    }

    /// Whether an `Accept` header takes a media type of the answer. An answer without a body suits
    /// every header.
    pub fn check_accept(&self, accept: &str) -> Result<(), Problem> {
        let takes = |media_type: &String| accepts(accept, media_type);
        if accept.trim().is_empty()
            || self.media_types.is_empty()
            || self.media_types.iter().any(takes)
        {
            return Ok(());
        }
        let detail = format!(
            "This operation answers with {}, and `Accept` takes none of it. Leave the header out.",
            self.media_types.join(", ")
        );
        Err(Problem::new(ProblemType::NotAcceptable, detail))
    }

    pub fn query(&self, text: &str) -> Result<Query, Problem> {
        let malformed =
            |_| Problem::new(ProblemType::MalformedRequest, "The query cannot be read.");
        let pairs: Vec<(String, String)> = serde_urlencoded::from_str(text).map_err(malformed)?;
        let mut query = Map::new();
        let mut errors = Vec::new();
        for (name, text) in pairs {
            let value = match (text.parse::<i64>(), text.parse::<bool>()) {
                (Ok(number), _) if self.numbers.contains(&name) => number.into(),
                (_, Ok(yes)) if self.booleans.contains(&name) => yes.into(),
                _ => Value::String(text),
            };
            if query.contains_key(&name) {
                let message = "Send it once.";
                errors.push(FieldViolation::new(name, FieldCode::InvalidValue, message));
            } else {
                query.insert(name, value);
            }
        }
        let mut input = Value::Object(query);
        errors.extend(self.check(&self.query, &input));
        find_nul(&input, String::new(), &mut errors);
        if !errors.is_empty() {
            return Err(Problem::invalid(errors));
        }
        let mut take = |name| input.as_object_mut().and_then(|query| query.remove(name));
        let (fields, dry_run) = (take("fields"), take("dryRun"));
        Ok(Query {
            input,
            fields: self.chosen(fields.as_ref())?,
            dry_run: dry_run == Some(Value::Bool(true)),
        })
    }

    fn chosen(&self, fields: Option<&Value>) -> Result<Fields, Problem> {
        let Some(names) = fields.and_then(Value::as_str) else {
            return Ok(Fields(None));
        };
        let names: Vec<_> = names
            .split(',')
            .map(|name| name.trim().to_owned())
            .collect();
        let errors: Vec<_> = names
            .iter()
            .filter(|name| !self.fields.contains_key(*name))
            .map(|name| FieldViolation {
                allowed: self.fields.keys().cloned().collect(),
                ..FieldViolation::new(
                    "fields",
                    FieldCode::InvalidValue,
                    format!("The answer has no field \"{name}\"."),
                )
            })
            .collect();
        if errors.is_empty() {
            Ok(Fields(Some(names)))
        } else {
            Err(Problem::invalid(errors))
        }
    }

    pub fn decode_body<T: DeserializeOwned>(&self, body: &[u8]) -> Result<T, Problem> {
        let validator = self.body.as_ref().expect("the operation takes a body");
        let value: Value = serde_json::from_slice(body).map_err(|error| {
            Problem::new(
                ProblemType::MalformedRequest,
                format!("The body is not JSON: {error}."),
            )
        })?;
        let mut errors: Vec<_> = self.check(validator, &value).collect();
        find_nul(&value, String::new(), &mut errors);
        if !errors.is_empty() {
            return Err(Problem::invalid(errors));
        }
        // Deserialize from raw bytes so duplicate JSON keys are not collapsed in `Value`.
        let mut json = serde_json::Deserializer::from_slice(body);
        serde_path_to_error::deserialize(&mut json).map_err(|error| wrong_value(&error))
    }

    fn check(&self, validator: &Validator, value: &Value) -> impl Iterator<Item = FieldViolation> {
        let errors: Vec<_> = validator.iter_errors(value).collect();
        errors
            .into_iter()
            .flat_map(|error| self.explain(&field_name(error.instance_path().as_str()), &error))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn explain(&self, field: &str, error: &jsonschema::ValidationError<'_>) -> Vec<FieldViolation> {
        let one = |code, message: String| vec![FieldViolation::new(field, code, message)];
        let within = |name: &str| match field {
            "" => name.to_owned(),
            field => format!("{field}.{name}"),
        };
        match error.kind() {
            ValidationErrorKind::Required { property } => {
                let name = within(property.as_str().unwrap_or_default());
                vec![FieldViolation::new(
                    name,
                    FieldCode::Required,
                    "It is missing.",
                )]
            }
            ValidationErrorKind::AdditionalProperties { unexpected } => unexpected
                .iter()
                .map(|name| self.unexpected(within(name), name))
                .collect(),
            ValidationErrorKind::Enum { options } => vec![FieldViolation {
                allowed: options
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(as_text)
                    .collect(),
                ..FieldViolation::new(
                    field,
                    FieldCode::InvalidValue,
                    "It is not one of the choices.",
                )
            }],
            ValidationErrorKind::MaxLength { limit } => one(
                FieldCode::TooLong,
                format!("It is longer than {limit} characters."),
            ),
            // For nullable fields, report errors from the non-null schema branch.
            ValidationErrorKind::OneOfNotValid { context }
            | ValidationErrorKind::AnyOf { context } => context
                .iter()
                .filter(|branch| !branch.iter().any(only_null))
                .flatten()
                .flat_map(|error| self.explain(&field_name(error.instance_path().as_str()), error))
                .collect(),
            _ if error.instance().is_null() => {
                one(FieldCode::InvalidValue, "It cannot be null.".to_owned())
            }
            ValidationErrorKind::Format { format } => {
                one(FieldCode::InvalidValue, format!("It must be a {format}."))
            }
            // People type this one; the others are for programs, which can read a pattern.
            ValidationErrorKind::Pattern { pattern } if pattern == SignInCode::PATTERN => one(
                FieldCode::InvalidValue,
                "Enter the 8-digit code.".to_owned(),
            ),
            ValidationErrorKind::Pattern { pattern } => one(
                FieldCode::InvalidValue,
                format!("It does not match {pattern}"),
            ),
            // Avoid jsonschema's default message, which echoes the full value.
            ValidationErrorKind::Type { kind } => one(
                FieldCode::InvalidValue,
                format!("It must be {}.", type_name(kind)),
            ),
            _ => one(FieldCode::InvalidValue, error.masked_with("It").to_string()),
        }
    }

    fn unexpected(&self, field: String, name: &str) -> FieldViolation {
        let Some(schema) = self.fields.get(name) else {
            let message = "Topos does not know this field.";
            return FieldViolation::new(field, FieldCode::UnknownField, message);
        };
        let about = schema["description"].as_str().unwrap_or_default();
        let message = format!("A request cannot set it. {about}");
        FieldViolation::new(field, FieldCode::ReadOnly, message.trim_end())
    }
}

pub fn decode_query<T: DeserializeOwned>(query: Value) -> Result<T, Problem> {
    serde_path_to_error::deserialize(query).map_err(|error| wrong_value(&error))
}

pub struct Fields(Option<Vec<String>>);

impl Fields {
    pub fn chosen(&self) -> bool {
        self.0.is_some()
    }

    /// Retain selected fields, or omit `leave_out` from list items when no fields are chosen.
    pub fn pick(&self, mut body: Value, leave_out: &[&str]) -> Value {
        let keep = |name: &String| match &self.0 {
            Some(chosen) => chosen.contains(name),
            None => !leave_out.contains(&name.as_str()),
        };
        match body.get_mut("items").and_then(Value::as_array_mut) {
            Some(items) => {
                for item in items.iter_mut().filter_map(Value::as_object_mut) {
                    item.retain(|name, _| keep(name));
                }
            }
            None if self.chosen() => {
                if let Some(object) = body.as_object_mut() {
                    object.retain(|name, _| keep(name));
                }
            }
            None => {}
        }
        body
    }
}

fn answer_fields(document: &Value, schema: &Value) -> Map<String, Value> {
    let schema = resolve(document, schema);
    let items = &schema["properties"]["items"]["items"];
    let object = if items.is_null() {
        schema
    } else {
        resolve(document, items)
    };
    let mut fields = Map::new();
    // Composed schemas put inherited fields under `allOf`.
    for part in object["allOf"].as_array().into_iter().flatten() {
        fields.extend(answer_fields(document, part));
    }
    let own = object["properties"].as_object();
    fields.extend(own.cloned().unwrap_or_default());
    fields
}

/// RFC 9110: of the ranges that match, the most specific one decides.
fn accepts(accept: &str, media_type: &str) -> bool {
    let matching = accept.split(',').filter_map(|range| {
        let mut parts = range.split(';').map(str::trim);
        let range = parts.next()?;
        let precision = if range.eq_ignore_ascii_case(media_type) {
            2
        } else if range == "*/*" {
            0
        } else {
            let (kind, _) = media_type.split_once('/')?;
            range
                .strip_suffix("/*")
                .filter(|range| range.eq_ignore_ascii_case(kind))?;
            1
        };
        let quality = parts.find_map(|part| part.strip_prefix("q=")?.parse::<f32>().ok());
        Some((precision, quality.unwrap_or(1.0)))
    });
    matching
        .max_by_key(|(precision, _)| *precision)
        .is_some_and(|(_, quality)| quality > 0.0)
}

fn only_null(error: &jsonschema::ValidationError<'_>) -> bool {
    matches!(error.kind(), ValidationErrorKind::Type { kind } if type_name(kind) == "null")
}

fn type_name(kind: &TypeKind) -> String {
    match kind {
        TypeKind::Single(name) => name.to_string(),
        TypeKind::Multiple(names) => names
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>()
            .join(" or "),
    }
}

fn as_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// Convert a JSON Pointer (`/issues/3/status`) to `issues[3].status`.
fn field_name(pointer: &str) -> String {
    let mut name = String::new();
    for part in pointer.split('/').skip(1) {
        let part = part.replace("~1", "/").replace("~0", "~");
        if part.bytes().all(|b| b.is_ascii_digit()) && !part.is_empty() {
            name = format!("{name}[{part}]");
        } else if name.is_empty() {
            name = part;
        } else {
            name = format!("{name}.{part}");
        }
    }
    name
}

fn wrong_value<E: std::fmt::Display>(error: &serde_path_to_error::Error<E>) -> Problem {
    let field = match error.path().to_string() {
        root if root == "." => String::new(),
        path => path,
    };
    // Strip serde_json's trailing " at line ..." suffix.
    let message = error.inner().to_string();
    let message = message.split(" at line ").next().unwrap_or_default();
    Problem::invalid(vec![FieldViolation::new(
        field,
        FieldCode::InvalidValue,
        message,
    )])
}

/// Reject NUL bytes because Postgres text columns cannot store them.
fn find_nul(value: &Value, field: String, errors: &mut Vec<FieldViolation>) {
    match value {
        Value::String(text) if text.contains('\0') => {
            let message = "Text cannot hold a NUL character.";
            errors.push(FieldViolation::new(field, FieldCode::InvalidValue, message));
        }
        Value::Array(items) => {
            for (place, item) in items.iter().enumerate() {
                find_nul(item, format!("{field}[{place}]"), errors);
            }
        }
        Value::Object(members) => {
            for (name, member) in members {
                let dot = if field.is_empty() { "" } else { "." };
                find_nul(member, format!("{field}{dot}{name}"), errors);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::accepts;

    #[test]
    fn the_most_specific_range_of_an_accept_header_decides() {
        for (accept, expected) in [
            ("application/json", true),
            ("Application/JSON; charset=utf-8", true),
            ("text/html, */*;q=0.1", true),
            ("application/*", true),
            ("text/html, application/xml;q=0.9", false),
            ("*/*, application/json;q=0", false),
            ("application/json;q=0.5, application/*;q=0", true),
            ("application/jsonp", false),
            ("json", false),
        ] {
            assert_eq!(accepts(accept, "application/json"), expected, "{accept}");
        }
    }
}
