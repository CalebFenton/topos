use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Object reference by UUID or handle.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(min_length = 1, max_length = 320))]
pub struct Ref(String);

impl Ref {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parses as UUID; unambiguous because `Name` rejects UUID-shaped strings.
    pub fn id(&self) -> Option<Uuid> {
        Uuid::try_parse(&self.0).ok()
    }

    pub fn names(&self, id: Uuid, handle: &str) -> bool {
        match self.id() {
            Some(mine) => mine == id,
            None => self.0.to_lowercase() == handle.to_lowercase(),
        }
    }

    /// Splits `ENG-123` into `(uppercase_team_key, number)`.
    pub fn issue_key(&self) -> Option<(String, i32)> {
        let (team, number) = self.0.rsplit_once('-')?;
        let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        let number = number.parse().ok().filter(|_| digits)?;
        Some((team.to_uppercase(), number))
    }
}

impl<T: Into<String>> From<T> for Ref {
    fn from(value: T) -> Self {
        Self(value.into())
    }
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for Ref {
    type Err = std::convert::Infallible;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(Self(value.to_owned()))
    }
}
