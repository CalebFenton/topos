//! What the operations share: parameters, headers, errors, and the kinds of credentials.

use serde_json::{Map, Value, json};
use topos_api::{
    IDEMPOTENCY_KEY, IDEMPOTENCY_REPLAYED, RelationType, TIME_ZONE, TOPOS_SEQ, TOPOS_WORKSPACE,
};
use utoipa::PartialSchema as _;

/// Name, example and description of each path parameter. `tests/it/contract/seed.rs` seeds the
/// examples.
pub const PATH_PARAMETERS: [(&str, &str, &str); 17] = [
    (
        "comment",
        "0193a7c2-9d14-7c55-8e21-4f0b6a7c8d9e",
        "`id` of the comment, which has no other handle.",
    ),
    (
        "cycle",
        "active",
        "`number` of the cycle in the team, `active`, `next`, or its `id`.",
    ),
    (
        "file",
        "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10",
        "`id` of the file. A name is no reference, because two files may have the same.",
    ),
    (
        "invitation",
        "ben@example.com",
        "Email address that was invited.",
    ),
    (
        "issue",
        "ENG-1",
        "Key such as `ENG-123`, or `id`. A key that the issue had in an earlier team, or under an \
         earlier key of its team, still finds it. The key of a merged issue finds the issue that \
         took it in.",
    ),
    ("label", "bug", "Name of the label, or its `id`."),
    (
        "milestone",
        "Beta",
        "Name of the milestone in the project, or its `id`.",
    ),
    ("other", "ENG-2", "Key or `id` of the other issue."),
    (
        "project",
        "Login rewrite",
        "Name of the project, or its `id`.",
    ),
    (
        "status",
        "In Review",
        "Name of the status in the team, or its `id`.",
    ),
    (
        "team",
        "ENG",
        "Key of the team, an earlier key of it, or its `id`.",
    ),
    (
        "token",
        "claude-code",
        "Name of one of your tokens, its `id`, or `me` for the token that makes the request.",
    ),
    (
        "type",
        "blocked_by",
        "What the first issue is to the other one.",
    ),
    (
        "user",
        "ann",
        "Username, an earlier username, email address, `id`, or `me`.",
    ),
    ("version", "2", "`version` of the text."),
    ("view", "In review", "Name of the view, or its `id`."),
    ("workspace", "acme", "Slug of the workspace."),
];

/// Tags in the order of a table of contents.
pub const TAG_GROUPS: [(&str, &[&str]); 4] = [
    (
        "Issues",
        &[
            "issues",
            "comments",
            "links",
            "files",
            "search",
            "inbox",
            "favorites",
        ],
    ),
    (
        "Planning",
        &[
            "teams",
            "statuses",
            "labels",
            "cycles",
            "projects",
            "milestones",
            "views",
        ],
    ),
    (
        "Workspace",
        &[
            "workspace",
            "users",
            "invitations",
            "tokens",
            "github",
            "changes",
            "service",
        ],
    ),
    (
        "Browser only",
        &["sign-in", "account", "read-marks", "token-creation"],
    ),
];

pub fn reference(kind: &str, name: &str) -> Value {
    json!({ "$ref": format!("#/components/{kind}/{name}") })
}

/// `path_parameter_name` as the name of a component.
pub fn pascal_case(name: &str) -> String {
    let words = name.split(['_', '-']).map(|word| {
        let (first, rest) = word.split_at(1.min(word.len()));
        first.to_uppercase() + rest
    });
    words.collect()
}

pub fn parameters() -> Value {
    let mut all = Map::new();
    for (name, example, about) in PATH_PARAMETERS {
        let schema = match name {
            "type" => json!(RelationType::schema()),
            _ => reference("schemas", "Ref"),
        };
        let parameter = json!({
            "name": name, "in": "path", "required": true, "description": about,
            "schema": schema, "example": example
        });
        all.insert(pascal_case(name), parameter);
    }
    let fields = json!({
        "name": "fields", "in": "query", "required": false, "schema": { "type": "string" },
        "description": "The fields to answer with, separated by commas. In a list, the fields of each item."
    });
    let dry_run = json!({
        "name": "dry_run", "in": "query", "required": false, "schema": { "type": "boolean" },
        "description": "`true` checks the whole write and answers as it would, and saves nothing."
    });
    let key = json!({
        "name": IDEMPOTENCY_KEY, "in": "header", "required": false,
        "schema": { "type": "string", "minLength": 1, "maxLength": 255 },
        "description": "A new key for each write. The same key and request get the first answer again for 24 hours."
    });
    let zone = json!({
        "name": TIME_ZONE, "in": "header", "required": false, "schema": { "type": "string" },
        "example": "Europe/Berlin",
        "description": "IANA time zone in which the days of a filter begin and end. Default: UTC."
    });
    let shared = [
        ("Fields", fields),
        ("DryRun", dry_run),
        ("IdempotencyKey", key),
        ("TimeZone", zone),
    ];
    all.extend(shared.map(|(name, parameter)| (name.to_owned(), parameter)));
    all.into()
}

