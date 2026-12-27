use serde::{Deserialize, Serialize};

/// Single-line trimmed text newtype with character length limit and control-character rejection.
macro_rules! line_text {
    ($(#[$doc:meta])* $name:ident, $max:tt, $check:expr) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        #[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
        #[cfg_attr(feature = "schema", schema(min_length = 1, max_length = $max))]
        pub struct $name(String);

        impl $name {
            /// Maximum length in characters.
            pub const MAX: usize = $max;

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = String;

            fn try_from(text: String) -> Result<Self, String> {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err("It is empty.".to_owned());
                }
                if trimmed.chars().count() > $max {
                    return Err(format!("It is longer than {} characters.", $max));
                }
                if trimmed.chars().any(char::is_control) {
                    return Err("It must be on one line, without control characters.".to_owned());
                }
                let check: fn(&str) -> Result<(), String> = $check;
                check(trimmed)?;
                Ok(Self(trimmed.to_owned()))
            }
        }

        impl TryFrom<&str> for $name {
            type Error = String;

            fn try_from(text: &str) -> Result<Self, String> {
                Self::try_from(text.to_owned())
            }
        }

        impl std::str::FromStr for $name {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, String> {
                Self::try_from(text)
            }
        }
    };
}

line_text!(
    /// Single-line title (1 to 255 characters, trimmed).
    Title,
    255,
    |_| Ok(())
);

line_text!(
    /// Filename without directory separators (1 to 255 characters).
    FileName,
    255,
    |name| {
        if name.contains(['/', '\\']) {
            return Err("It is the name alone, without a directory.".to_owned());
        }
        Ok(())
    }
);

line_text!(
    /// Resource or display name (1 to 100 characters). Rejects `me`, `none`, and UUIDs.
    Name,
    100,
    |name| match name.to_lowercase().as_str() {
        "me" | "none" => Err(format!(
            "\"{name}\" has a meaning in requests. Choose another name."
        )),
        // `Ref::id` parses UUID-shaped strings as IDs, making a UUID-named object unaddressable by name.
        _ if uuid::Uuid::try_parse(name).is_ok() => Err("A name cannot be an id.".to_owned()),
        _ => Ok(()),
    }
);

line_text!(
    /// Member handle (1 to 32 lowercase letters, digits, `.`, `_`, or `-`, starting with a letter or digit).
    Username,
    32,
    |name| {
        let simple = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        let rest = |c: char| simple(c) || "._-".contains(c);
        if !name.starts_with(simple) || !name.chars().all(rest) {
            return Err(
                "It has lower-case letters, digits, `.`, `_` and `-`, and starts \
                        with a letter or a digit."
                    .to_owned(),
            );
        }
        // Reject reserved handles (`me`, `none`) and UUIDs.
        Name::try_from(name).map(|_| ())
    }
);

impl Username {
    /// Derives a valid username from the local part of an email, falling back to `"member"`.
    pub fn of_email(email: &str) -> Self {
        let local = email.split('@').next().unwrap_or_default();
        let kept = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        let name: String = local.chars().filter(|c| kept(*c)).take(24).collect();
        let name = name.to_lowercase();
        let name = name.trim_start_matches(['.', '_', '-']);
        Self::try_from(name).unwrap_or_else(|_| Self("member".to_owned()))
    }

    /// Appends the smallest suffix starting at `2` if `self` is already taken.
    #[must_use]
    pub fn free(self, taken: impl Fn(&str) -> bool) -> Self {
        let numbered = (2..).map(|number| format!("{}{number}", self.0));
        let mut names = std::iter::once(self.0.clone()).chain(numbered);
        Self(names.find(|name| !taken(name)).unwrap_or(self.0))
    }
}

/// Lowercased email address (max 254 characters).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "schema",
    schema(max_length = 254, pattern = r"^[^\s@,;<>]+@[^\s@,;<>]+$")
)]
pub struct Email(String);

impl Email {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for Email {
    fn from(address: String) -> Self {
        Self(address.to_lowercase())
    }
}

// Client parsing is infallible; server OpenAPI validation enforces the pattern.
impl std::str::FromStr for Email {
    type Err = std::convert::Infallible;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self::from(text.trim().to_owned()))
    }
}

/// Team key: 1 to 10 ASCII letters and digits starting with a letter, stored uppercase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(pattern = "^[A-Za-z][A-Za-z0-9]{0,9}$"))]
pub struct TeamKey(String);

impl TeamKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl From<String> for TeamKey {
    fn from(key: String) -> Self {
        Self(key.to_uppercase())
    }
}

// Client parsing is infallible; server OpenAPI validation enforces the pattern.
impl std::str::FromStr for TeamKey {
    type Err = std::convert::Infallible;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self::from(text.to_owned()))
    }
}
