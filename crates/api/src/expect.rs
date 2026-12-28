use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{FieldCode, FieldViolation, Problem, ProblemType};

/// Expected current field values in API form, such as `{"status": "Todo"}`.
/// Any mismatch rejects the write with 409 `/problems/value-changed` and returns current values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Expect(pub Map<String, Value>);

impl Expect {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn check(&self, now: &impl Serialize) -> Result<(), Problem> {
        if self.is_empty() {
            return Ok(());
        }
        let Ok(Value::Object(now)) = serde_json::to_value(now) else {
            unreachable!("an API object serializes to a JSON object")
        };
        let unknown: Vec<_> = self
            .0
            .keys()
            .filter(|field| !now.contains_key(*field))
            .map(|field| FieldViolation {
                allowed: now.keys().cloned().collect(),
                ..FieldViolation::new(
                    format!("expect.{field}"),
                    FieldCode::UnknownField,
                    format!("This object has no field `{field}`."),
                )
            })
            .collect();
        if !unknown.is_empty() {
            return Err(Problem::invalid(unknown));
        }
        let current: Map<_, _> = now
            .into_iter()
            .filter(|(field, value)| self.0.get(field).is_some_and(|expected| expected != value))
            .collect();
        if current.is_empty() {
            return Ok(());
        }
        let fields: Vec<_> = current.keys().map(String::as_str).collect();
        let detail = format!(
            "Changed since you read it: {}. `current` has the present values.",
            fields.join(", ")
        );
        Err(Problem {
            current: Some(current),
            ..Problem::new(ProblemType::ValueChanged, detail)
        })
    }
}
