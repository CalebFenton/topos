use super::IssuePatch;
use crate::{FieldCode, FieldViolation, Problem, Ref};

/// Default rank spacing: allows 32 consecutive insertions at the same spot before rebalancing,
/// and 2M issues in either direction within IEEE 754's exact 2^53 JSON integer range.
const STEP: i64 = 1 << 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<T> {
    /// Immediately after this issue, or first when `None`.
    After(Option<T>),
    /// Immediately before this issue, or last when `None`.
    Before(Option<T>),
}

impl IssuePatch {
    pub fn place(&self) -> Result<Option<Place<&Ref>>, Problem> {
        match (&self.rank_after.0, &self.rank_before.0) {
            (None, None) => Ok(None),
            (Some(after), None) => Ok(Some(Place::After(after.as_ref()))),
            (None, Some(before)) => Ok(Some(Place::Before(before.as_ref()))),
            (Some(_), Some(_)) => Err(Problem::invalid(vec![FieldViolation::new(
                "rankBefore",
                FieldCode::InvalidValue,
                "Send either `rankAfter` or `rankBefore`.",
            )])),
        }
    }
}

/// Allocates `count` strictly increasing ranks in `(low, high)`, or `None` if no space remains.
pub fn ranks_between(count: usize, low: Option<i64>, high: Option<i64>) -> Option<Vec<i64>> {
    let count = i64::try_from(count).ok()?;
    let (first, step) = match (low, high) {
        (None, None) => (0, STEP),
        (Some(low), None) => (low + STEP, STEP),
        (None, Some(high)) => (high - count * STEP, STEP),
        (Some(low), Some(high)) => {
            let step = (high - low) / (count + 1);
            (low + step, step)
        }
    };
    (step > 0).then(|| (0..count).map(|place| first + place * step).collect())
}
