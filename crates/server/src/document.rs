//! Post-processes the `utoipa` OpenAPI document with shared parameters, responses, and security schemes.

use serde_json::{Map, Value, json};
use topos_api::{IDEMPOTENCY_KEY, RelationType, TOPOS_WORKSPACE};
use utoipa::openapi::OpenApi;
use utoipa::{PartialSchema as _, ToSchema as _};

/// Example values for path parameters, seeded in `tests/it/contract/seed.rs`.
const PATH_EXAMPLES: [(&str, &str); 17] = [
    ("comment", "0193a7c2-9d14-7c55-8e21-4f0b6a7c8d9e"),
    ("cycle", "active"),
    ("file", "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10"),
    ("invitation", "ben@example.com"),
    ("issue", "ENG-1"),
    ("label", "bug"),
    ("milestone", "Beta"),
    ("other", "ENG-2"),
    ("project", "Login rewrite"),
    ("status", "In Review"),
    ("team", "ENG"),
    ("token", "claude-code"),
    ("type", "blocked_by"),
    ("user", "ann"),
    ("version", "2"),
    ("view", "In review"),
    ("workspace", "acme"),
];

/// Mutations excluded from `Idempotency-Key` replay because responses contain secrets
/// or post-commit side effects; natural uniqueness prevents duplicates.
const NOT_KEPT: [&str; 3] = ["connect_github", "create_invitations", "create_token"];

/// Mutations without `dry_run`: they do more than write to the database, or answer with a secret.
const NOT_DRY: [&str; 5] = [
    "connect_github",
    "create_invitations",
    "create_token",
    "import",
    "upload_file",
];

pub fn finish(openapi: OpenApi) -> Value {
    let mut document = serde_json::to_value(openapi).expect("the document serializes to JSON");
    add_problem(&mut document["components"]);
    let paths = document["paths"].as_object_mut();
    for (path, item) in paths.into_iter().flatten() {
        for (method, operation) in item.as_object_mut().into_iter().flatten() {
            finish_operation(path, method, operation);
        }
    }
    inline_fields(&mut document);
    document
}

/// Remove internal `/api/v1/sync/` endpoints from the published OpenAPI document.
pub fn publish(mut document: Value) -> Value {
    if let Some(paths) = document["paths"].as_object_mut() {
        paths.retain(|path, _| !path.starts_with("/api/v1/sync/"));
    }
    document
}

fn add_problem(components: &mut Value) {
    let mut schemas = vec![(
        topos_api::Problem::name().into_owned(),
        <topos_api::Problem as utoipa::PartialSchema>::schema(),
    )];
    topos_api::Problem::schemas(&mut schemas);
    for (name, schema) in schemas {
        components["schemas"][name] = json!(schema);
    }
    components["responses"]["Problem"] = json!({
        "description": "The request was refused. Branch on `code`; `detail` says what to do next.",
        "content": { "application/problem+json": {
            "schema": { "$ref": "#/components/schemas/Problem" }
        } }
    });
    components["securitySchemes"]["token"] = json!({
        "type": "http", "scheme": "bearer",
        "description": "Of kind `read_only`, `agent` or `person`. An operation that lists `agent` or `person` takes a token of that kind, and one that lists `admin` takes that of an admin."
    });
    components["securitySchemes"]["session"] = json!({
        "type": "apiKey", "in": "cookie", "name": "__Host-topos_session",
        "description": "The browser's. An operation that lists `admin` takes that of an admin."
    });
    components["securitySchemes"]["workspace"] = json!({
        "type": "apiKey", "in": "header", "name": TOPOS_WORKSPACE,
        "description": "The slug of the workspace. A token is of one workspace and needs none."
    });
    components["securitySchemes"]["github"] = json!({
        "type": "apiKey", "in": "header", "name": "X-Hub-Signature-256",
        "description": "GitHub's: `sha256=` and the HMAC of the body with the workspace's secret."
    });
}

