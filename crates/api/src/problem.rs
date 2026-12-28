use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

/// RFC 9457 problem document, the body of every 4xx and 5xx response. Branch on `type`; `detail`
/// says what to do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Problem {
    pub r#type: ProblemType,
    pub title: String,
    pub status: u16,
    pub detail: String,
    /// Matches `X-Request-Id` and the request log of the server.
    pub request_id: Uuid,
    /// The nearest handles, when a handle in the path finds nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    /// Each field that is not valid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<FieldViolation>,
    /// Handle of the object that is in the way, or its `id` when it has no handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = String, required = false))]
    pub existing: Option<String>,
    /// The present values of the fields that are not as the request expects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Object, required = false))]
    pub current: Option<Map<String, Value>>,
    /// Seconds to wait, as in `Retry-After`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = u64, required = false))]
    pub retry_after: Option<u64>,
    /// How many objects are in the way, or how often `old` of a text edit occurs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = u64, required = false))]
    pub count: Option<usize>,
    /// How many more are in the trash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = u64, required = false))]
    pub trashed_count: Option<usize>,
    /// Keys of the issues in a loop. The first is also the last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<String>,
    /// Place of the entry in `descriptionEdits`, from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = u64, required = false))]
    pub entry: Option<usize>,
    /// Key of the issue that stops a batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = String, required = false))]
    pub issue: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct FieldViolation {
    /// Path of the field, such as `status` or `issues[3].status`; empty for the whole body.
    pub field: String,
    pub code: FieldCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed: Vec<String>,
}

/// Forward-compatible response enum: a name that this version does not know reads as `Unknown`,
/// from a newer server, and from a database that a newer server wrote.
macro_rules! open_enum {
    ($(#[$doc:meta])* $name:ident { $($(#[$variant_doc:meta])* $variant:ident,)+ }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        #[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
        pub enum $name {
            $($(#[$variant_doc])* $variant,)+
            #[serde(other)]
            Unknown,
        }

        // Not `derive(sqlx::Type)`, which refuses a row with an unknown name.
        #[cfg(feature = "sqlx")]
        const _: () = {
            use sqlx::encode::IsNull;
            use sqlx::error::BoxDynError;
            use sqlx::postgres::{PgArgumentBuffer, PgHasArrayType, PgTypeInfo, PgValueRef};
            use sqlx::{Decode, Encode, Postgres, Type};

            impl Type<Postgres> for $name {
                fn type_info() -> PgTypeInfo {
                    <str as Type<Postgres>>::type_info()
                }

                fn compatible(of: &PgTypeInfo) -> bool {
                    <str as Type<Postgres>>::compatible(of)
                }
            }

            impl PgHasArrayType for $name {
                fn array_type_info() -> PgTypeInfo {
                    <&str as PgHasArrayType>::array_type_info()
                }
            }

            impl Encode<'_, Postgres> for $name {
                fn encode_by_ref(&self, buffer: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
                    Encode::<Postgres>::encode(crate::problem::name_of(*self), buffer)
                }
            }

            impl<'r> Decode<'r, Postgres> for $name {
                fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
                    use serde::de::value::{Error, StrDeserializer};
                    let name = <&str as Decode<Postgres>>::decode(value)?;
                    Ok(Self::deserialize(StrDeserializer::<Error>::new(name))?)
                }
            }
        };
    };
}
pub(crate) use open_enum;

/// The catalog of problems: name, status, `type`, `title`, and when it occurs.
macro_rules! catalog {
    ($($name:ident $status:literal $type:literal $title:literal $about:literal)+) => {
        /// Says what went wrong, and so what to do next. Types may be added: treat one that you do
        /// not know as its `status` says.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
        pub enum ProblemType {
            $(#[serde(rename = $type)] $name,)+
            /// From a newer server.
            #[serde(other)]
            Unknown,
        }

        impl ProblemType {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];

            pub const fn status(self) -> u16 {
                match self {
                    $(Self::$name => $status,)+
                    Self::Unknown => 500,
                }
            }

            pub const fn title(self) -> &'static str {
                match self {
                    $(Self::$name => $title,)+
                    Self::Unknown => "A fault in Topos",
                }
            }

            /// When it occurs, and which fields of `Problem` it has.
            pub const fn about(self) -> &'static str {
                match self {
                    $(Self::$name => $about,)+
                    Self::Unknown => "",
                }
            }
        }
    };
}

