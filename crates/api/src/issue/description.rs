use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::Markdown;
use crate::{Actor, Call, FieldCode, FieldViolation, Page, Problem, ProblemType, Ref};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct TextEdit {
    /// Substring that must occur exactly once in the current description.
    #[cfg_attr(feature = "schema", schema(min_length = 1, max_length = 100_000))]
    pub old: String,
    /// Replacement text; empty string deletes `old`.
    #[cfg_attr(feature = "schema", schema(max_length = 100_000))]
    pub new: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DescriptionVersion {
    pub version: i32,
    /// Key of the merged issue that this text was written for; `null` for the issue's own
    /// texts. That key as `{issue}` gets its versions: `/issues/ENG-2/description-versions/1`.
    pub from_issue: Option<String>,
    pub actor: Actor,
    pub at: Timestamp,
    /// Omitted from list responses unless requested via `fields`.
    #[serde(default)]
    pub description: String,
}

impl DescriptionVersion {
    pub const ONLY_ALONE: &'static [&'static str] = &["description"];

    pub fn list(issue: &Ref) -> Call<Page<Self>> {
        Call::get(["issues", issue.as_str(), "description-versions"])
    }

    pub fn get(issue: &Ref, version: &Ref) -> Call<Self> {
        let path = ["issues", issue.as_str(), "description-versions"];
        Call::get(path.into_iter().chain([version.as_str()]))
    }
}

pub struct Rewrite {
    pub whole: Option<Option<Markdown>>,
    pub edits: Option<Vec<TextEdit>>,
    pub read: Option<i32>,
}

impl Rewrite {
    pub fn apply(self, text: &mut Option<String>, version: &mut i32) -> Result<(), Problem> {
        let whole = self
            .whole
            .map(|text| text.map(|Markdown(text)| text).filter(|t| !t.is_empty()));
        // Writing unchanged text is a no-op regardless of `descriptionVersion`.
        if self.edits.is_none() && whole.as_ref() == Some(text) {
            return Ok(());
        }
        if self.read.is_some_and(|read| read != *version) {
            return Err(changed(text.as_deref(), *version));
        }
        let new = match (whole, self.edits) {
            (None, None) => return Ok(()),
            (Some(_), Some(_)) => {
                let message = "Send either `description` or `descriptionEdits`.";
                return Err(invalid(
                    "descriptionEdits",
                    FieldCode::InvalidValue,
                    message,
                ));
            }
            (Some(_), None) if text.is_some() && self.read.is_none() => {
                let message = "There is a description already. Read it and send its \
                               `descriptionVersion`, or change a part with `descriptionEdits`.";
                return Err(invalid("descriptionVersion", FieldCode::Required, message));
            }
            (Some(new), None) => new,
            (None, Some(edits)) => edited(text.as_deref().unwrap_or_default(), edits)?,
        };
        if new != *text {
            *text = new;
            *version += 1;
        }
        Ok(())
    }
}

fn edited(text: &str, edits: Vec<TextEdit>) -> Result<Option<String>, Problem> {
    let mut text = text.to_owned();
    for (entry, TextEdit { old, new }) in edits.into_iter().enumerate() {
        // Count overlapping matches too; `str::matches` skips overlaps.
        let places = text.char_indices().map(|(at, _)| at);
        let places: Vec<_> = places.filter(|at| text[*at..].starts_with(&old)).collect();
        let &[at] = places.as_slice() else {
            let count = places.len();
            let detail = format!(
                "`old` of `descriptionEdits[{entry}]` occurs {count} times, not once. Read the \
                 description and send a longer or a corrected `old`. Nothing was changed."
            );
            return Err(Problem {
                entry: Some(entry),
                count: Some(count),
                ..Problem::new(ProblemType::EditMismatch, detail)
            });
        };
        text.replace_range(at..at + old.len(), &new);
    }
    if text.chars().count() > Markdown::MAX {
        let message = format!(
            "The description becomes longer than {} characters.",
            Markdown::MAX
        );
        return Err(invalid("descriptionEdits", FieldCode::TooLong, message));
    }
    Ok(Some(text).filter(|text| !text.is_empty()))
}

fn changed(text: Option<&str>, version: i32) -> Problem {
    let detail = format!(
        "The description is at version {version}. Merge your text into `current` and send it \
         with that version."
    );
    Problem {
        current: json!({ "description": text, "descriptionVersion": version })
            .as_object()
            .cloned(),
        ..Problem::new(ProblemType::DescriptionChanged, detail)
    }
}

fn invalid(field: &str, code: FieldCode, message: impl Into<String>) -> Problem {
    Problem::invalid(vec![FieldViolation::new(field, code, message)])
}
