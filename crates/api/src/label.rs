use serde::{Deserialize, Serialize};

use crate::{Call, Expect, Field, LabelId, Name, Page, Ref};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Label {
    pub id: LabelId,
    pub name: String,
    pub color: Color,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "flaky", "color": "#d97706" })))]
pub struct NewLabel {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<LabelId>,
    pub name: Name,
    /// Default: `#6b7280`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub color: Field<Color>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "defect" })))]
pub struct LabelPatch {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub color: Field<Color>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

impl From<Label> for NewLabel {
    fn from(label: Label) -> Self {
        let Label { id, name, color } = label;
        Self {
            id: Field(Some(id)),
            name: name.try_into().expect("a stored name is a valid one"),
            color: Field(Some(color)),
        }
    }
}

impl Label {
    pub fn list() -> Call<Page<Self>> {
        Call::get(["labels"])
    }

    pub fn create(new: &NewLabel) -> Call<Self> {
        Call::post(["labels"], new)
    }

    pub fn update(label: &Ref, patch: &LabelPatch) -> Call<Self> {
        Call::patch(["labels", label.as_str()], patch)
    }

    pub fn delete(label: &Ref) -> Call<()> {
        Call::delete(["labels", label.as_str()])
    }
}

/// Hex color `#rrggbb` (lowercase).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(pattern = "^#[0-9a-f]{6}$"))]
#[cfg_attr(feature = "sqlx", derive(sqlx::Type), sqlx(transparent))]
pub struct Color(pub String);

// Client parsing is infallible; server OpenAPI validation enforces the hex pattern.
impl std::str::FromStr for Color {
    type Err = std::convert::Infallible;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self(text.to_lowercase()))
    }
}

impl Default for Color {
    fn default() -> Self {
        Self("#6b7280".to_owned())
    }
}