catalog! {
    MalformedRequest 400 "/problems/malformed-request" "The request cannot be read"
        "Broken JSON, or a header that is missing or malformed."
    Unauthenticated 401 "/problems/unauthenticated" "The request has no valid credential"
        "No credential, or one that is unknown, expired, or of a person who left."
    Forbidden 403 "/problems/forbidden" "This caller may not do this"
        "The role or the kind of the token is not enough, only a browser may do it, or the \
         workspace is another."
    NotFound 404 "/problems/not-found" "Not found"
        "No such path, or no such object in this workspace. `candidates` has the nearest handles."
    MethodNotAllowed 405 "/problems/method-not-allowed" "The path does not take this method"
        "`Allow` has the methods that it takes."
    NotAcceptable 406 "/problems/not-acceptable" "No answer of a type that the request accepts"
        "`Accept` takes none of the media types of the operation."
    NameTaken 409 "/problems/name-taken" "The name is in use"
        "Another object has this name, key, username, or issue number. `existing` names it."
    IdTaken 409 "/problems/id-taken" "The id is in use"
        "Another object has the `id` that the client chose."
    Cycle 409 "/problems/cycle" "That would make a loop"
        "A chain of `parent`, `blocks`, or `duplicateOf` would lead back to its start. `path` has \
         its keys."
    AlreadyDuplicate 409 "/problems/already-duplicate" "The issue is a duplicate of another"
        "An issue is a duplicate of at most one other. `existing` has the key of that one."
    AlreadyClaimed 409 "/problems/already-claimed" "Somebody has the issue"
        "The issue is started, closed, or assigned to another person. `current` has its \
         `status`, `category`, and `assignee`."
    InTrash 409 "/problems/in-trash" "The object is in the trash"
        "Restore it first. `existing` names it."
    ValueChanged 409 "/problems/value-changed" "The object changed since you read it"
        "A field is not as `expect` says. `current` has the present value of each one."
    DescriptionChanged 409 "/problems/description-changed" "The text changed since you read it"
        "The description is newer than the version that was sent. `current` has the text and its \
         `descriptionVersion`."
    EditMismatch 409 "/problems/edit-mismatch" "The text to replace is not there once"
        "`old` of an entry of `descriptionEdits` occurs `count` times. `entry` is its place in the \
         list, from 0."
    StatusInUse 409 "/problems/status-in-use" "Issues have the status"
        "Name the status that takes them in `moveTo`. `count` and `trashedCount` say how many."
    ProjectInUse 409 "/problems/project-in-use" "Issues are in the project"
        "Issues are in the project, or in the team that leaves it. `count` says how many."
    DefaultStatus 409 "/problems/default-status" "The status is the default of the team"
        "Give the team another `defaultStatus` first."
    LastInCategory 409 "/problems/last-in-category" "The status is the last of its category"
        "A team keeps one status of each category."
    LastAdmin 409 "/problems/last-admin" "The user is the last admin"
        "Make another member an admin first."
    TooLarge 413 "/problems/too-large" "The body is too large"
        "The body is over the limit in `detail`, or the files of the workspace are."
    UnsupportedMediaType 415 "/problems/unsupported-media-type" "The body is of another type"
        "Send `application/json`, or `application/octet-stream` to upload a file."
    RangeNotSatisfiable 416 "/problems/range-not-satisfiable" "The file has no such part"
        "`Content-Range` has the size of the file."
    ValidationFailed 422 "/problems/validation-failed" "The request is not valid"
        "`violations` has each field that is wrong. First come wrong shapes, and then handles that \
         find nothing."
    IdempotencyKeyReused 422 "/problems/idempotency-key-reused"
        "The key was used for a different request"
        "Send this request with a key of its own."
    RateLimited 429 "/problems/rate-limited" "Too many requests"
        "Wait `retryAfter` seconds and send it again."
    Internal 500 "/problems/internal" "A fault in Topos"
        "Send it again, a write with the same `Idempotency-Key`."
    Unavailable 503 "/problems/unavailable" "Topos cannot answer now"
        "A restart, or the database is slow. A write may be saved: send it again with the same \
         `Idempotency-Key`."
}