/// Response headers: the name of the component, the name on the wire, its type and what it says.
const HEADERS: [(&str, &str, &str, &str); 8] = [
    (
        "ToposSeq",
        TOPOS_SEQ,
        "integer",
        "Sequence number of the newest change that the response has. `GET /changes?after=` goes on \
         from it.",
    ),
    (
        "IdempotencyReplayed",
        IDEMPOTENCY_REPLAYED,
        "boolean",
        "`true` when this is the first answer to the same `Idempotency-Key` again.",
    ),
    (
        "RequestId",
        "X-Request-Id",
        "string",
        "Names the request in the log of the server.",
    ),
    (
        "RetryAfter",
        "Retry-After",
        "integer",
        "Seconds to wait before the next request.",
    ),
    (
        "RateLimit",
        "RateLimit",
        "string",
        "`\"default\";r=199;t=1`: `r` requests are left now, and all of them again in `t` seconds.",
    ),
    (
        "RateLimitPolicy",
        "RateLimit-Policy",
        "string",
        "`\"default\";q=200;w=4`: at most `q` requests at once, which come back in `w` seconds. \
         Each token and each browser session has its own.",
    ),
    (
        "Location",
        "Location",
        "string",
        "Path of the new object, by its `id`.",
    ),
    (
        "WwwAuthenticate",
        "WWW-Authenticate",
        "string",
        "`Bearer`: send a token.",
    ),
];

pub fn headers() -> Value {
    let all = HEADERS.map(|(component, _, kind, about)| {
        let header = json!({ "description": about, "schema": { "type": kind } });
        (component.to_owned(), header)
    });
    Value::Object(all.into_iter().collect())
}

/// `headers` of a response, by the names of their components.
pub fn with_headers(names: &[&str]) -> Value {
    let sent = HEADERS.iter().filter(|(name, ..)| names.contains(name));
    let sent = sent.map(|(name, wire, ..)| ((*wire).to_owned(), reference("headers", name)));
    Value::Object(sent.collect())
}

pub const LIMITED: [&str; 2] = ["RateLimit", "RateLimitPolicy"];

/// Status, name of the component, and when an operation answers so.
pub const ERRORS: [(&str, &str, &str); 13] = [
    (
        "400",
        "BadRequest",
        "The request cannot be read: broken JSON, or a header that is missing or malformed.",
    ),
    (
        "401",
        "Unauthorized",
        "No credential, or one that is unknown, expired, or of a person who left. `detail` says \
         how to get one.",
    ),
    (
        "403",
        "Forbidden",
        "The credential is good, and this caller may not do this. `detail` says who may.",
    ),
    (
        "404",
        "NotFound",
        "No object has this handle in the workspace. `candidates` has the handles that are nearest.",
    ),
    (
        "406",
        "NotAcceptable",
        "`Accept` takes none of the media types that the operation answers with.",
    ),
    (
        "409",
        "Conflict",
        "The present state does not allow it. Read the state again, and decide again.",
    ),
    (
        "413",
        "ContentTooLarge",
        "The body is over the limit that `detail` gives, or the files of the workspace are.",
    ),
    (
        "415",
        "UnsupportedMediaType",
        "The body is of another media type than the operation takes.",
    ),
    (
        "416",
        "RangeNotSatisfiable",
        "The file has no such part. `Content-Range` has its size.",
    ),
    (
        "422",
        "UnprocessableContent",
        "Fields are not valid, and the problem names each one; or the `Idempotency-Key` was used \
         for another request.",
    ),
    (
        "429",
        "TooManyRequests",
        "Too many requests. Wait as many seconds as `Retry-After` says.",
    ),
    (
        "500",
        "InternalServerError",
        "A fault in Topos. Send a write again with the same `Idempotency-Key`.",
    ),
    (
        "503",
        "ServiceUnavailable",
        "Topos or its database is not there now. A write may be saved: send it again with the \
         same `Idempotency-Key`.",
    ),
];

pub fn responses() -> Value {
    let all = ERRORS.map(|(status, name, about)| {
        let headers: &[&str] = match status {
            "401" => &["RequestId", "WwwAuthenticate"],
            "429" => &["RequestId", "RetryAfter", LIMITED[0], LIMITED[1]],
            _ => &["RequestId"],
        };
        let response = json!({
            "description": about,
            "headers": with_headers(headers),
            "content": { "application/problem+json": { "schema": reference("schemas", "Problem") } }
        });
        (name.to_owned(), response)
    });
    Value::Object(all.into_iter().collect())
}

pub fn security_schemes() -> Value {
    json!({
        "token": {
            "type": "http", "scheme": "bearer",
            "description": "Of kind `read_only`, `agent` or `person`. An operation that lists `agent` or `person` takes a token of that kind, and one that lists `admin` takes that of an admin."
        },
        "session": {
            "type": "apiKey", "in": "cookie", "name": "__Host-topos_session",
            "description": "The browser's. An operation that lists `admin` takes that of an admin."
        },
        "workspace": {
            "type": "apiKey", "in": "header", "name": TOPOS_WORKSPACE,
            "description": "The slug of the workspace. A token is of one workspace and needs none."
        },
        "github": {
            "type": "apiKey", "in": "header", "name": "X-Hub-Signature-256",
            "description": "GitHub's: `sha256=` and the HMAC of the body with the workspace's secret."
        }
    })
}
