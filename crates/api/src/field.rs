use serde::{Deserialize, Deserializer, Serialize, Serializer, ser};

/// Distinguishes an omitted field (`Field(None)`) from an explicit `null` (`Field(Some(None))`).
///
/// Request types use `Field<T>` instead of `Option<T>` so sending `null` for a non-nullable field
/// fails validation instead of being ignored. Pair with
/// `#[serde(default, skip_serializing_if = "Field::is_absent")]`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(value_type = T))]
pub struct Field<T>(pub Option<T>);

impl<T> Field<T> {
    pub const fn is_absent(&self) -> bool {
        self.0.is_none()
    }

    pub fn or(self, current: T) -> T {
        self.0.unwrap_or(current)
    }
}

impl<T> Default for Field<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> From<Option<T>> for Field<T> {
    fn from(value: Option<T>) -> Self {
        Self(value)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Field<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(|value| Self(Some(value)))
    }
}

impl<T: Serialize> Serialize for Field<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Some(value) => value.serialize(serializer),
            None => Err(ser::Error::custom(
                "an absent field needs `skip_serializing_if = \"Field::is_absent\"`",
            )),
        }
    }
}