open_enum!(FieldCode {
    Required,
    UnknownField,
    UnknownReference,
    AmbiguousReference,
    InvalidValue,
    TooLong,
    ReadOnly,
});

impl Problem {
    pub fn new(r#type: ProblemType, detail: impl Into<String>) -> Self {
        Self {
            r#type,
            title: r#type.title().to_owned(),
            status: r#type.status(),
            detail: detail.into(),
            request_id: Uuid::nil(),
            candidates: Vec::new(),
            violations: Vec::new(),
            existing: None,
            current: None,
            retry_after: None,
            count: None,
            trashed_count: None,
            path: Vec::new(),
            entry: None,
            issue: None,
        }
    }

    pub fn name_taken(what: &str, existing: String) -> Self {
        let detail = format!("The {what} \"{existing}\" exists. Use it, or choose another name.");
        Self {
            existing: Some(existing),
            ..Self::new(ProblemType::NameTaken, detail)
        }
    }

    pub fn invalid(violations: Vec<FieldViolation>) -> Self {
        let detail = match violations.len() {
            1 => "1 field is not valid. Fix it and send the request again.".to_owned(),
            n => format!("{n} fields are not valid. Fix them and send the request again."),
        };
        Self {
            violations,
            ..Self::new(ProblemType::ValidationFailed, detail)
        }
    }

    pub fn in_trash(key: &str) -> Self {
        let detail = format!("{key} is in the trash. Restore it first.");
        Self {
            existing: Some(key.to_owned()),
            ..Self::new(ProblemType::InTrash, detail)
        }
    }

    /// Prefixes every `FieldViolation::field` with `part` (e.g. `status` -> `issues[3].status`).
    #[must_use]
    pub fn within(mut self, part: &str) -> Self {
        for wrong in &mut self.violations {
            let dot = if wrong.field.is_empty() { "" } else { "." };
            wrong.field = format!("{part}{dot}{}", wrong.field);
        }
        self
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // With `violations`, `detail` only counts them.
        if self.violations.is_empty() {
            write!(
                f,
                "{}{}",
                self.detail,
                Listed("Available", &self.candidates)
            )?;
        }
        for (place, error) in self.violations.iter().enumerate() {
            if place > 0 {
                f.write_str("\n")?;
            }
            if !error.field.is_empty() {
                write!(f, "{}: ", error.field)?;
            }
            error.fmt(f)?;
        }
        // `detail` says the rest in words.
        if let Some(current) = &self.current {
            write!(f, "\ncurrent: {}", Value::from(current.clone()))?;
        }
        Ok(())
    }
}

/// The message and what would be right, without the field.
impl fmt::Display for FieldViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let right = Listed("Available", &self.candidates);
        write!(
            f,
            "{}{right}{}",
            self.message,
            Listed("Allowed", &self.allowed)
        )
    }
}

struct Listed<'a>(&'a str, &'a [String]);

impl fmt::Display for Listed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(what, values) = self;
        if values.is_empty() {
            return Ok(());
        }
        write!(f, " {what}: {}", values.join(", "))
    }
}

impl std::error::Error for Problem {}

impl FieldViolation {
    pub fn new(field: impl Into<String>, code: FieldCode, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            code,
            message: message.into(),
            candidates: Vec::new(),
            allowed: Vec::new(),
        }
    }
}

pub(crate) fn name_of(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => name,
        other => unreachable!("a unit variant serializes to its name: {other:?}"),
    }
}
