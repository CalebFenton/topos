use jiff::ToSpan as _;
use jiff::civil::Date;
use topos_api::{Cycle, CycleId, CycleState, Team};

const UPCOMING: usize = 3;

/// Computes the target cycle list for `today` from `before` (ordered by number).
/// Completed cycles are immutable; cycles omitted from the result are deleted.
pub fn plan(team: &Team, before: &[Cycle], today: Date) -> Vec<Cycle> {
    let mut cycles = before.to_vec();
    for cycle in &mut cycles {
        if cycle.state != CycleState::Completed {
            cycle.state = state(cycle, today);
        }
    }
    let Some(schedule) = &team.cycles else {
        cycles.retain(|cycle| cycle.state != CycleState::Upcoming);
        for active in cycles.iter_mut().filter(|c| c.state == CycleState::Active) {
            active.state = CycleState::Completed;
            active.ends_on = today;
        }
        return cycles;
    };

    let last = cycles.last().map_or(0, |cycle| cycle.number);
    let over = cycles.partition_point(|cycle| cycle.state == CycleState::Completed);
    let mut open = cycles.split_off(over).into_iter().peekable();
    let length = (7 * i64::from(schedule.weeks)).days();
    let mut start = schedule.starts_on;
    while start.saturating_add(length) <= today {
        start = start.saturating_add(length);
    }
    let free = cycles.last().map(|cycle| after(cycle.ends_on));
    if let Some(running) = open.next_if(|cycle| cycle.state == CycleState::Active) {
        if start <= today {
            start = start.saturating_add(length);
        }
        cycles.push(Cycle {
            ends_on: before_day(start),
            ..running
        });
    }
    let mut new = (last + 1..).map(|number| Cycle {
        id: CycleId::new(),
        team: team.key.clone(),
        number,
        state: CycleState::Upcoming,
        // The loop below gives it its days.
        starts_on: today,
        ends_on: today,
        progress: None,
    });
    let mut ahead = 0;
    while ahead < UPCOMING {
        let next = start.saturating_add(length);
        let starts_on = free.map_or(start, |free| free.max(start));
        if starts_on < next
            && let Some(cycle) = open.next().or_else(|| new.next())
        {
            let mut cycle = Cycle {
                starts_on,
                ends_on: before_day(next),
                ..cycle
            };
            cycle.state = state(&cycle, today);
            ahead += usize::from(cycle.state == CycleState::Upcoming);
            cycles.push(cycle);
        }
        start = next;
    }
    cycles
}

fn state(cycle: &Cycle, today: Date) -> CycleState {
    if cycle.ends_on < today {
        CycleState::Completed
    } else if cycle.starts_on <= today {
        CycleState::Active
    } else {
        CycleState::Upcoming
    }
}

fn after(day: Date) -> Date {
    day.saturating_add(1.day())
}

fn before_day(day: Date) -> Date {
    day.saturating_sub(1.day())
}

#[cfg(test)]
mod tests {
    use topos_api::{CycleSchedule, TeamId};

    use super::*;

    /// `2026-12-DD` (wraps into later months for `day > 31`).
    fn day(day: i64) -> Date {
        Date::constant(2026, 12, 1).saturating_add((day - 1).days())
    }

    fn team(schedule: Option<(u8, i64)>) -> Team {
        Team {
            id: TeamId::new(),
            key: "ENG".to_owned(),
            name: "Eng".to_owned(),
            default_status: "Todo".to_owned(),
            cycles: schedule.map(|(weeks, from)| CycleSchedule {
                weeks,
                starts_on: day(from),
                time_zone: "UTC".to_owned(),
            }),
            statuses: Vec::new(),
        }
    }

    #[track_caller]
    fn assert_plan(cycles: &[Cycle], expected: &[(i32, CycleState, i64, i64)]) {
        let found: Vec<_> = cycles
            .iter()
            .map(|cycle| (cycle.number, cycle.state, cycle.starts_on, cycle.ends_on))
            .collect();
        let expected: Vec<_> = expected
            .iter()
            .map(|&(number, state, from, to)| (number, state, day(from), day(to)))
            .collect();
        assert_eq!(found, expected);
    }

    use CycleState::{Active, Completed, Upcoming};

    #[test]
    fn a_schedule_makes_a_cycle_that_has_today_in_it() {
        let cycles = plan(&team(Some((1, 7))), &[], day(16));
        let expected = [
            (1, Active, 14, 20),
            (2, Upcoming, 21, 27),
            (3, Upcoming, 28, 34),
            (4, Upcoming, 35, 41),
        ];
        assert_plan(&cycles, &expected);
        let cycles = plan(&team(Some((1, 7))), &[], day(6));
        assert_plan(&cycles[..1], &[(1, Upcoming, 7, 13)]);
        assert_eq!(cycles.len(), 3);
    }

    #[test]
    fn a_day_later_nothing_changes_until_the_cycle_is_over() {
        let team = team(Some((1, 7)));
        let mut cycles = plan(&team, &[], day(7));
        for today in 8..=13 {
            assert_eq!(plan(&team, &cycles, day(today)), cycles, "{today}");
        }
        cycles = plan(&team, &cycles, day(14));
        assert_plan(&cycles[..2], &[(1, Completed, 7, 13), (2, Active, 14, 20)]);
        assert_eq!(cycles.len(), 5);
        cycles = plan(&team, &cycles, day(60));
        let expected = [
            (4, Completed, 28, 34),
            (5, Completed, 35, 41),
            (6, Active, 56, 62),
        ];
        assert_plan(&cycles[3..6], &expected);
    }

    #[test]
    fn a_new_schedule_moves_what_has_not_ended() {
        let cycles = plan(&team(Some((1, 7))), &[], day(9));
        let ids: Vec<_> = cycles.iter().map(|cycle| cycle.id).collect();
        let longer = plan(&team(Some((2, 7))), &cycles, day(9));
        assert_plan(&longer[..2], &[(1, Active, 7, 20), (2, Upcoming, 21, 34)]);
        let moved = plan(&team(Some((1, 11))), &cycles, day(9));
        assert_plan(&moved[..2], &[(1, Active, 7, 10), (2, Upcoming, 11, 17)]);
        assert_eq!(moved.iter().map(|cycle| cycle.id).collect::<Vec<_>>(), ids);
    }

    #[test]
    fn cycles_that_are_off_and_on_again_never_share_a_day() {
        let on = team(Some((1, 7)));
        let cycles = plan(&on, &[], day(9));
        let off = plan(&team(None), &cycles, day(9));
        assert_plan(&off, &[(1, Completed, 7, 9)]);
        assert_eq!(plan(&team(None), &off, day(30)), off);
        let same_day = plan(&on, &off, day(9));
        let expected = [
            (1, Completed, 7, 9),
            (2, Upcoming, 10, 13),
            (3, Upcoming, 14, 20),
        ];
        assert_plan(&same_day[..3], &expected);
        let on_the_last_day = plan(&team(None), &cycles, day(13));
        let again = plan(&on, &on_the_last_day, day(13));
        assert_plan(&again[1..2], &[(2, Upcoming, 14, 20)]);
    }
}
