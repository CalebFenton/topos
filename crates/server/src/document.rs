//! Completes the OpenAPI document that `utoipa` makes from the handlers: what many operations share
//! is a component, and the errors of each operation follow from what is known of its route.

mod components;
mod schemas;

use serde_json::{Value, json};
use topos_api::ProblemType;
use utoipa::openapi::OpenApi;

use self::components::{
    ERRORS, LIMITED, PATH_PARAMETERS, TAG_GROUPS, pascal_case, reference, with_headers,
};

/// Mutations excluded from `Idempotency-Key` replay because responses contain secrets
/// or post-commit side effects (natural uniqueness prevents duplicates), or because they write no
/// row of a workspace.
const NOT_KEPT: [&str; 4] = [
    "connectGitHub",
    "createInvitations",
    "createToken",
    "recordTelemetry",
];

/// Mutations without `dryRun`: they do more than write to the database, or answer with a secret.
const NOT_DRY: [&str; 5] = [
    "connectGitHub",
    "createInvitations",
    "createToken",
    "recordTelemetry",
    "uploadFile",
];

/// Of an operation: the `type` of each conflict (`409`) that it can answer with. A handler writes
/// `name-taken`, and the document has `/problems/name-taken`.
const PROBLEMS: &str = "x-problem-types";

pub const BYTES: &str = "application/octet-stream";

pub fn finish(openapi: OpenApi) -> Value {
    let mut document = serde_json::to_value(openapi).expect("the document serializes to JSON");
    // Before the other schemas, because `Problem` is in no handler.
    schemas::add_problem(&mut document["components"]["schemas"]);
    schemas::name_type_arguments(&mut document);
    schemas::hide_unknown(&mut document["components"]["schemas"]);
    schemas::require_what_is_always_sent(&mut document);
    let components = &mut document["components"];
    components["parameters"] = components::parameters();
    components["headers"] = components::headers();
    components["responses"] = components::responses();
    components["securitySchemes"] = components::security_schemes();
    let groups = TAG_GROUPS.map(|(name, tags)| json!({ "name": name, "tags": tags }));
    document["x-tagGroups"] = groups.to_vec().into();
    let paths = document["paths"].clone();
    for (path, item) in document["paths"].as_object_mut().into_iter().flatten() {
        for (method, operation) in item.as_object_mut().into_iter().flatten() {
            finish_operation(path, method, operation, &paths);
        }
    }
    document
}

/// Remove what only the page of Topos calls from the published OpenAPI document.
pub fn publish(mut document: Value) -> Value {
    if let Some(paths) = document["paths"].as_object_mut() {
        paths.retain(|path, _| !path.starts_with("/api/v1/sync/") && path != "/api/v1/telemetry");
    }
    document
}

/// `$ref` or the value itself, wherever the document may have either.
pub fn resolve<'a>(document: &'a Value, value: &'a Value) -> &'a Value {
    match value["$ref"].as_str() {
        Some(name) => name
            .strip_prefix('#')
            .and_then(|pointer| document.pointer(pointer))
            .unwrap_or_else(|| panic!("{name} points at nothing")),
        None => value,
    }
}

/// Who may call an operation, which decides most of the errors that it can answer with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Asks for no credential and looks at nothing in the request: a probe, or the document.
    Open,
    /// Asks for no credential, and limits each address.
    Anonymous,
    /// Asks for a browser session outside a workspace.
    Session,
    Signature,
    Workspace,
}

impl Access {
    fn of(operation: &Value, method: &str) -> Self {
        if callers(method, &operation["security"]).is_some() {
            return Self::Workspace;
        }
        let scheme = operation["security"][0].as_object();
        match scheme
            .and_then(|scheme| scheme.keys().next())
            .map(String::as_str)
        {
            Some("github") => Self::Signature,
            Some(_) => Self::Session,
            None if operation["requestBody"].is_null() => Self::Open,
            None => Self::Anonymous,
        }
    }

    fn is_limited(self) -> bool {
        matches!(self, Self::Anonymous | Self::Session | Self::Workspace)
    }
}

fn finish_operation(path: &str, method: &str, operation: &mut Value, paths: &Value) {
    let access = Access::of(operation, method);
    if let Some(callers) = callers(method, &operation["security"]) {
        operation["security"] = callers;
    }
    let id = operation["operationId"].as_str().unwrap_or_default();
    let is_write = access == Access::Workspace && method != "get";
    let is_dry = is_write && !NOT_DRY.contains(&id);
    let is_kept = is_write && !NOT_KEPT.contains(&id);
    share_parameters(path, operation, |name| match name {
        "Fields" => access == Access::Workspace,
        "DryRun" => is_dry,
        _ => is_kept,
    });
    // Its schema says that a byte is a number in a list.
    let request = operation.pointer_mut("/requestBody/content");
    if let Some(media) = request.and_then(|content| content.get_mut(BYTES)) {
        *media = json!({ "schema": {} });
    }

    let mut headers = vec!["RequestId"];
    if access.is_limited() {
        headers.extend(LIMITED);
    }
    if access == Access::Workspace {
        headers.push("ToposSeq");
    }
    if is_kept {
        headers.push("IdempotencyReplayed");
    }
    let is_one = location(paths, path).is_some() && method == "post";
    if is_one {
        headers.push("Location");
    }
    for response in operation["responses"].as_object_mut().into_iter().flatten() {
        describe_success(response, method, is_one, &headers);
    }
    if operation.get(PROBLEMS).is_some() {
        name_conflicts(path, operation);
    }
    add_errors(path, operation, access);
}

