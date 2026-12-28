//! Places in a team's statuses and a project's milestones, whose stored
//! `position` always runs from 0 without gaps.

use topos_api::Position;
use uuid::Uuid;

use crate::store::change::Logged;

/// The place that a request asks for, or the last one when it asks for more.
pub(super) fn place(Position(asked): Position, len: usize) -> usize {
    usize::try_from(asked).map_or(len, |asked| asked.min(len))
}

pub(super) fn index(place: usize) -> i32 {
    i32::try_from(place).expect("a list has few places")
}

/// Takes the object with `id`, which must be in `all`, out of its place.
pub(super) fn take<T: Logged>(all: &mut Vec<T>, id: Uuid) -> (usize, T) {
    let place = all.iter().position(|one| one.id() == id);
    let place = place.expect("the object was found in this list, under the lock");
    (place, all.remove(place))
}
