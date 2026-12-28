use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

/// RFC 9457 problem document returned for every 4xx and 5xx response. Branch on `code`; `detail` states the fix.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Problem {
    pub r#type: String,
    pub title: String,
    pub status: u16,
    pub code: Code,
    /// Present when `code` is `conflict`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Reason, required = false))]
    pub reason: Option<Reason>,
    /// Handle (or `id` if handleless) of the conflicting object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = String, required = false))]
    pub existing: Option<String>,
    pub detail: String,
    /// Matches `X-Request-Id` and the server request log.
    pub request_id: Uuid,
    /// Nearest valid handles when a path parameter fails to resolve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldError>,
    /// Reason-specific extra fields (such as `current`, `path`, `count`).
    #[serde(flatten)]
    pub more: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct FieldError {
    /// Field path such as `status` or `issues[3].status`; empty for whole-body errors.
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

open_enum!(Code {
    MalformedRequest,
    Unauthenticated,
    Forbidden,
    NotFound,
    MethodNotAllowed,
    NotAcceptable,
    Conflict,
    TooLarge,
    UnsupportedMediaType,
    RangeNotSatisfiable,
    ValidationFailed,
    IdempotencyKeyReused,
    RateLimited,
    Internal,
    Unavailable,
});

open_enum!(Reason {
    /// Name, key, username, or slug is in use. Carries `existing`.
    NameTaken,
    /// Client-supplied `id` is in use. Carries `existing`.
    IdTaken,
    /// Parent, `blocks`, or `duplicate_of` chain would form a cycle. Carries `path`.
    Cycle,
    /// Issue is already a duplicate of another. Carries `existing`.
    AlreadyDuplicate,
    /// Field differs from `expect`. Carries `current`.
    ValueChanged,
    /// Description is newer than `description_version`. Carries `current`.
    DescriptionChanged,
    /// `old` text in `description_edits` did not match once. Carries `entry` (0-based) and `count`.
    EditMismatch,
    /// Referenced issue or comment is in the trash; restore it first. Carries `existing`.
    InTrash,
    /// Issues use this status and `move_to` was omitted. Carries `count` and `trashed_count`.
    StatusInUse,
    /// Issues remain in the project or team being removed. Carries `count`.
    ProjectInUse,
    /// Cannot delete the team's default status.
    DefaultStatus,
    /// Cannot delete the last status in its category for the team.
    LastInCategory,
    /// Workspace would have no remaining admin.
    LastAdmin,
});

open_enum!(FieldCode {
    Required,
    UnknownField,
    UnknownReference,
    AmbiguousReference,
    InvalidValue,
    TooLong,
    ReadOnly,
});

impl Code {
    pub const fn status(self) -> u16 {
        match self {
            Self::MalformedRequest => 400,
            Self::Unauthenticated => 401,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::MethodNotAllowed => 405,
            Self::NotAcceptable => 406,
            Self::Conflict => 409,
            Self::TooLarge => 413,
            Self::UnsupportedMediaType => 415,
            Self::RangeNotSatisfiable => 416,
            Self::ValidationFailed | Self::IdempotencyKeyReused => 422,
            Self::RateLimited => 429,
            Self::Internal | Self::Unknown => 500,
            Self::Unavailable => 503,
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::MalformedRequest => "The request cannot be read",
            Self::Unauthenticated => "The request has no valid credential",
            Self::Forbidden => "This caller may not do this",
            Self::NotFound => "Not found",
            Self::MethodNotAllowed => "The path does not take this method",
            Self::NotAcceptable => "No answer of a type that the request accepts",
            Self::Conflict => "The request conflicts with current state",
            Self::TooLarge => "The body is too large",
            Self::UnsupportedMediaType => "The body is of another type",
            Self::RangeNotSatisfiable => "The file has no such part",
            Self::ValidationFailed => "The request is not valid",
            Self::IdempotencyKeyReused => "The key was used for a different request",
            Self::RateLimited => "Too many requests",
            Self::Internal | Self::Unknown => "A fault in Topos",
            Self::Unavailable => "Topos cannot answer now",
        }
    }
}

impl Problem {
    pub fn new(code: Code, detail: impl Into<String>) -> Self {
        Self {
            r#type: format!("/problems/{}", name_of(code)),
            title: code.title().to_owned(),
            status: code.status(),
            code,
            reason: None,
            existing: None,
            detail: detail.into(),
            request_id: Uuid::nil(),
            candidates: Vec::new(),
            errors: Vec::new(),
            more: Map::new(),
        }
    }

    pub fn conflict(reason: Reason, detail: impl Into<String>) -> Self {
        Self {
            reason: Some(reason),
            ..Self::new(Code::Conflict, detail)
        }
    }

    pub fn name_taken(what: &str, existing: String) -> Self {
        let detail = format!("The {what} \"{existing}\" exists. Use it, or choose another name.");
        Self {
            existing: Some(existing),
            ..Self::conflict(Reason::NameTaken, detail)
        }
    }

    pub fn invalid(errors: Vec<FieldError>) -> Self {
        let detail = match errors.len() {
            1 => "1 field is not valid. Fix it and send the request again.".to_owned(),
            n => format!("{n} fields are not valid. Fix them and send the request again."),
        };
        Self {
            errors,
            ..Self::new(Code::ValidationFailed, detail)
        }
    }

    pub fn in_trash(key: &str) -> Self {
        let detail = format!("{key} is in the trash. Restore it first.");
        Self {
            existing: Some(key.to_owned()),
            ..Self::conflict(Reason::InTrash, detail)
        }
    }

    /// Prefixes every `FieldError::field` with `part` (e.g. `status` -> `issues[3].status`).
    #[must_use]
    pub fn within(mut self, part: &str) -> Self {
        for error in &mut self.errors {
            let dot = if error.field.is_empty() { "" } else { "." };
            error.field = format!("{part}{dot}{}", error.field);
        }
        self
    }

    #[must_use]
    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.more.insert(name.to_owned(), value.into());
        self
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // With `errors`, `detail` only counts them.
        if self.errors.is_empty() {
            write!(
                f,
                "{}{}",
                self.detail,
                Listed("Available", &self.candidates)
            )?;
        }
        for (place, error) in self.errors.iter().enumerate() {
            if place > 0 {
                f.write_str("\n")?;
            }
            if !error.field.is_empty() {
                write!(f, "{}: ", error.field)?;
            }
            error.fmt(f)?;
        }
        // Other `more` fields are already formatted into `detail`.
        if let Some(current) = self.more.get("current") {
            write!(f, "\ncurrent: {current}")?;
        }
        Ok(())
    }
}

/// The message and what would be right, without the field.
impl fmt::Display for FieldError {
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

impl FieldError {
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