/// Refer to the parameters that many operations take. `takes` says it of those that the kind of
/// operation decides.
fn share_parameters(path: &str, operation: &mut Value, takes: impl Fn(&str) -> bool) {
    let mut parameters = Vec::new();
    for name in path_parameters(path) {
        let known = PATH_PARAMETERS.iter().any(|(known, ..)| *known == name);
        assert!(known, "{path}: PATH_PARAMETERS has no `{name}`");
        parameters.push(reference("parameters", &pascal_case(name)));
    }
    let own = operation["parameters"].as_array_mut();
    let own = own.map_or_default(std::mem::take);
    // A filter is the one place where a request names days.
    let has_days = own.iter().any(|parameter| parameter["name"] == "filter");
    parameters.extend(own);
    let shared = ["Fields", "DryRun", "IdempotencyKey"];
    let shared = shared.into_iter().filter(|name| takes(name));
    let shared = shared.chain(has_days.then_some("TimeZone"));
    parameters.extend(shared.map(|name| reference("parameters", name)));
    operation["parameters"] = parameters.into();
}

fn path_parameters(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
        .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'))
}

fn describe_success(
    (status, response): (&String, &mut Value),
    method: &str,
    is_one: bool,
    headers: &[&str],
) {
    let content = response.get_mut("content").and_then(Value::as_object_mut);
    for (media, schema) in content.into_iter().flatten() {
        if media != "application/json" {
            *schema = json!({ "schema": {} });
        }
    }
    response["headers"] = with_headers(headers);
    if response["description"].as_str().is_none_or(str::is_empty) {
        let schema = response["content"]["application/json"]["schema"]["$ref"].as_str();
        let schema = schema.and_then(|name| name.rsplit('/').next());
        response["description"] = match (schema, status.as_str()) {
            (Some(schema), "201") if is_one => format!("The new `{schema}`."),
            (Some(schema), _) if method == "get" => format!("`{schema}`."),
            (Some(schema), _) => format!("`{schema}`, as it is after the write."),
            (None, _) => "It is done, and there is nothing to say.".to_owned(),
        }
        .into();
    }
}

fn add_errors(path: &str, operation: &mut Value, access: Access) {
    let errors = ERRORS.into_iter();
    let errors: Vec<_> = errors
        .filter(|(status, _)| can_answer(status, path, operation, access))
        .collect();
    for (status, name) in errors {
        let mut response = reference("responses", name);
        if status == "409" {
            let types = operation[PROBLEMS].as_array().into_iter().flatten();
            let types = types.filter_map(|name| Some(format!("`{}`", name.as_str()?)));
            let types = types.collect::<Vec<_>>().join(", ");
            response["description"] =
                format!("The present state does not allow it: {types}.").into();
        }
        operation["responses"][status] = response;
    }
}

/// Write each conflict of the handler as the `type` that it has in a problem.
fn name_conflicts(path: &str, operation: &mut Value) {
    for name in operation[PROBLEMS].as_array_mut().into_iter().flatten() {
        *name = format!("/problems/{}", name.as_str().unwrap_or_default()).into();
        let known = serde_json::from_value::<ProblemType>(name.clone());
        let is_conflict = known.is_ok_and(|known| known.status() == 409);
        assert!(is_conflict, "{path}: {name} is no conflict");
    }
}

/// The errors follow from who may call an operation, and from what it takes and answers with.
fn can_answer(status: &str, path: &str, operation: &Value, access: Access) -> bool {
    use Access::{Open, Session, Signature, Workspace};
    match status {
        "400" | "422" => access != Open,
        "401" => matches!(access, Session | Signature | Workspace),
        "403" => matches!(access, Session | Workspace),
        // An unknown workspace answers GitHub as a wrong signature does.
        "404" => path.contains('{') && access != Signature,
        "406" => {
            let mut responses = operation["responses"].as_object().into_iter().flatten();
            responses.any(|(_, response)| !response["content"].is_null())
        }
        "409" => !operation[PROBLEMS].is_null(),
        "413" | "415" => !operation["requestBody"].is_null(),
        "416" => !operation["responses"]["206"].is_null(),
        "429" => access.is_limited(),
        "500" => true,
        // These two answer without the database.
        "503" => path != "/health" && !path.ends_with("/openapi.json"),
        _ => false,
    }
}

/// Where the object is that an operation creates: where another operation reads one with the same
/// schema. `None` when it creates none, or several.
pub fn location(paths: &Value, path: &str) -> Option<Location> {
    let schema = |operation: &Value, status: &str| {
        let content = &operation["responses"][status]["content"];
        content["application/json"]["schema"]["$ref"]
            .as_str()
            .map(str::to_owned)
    };
    let created = schema(&paths[path]["post"], "201")?;
    let mut all = paths.as_object()?.iter();
    let collection = all.find_map(|(other, item)| {
        let (collection, id) = other.rsplit_once('/')?;
        let is_one = id.starts_with('{') && schema(&item["get"], "200")? == created;
        is_one.then_some(collection)
    })?;
    Some(if collection == path {
        Location::Below
    } else {
        Location::In(collection.to_owned())
    })
}

#[derive(Clone, Debug)]
pub enum Location {
    Below,
    In(String),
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

pub fn operations(paths: &Value) -> impl Iterator<Item = &Value> {
    let items = paths.as_object().into_iter().flatten();
    items.flat_map(|(_, item)| item.as_object().into_iter().flatten().map(|(_, one)| one))
}
