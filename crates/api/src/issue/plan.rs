use super::IssueRow;
use crate::{CycleState, Field, Names, Ref, Team, UnresolvedRefs};

pub(super) struct Plan {
    pub project: Field<Option<Ref>>,
    pub milestone: Field<Option<Ref>>,
    pub cycle: Field<Option<Ref>>,
}

impl Plan {
    pub fn apply(
        self,
        row: &mut IssueRow,
        team: Option<&Team>,
        names: &Names,
        unresolved: &mut UnresolvedRefs,
    ) {
        let mut unknown = false;
        if let Some(project) = self.project.0 {
            let id = project.and_then(|project| {
                let found = unresolved.check("project", names.project(&project));
                unknown = found.is_none();
                Some(found?.id)
            });
            if row.project_id != id {
                row.project_id = id;
                row.milestone_id = None;
            }
        }
        // Skip milestone lookup if the project itself failed to resolve.
        if let Some(milestone) = self.milestone.0.filter(|_| !unknown) {
            row.milestone_id = milestone.and_then(|milestone| {
                let found = names.milestone(row.project_id, &milestone);
                Some(unresolved.check("milestone", found)?.id)
            });
        }
        if let (Some(team), Some(cycle)) = (team, self.cycle.0) {
            row.cycle_id = cycle.and_then(|cycle| {
                let stays = names.cycle(team, &cycle).ok();
                if let Some(stays) = stays.filter(|cycle| row.cycle_id == Some(cycle.id)) {
                    return Some(stays.id);
                }
                let found = names.cycle_to_fill(team, &cycle);
                Some(unresolved.check("cycle", found)?.id)
            });
        }
    }
}

impl IssueRow {
    /// Moves an open issue out of a completed cycle into the active or next cycle.
    pub(crate) fn leave_completed_cycle(&mut self, names: &Names) {
        let cycle = self.cycle_id.and_then(|cycle| names.cycle_of(cycle));
        if let Some(cycle) = cycle.filter(|cycle| cycle.state == CycleState::Completed) {
            self.cycle_id = names.open_cycle(&cycle.team).map(|cycle| cycle.id);
        }
    }
}