fn finish_operation(path: &str, method: &str, operation: &mut Value) {
    operation["responses"]["default"] = json!({ "$ref": "#/components/responses/Problem" });
    let names = path
        .split('/')
        .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'));
    let mut parameters: Vec<_> = names
        .map(|name| {
            let Some((_, example)) = PATH_EXAMPLES.iter().find(|(known, _)| *known == name) else {
                panic!("{path}: PATH_EXAMPLES in document.rs has no `{name}`");
            };
            let schema = match name {
                "type" => json!(RelationType::schema()),
                _ => json!({ "$ref": "#/components/schemas/Ref" }),
            };
            json!({
                "name": name, "in": "path", "required": true, "example": example, "schema": schema
            })
        })
        .collect();
    if let Some(own) = operation["parameters"].as_array_mut() {
        parameters.append(own);
    }
    // Operations outside a workspace declare their own security and omit workspace params.
    if let Some(callers) = callers(method, &operation["security"]) {
        operation["security"] = callers;
        parameters.push(json!({
            "name": "fields", "in": "query", "required": false, "schema": { "type": "string" },
            "description": "The fields to answer with, separated by commas. In a list, the fields of each item."
        }));
        let name = operation["operationId"].as_str().unwrap_or_default();
        if method != "get" && !NOT_DRY.contains(&name) {
            parameters.push(json!({
                "name": "dry_run", "in": "query", "required": false, "schema": { "type": "boolean" },
                "description": "`true` checks the whole write and answers as it would, and saves nothing."
            }));
        }
        if method != "get" && !NOT_KEPT.contains(&name) {
            parameters.push(json!({
                "name": IDEMPOTENCY_KEY, "in": "header", "required": false,
                "schema": { "type": "string", "minLength": 1, "maxLength": 255 },
                "description": "A new key for each write. The same key and request get the first answer again for 24 hours."
            }));
        }
    }
    operation["parameters"] = parameters.into();
}

/// Expand shorthand handler security (`person`, `admin`, `browser`) to OpenAPI security objects.
///
/// Entries are OR'd; scopes within an entry are AND'd. Handlers outside a workspace return `None`.
fn callers(method: &str, named: &Value) -> Option<Value> {
    let session = |roles: &[&str]| json!({ "session": roles, "workspace": [] });
    let named = named[0].as_object().map(|only| only.keys().next());
    Some(match named {
        None if method == "get" => json!([{ "token": [] }, session(&[])]),
        None => json!([{ "token": ["agent"] }, { "token": ["person"] }, session(&[])]),
        Some(Some(name)) if name == "person" => json!([{ "token": ["person"] }, session(&[])]),
        Some(Some(name)) if name == "admin" => {
            json!([{ "token": ["person", "admin"] }, session(&["admin"])])
        }
        Some(Some(name)) if name == "browser" => json!([session(&[])]),
        Some(_) => return None,
    })
}

/// Replace `$ref`s to `Field_*` wrappers with their inner schemas (`required` conveys optionality).
fn inline_fields(document: &mut Value) {
    let Some(schemas) = document["components"]["schemas"].as_object_mut() else {
        return;
    };
    let names: Vec<_> = schemas
        .keys()
        .filter(|n| n.starts_with("Field_"))
        .cloned()
        .collect();
    let fields: Map<String, Value> = names
        .into_iter()
        .filter_map(|name| {
            let schema = schemas.remove(&name)?;
            Some((format!("#/components/schemas/{name}"), schema))
        })
        .collect();
    inline(document, &fields);
}

fn inline(value: &mut Value, fields: &Map<String, Value>) {
    if let Some(schema) = value["$ref"].as_str().and_then(|name| fields.get(name)) {
        let description = value.get("description").cloned();
        *value = schema.clone();
        if let Some(description) = description {
            value["description"] = description;
        }
    }
    match value {
        Value::Object(members) => members.values_mut().for_each(|v| inline(v, fields)),
        Value::Array(items) => items.iter_mut().for_each(|v| inline(v, fields)),
        _ => {}
    }
}
