//! The lists that everybody has, and the tabs of a list. Both are filters, so what a list is comes
//! from the terms of its filter, whatever their order and however they are written.

use std::ops::Range;

use topos_api::filter::{Clock, Term, Test, quoted};
use topos_api::replica::Replica;
use topos_api::{Category, Names, ProjectId, TeamId, UserId};

pub const STAGES: [(&str, &str); 3] = [
    ("Active", "category:started,unstarted"),
    ("Backlog", "category:backlog"),
    ("All", ""),
];

const CYCLES: [(&str, &str); 2] = [("This cycle", "cycle:active"), ("Next cycle", "cycle:next")];

/// The place of "All" among the stages. It has no term.
const ALL: usize = STAGES.len() - 1;

/// Whose issues a list has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListScope {
    Everyone,
    Mine,
    /// What agents wrote and no person has read.
    Agents,
    Team(TeamId),
    Project(ProjectId),
}

impl ListScope {
    fn term(self, names: &Names) -> String {
        match self {
            Self::Everyone => String::new(),
            Self::Mine => "assignee:me".to_owned(),
            Self::Agents => "by:agent read:no".to_owned(),
            Self::Team(id) => {
                let team = names.team_of(id);
                team.map_or_else(String::new, |team| format!("team:{}", team.key))
            }
            Self::Project(id) => {
                let project = names.project_of(id);
                project.map_or_else(String::new, |project| {
                    format!("project:{}", quoted(project.name.clone()))
                })
            }
        }
    }

    pub fn title(self, names: &Names) -> String {
        match self {
            Self::Everyone => "All issues".to_owned(),
            Self::Mine => "My issues".to_owned(),
            Self::Agents => "Agent activity".to_owned(),
            Self::Team(id) => names.team_of(id).map_or_default(|team| team.name.clone()),
            Self::Project(id) => {
                let project = names.project_of(id);
                project.map_or_default(|project| project.name.clone())
            }
        }
    }

    /// The filter that the list opens with.
    pub fn first(self, names: &Names) -> String {
        match self {
            // Omit the active-stage filter so backlog items are included; finished ones sort last.
            Self::Mine | Self::Agents => self.term(names),
            _ => self.stage(0, names),
        }
    }

    pub fn stage(self, place: usize, names: &Names) -> String {
        joined([&self.term(names), STAGES[place].1])
    }
}

/// A filter that can be read: its text, and each of its terms with the place in that text.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterTerms {
    text: String,
    terms: Vec<(Term, Range<usize>)>,
    me: Option<UserId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub name: &'static str,
    pub filter: String,
    pub now: bool,
}

impl FilterTerms {
    pub fn read(replica: &Replica, text: &str, clock: Clock<'_>) -> Option<Self> {
        Some(Self {
            text: text.to_owned(),
            terms: replica.filter_terms(text, clock).ok()?,
            me: replica.names().me,
        })
    }

    /// Each term, and the text that spells it.
    pub fn iter(&self) -> impl Iterator<Item = (&Term, &str)> {
        let terms = self.terms.iter();
        terms.map(|(term, at)| (term, &self.text[at.clone()]))
    }

    pub fn scope(&self) -> ListScope {
        let tests = || {
            let terms = self.terms.iter().filter(|(term, _)| !term.negated);
            terms.map(|(term, _)| &term.test)
        };
        let is_unread = tests().any(|test| *test == Test::Read(vec![false]));
        let scope = tests().find_map(|test| match test {
            Test::Assignee(users) if self.me.is_some() && *users == [self.me] => {
                Some(ListScope::Mine)
            }
            Test::ByAgent(is) if is_unread && *is == [true] => Some(ListScope::Agents),
            Test::Team(teams) => match teams[..] {
                [team] => Some(ListScope::Team(team)),
                _ => None,
            },
            Test::Project(projects) => match projects[..] {
                [Some(project)] => Some(ListScope::Project(project)),
                _ => None,
            },
            _ => None,
        });
        scope.unwrap_or(ListScope::Everyone)
    }

    /// The tab that a term stands for, as its place among `STAGES` and then `CYCLES`.
    fn stage_of(term: &Term, spelled: &str) -> Option<usize> {
        match &term.test {
            _ if term.negated => None,
            Test::Category(all) => match all[..] {
                [Category::Backlog] => Some(1),
                [Category::Started, Category::Unstarted]
                | [Category::Unstarted, Category::Started] => Some(0),
                _ => None,
            },
            // The cycles by their words: the number of one means that cycle for good.
            Test::Cycle(_) => {
                let mut cycles = CYCLES.iter();
                let place = cycles.position(|(_, term)| term.eq_ignore_ascii_case(spelled));
                place.map(|place| STAGES.len() + place)
            }
            _ => None,
        }
    }

    /// The place of the tab that is on, and of its term if it has one. `None` when the filter says
    /// more about the stage than one tab does.
    fn stage(&self) -> Option<(usize, Option<usize>)> {
        let mut now = (ALL, None);
        for (place, (term, spelled)) in self.iter().enumerate() {
            match Self::stage_of(term, spelled) {
                Some(stage) if now.1.is_none() => now = (stage, Some(place)),
                None if !is_about_stage(&term.test) => {}
                _ => return None,
            }
        }
        Some(now)
    }

    /// The tabs of the list, each with the filter that differs in the stage alone.
    pub fn stages(&self, has_cycles: bool) -> Option<Vec<Stage>> {
        let (now, term) = self.stage()?;
        let all = STAGES.iter().chain(&CYCLES).enumerate();
        let offered = all.filter(|(place, _)| has_cycles || *place < STAGES.len() || *place == now);
        let stage = |(place, (name, stage)): (usize, &(&'static str, &str))| Stage {
            name,
            filter: match term {
                _ if place == now => self.text.trim().to_owned(),
                Some(term) => {
                    let at = &self.terms[term].1;
                    joined([&self.text[..at.start], stage, &self.text[at.end..]])
                }
                None => joined([&self.text, stage]),
            },
            now: place == now,
        };
        Some(offered.map(stage).collect())
    }

    /// Whether everybody has this list without saving it: it says whose issues and which tab, and
    /// nothing more.
    pub fn is_preset(&self) -> bool {
        let scope = match self.scope() {
            ListScope::Everyone => 0,
            ListScope::Agents => 2,
            ListScope::Mine | ListScope::Team(_) | ListScope::Project(_) => 1,
        };
        let stage = self.stage();
        stage.is_some_and(|(_, term)| scope + usize::from(term.is_some()) == self.terms.len())
    }
}

fn is_about_stage(test: &Test) -> bool {
    match test {
        Test::Category(_) | Test::Status(_) | Test::Cycle(_) => true,
        Test::Any(any) => {
            let mut terms = any.iter().flat_map(|filter| &filter.terms);
            terms.any(|term| is_about_stage(&term.test))
        }
        _ => false,
    }
}

fn joined<const N: usize>(parts: [&str; N]) -> String {
    let parts = parts.into_iter().map(str::trim);
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    parts.join(" ")
}

#[cfg(test)]
pub mod tests {
    use jiff::Timestamp;
    use jiff::civil::date;
    use serde_json::json;
    use topos_api::SyncRows;
    use topos_api::replica::{Event, Rows};
    use uuid::Uuid;

    use super::*;

    /// Two teams with two statuses each, three projects, and Ann, who reads.
    pub fn replica() -> Replica {
        let id = Uuid::now_v7;
        let me = UserId::new();
        let team = |key: &str| {
            let status = |name: &str, category: &str| {
                json!({
                    "id": id(), "name": name, "category": category, "position": 0,
                    "color": "#000000", "review": false,
                })
            };
            json!({
                "id": id(), "key": key, "name": key, "defaultStatus": "Todo", "cycles": null,
                "statuses": [status("Todo", "unstarted"), status("Done", "completed")],
            })
        };
        let project = |name: &str| {
            json!({
                "id": id(), "name": name, "status": "started", "lead": null, "teams": ["ENG"],
                "startDate": null, "targetDate": null, "descriptionVersion": 1, "progress": null,
                "createdBy": { "user": "ann", "agent": false, "client": "web" },
                "createdAt": Timestamp::UNIX_EPOCH, "updatedAt": Timestamp::UNIX_EPOCH,
            })
        };
        let names = json!({
            "teams": [team("ENG"), team("OPS")],
            "projects": Vec::from(["Search", "Login rewrite", "The \"big\" one, 2"].map(project)),
            "labels": [{ "id": id(), "name": "category:x", "color": "#000000" }],
            "users": [{
                "id": me, "username": "ann", "name": "Ann", "email": "ann@example.com",
                "role": "member", "active": true, "mail": true,
            }],
        });
        let mut rows = Rows::default();
        rows.merge(SyncRows {
            names: Some(serde_json::from_value(names).unwrap()),
            ..SyncRows::default()
        });
        let mut replica = Replica::default();
        replica.apply(Event::Loaded {
            seq: 1,
            me: Some(me),
            rows: Box::new(rows),
        });
        replica
    }

    pub fn read(replica: &Replica, text: &str) -> Option<FilterTerms> {
        let clock = Clock {
            today: date(2026, 12, 27),
            day_start: &|_| Timestamp::UNIX_EPOCH,
        };
        FilterTerms::read(replica, text, clock)
    }

    #[test]
    fn a_stage_takes_the_place_of_another_and_keeps_the_rest() {
        let replica = replica();
        let filters = |filter: &str, has_cycles| {
            let stages = read(&replica, filter).unwrap().stages(has_cycles)?;
            let filters = stages.into_iter().map(|stage| stage.filter);
            Some(filters.collect::<Vec<_>>())
        };
        for (filter, active, all) in [
            (
                "team:ENG category:backlog login",
                "team:ENG category:started,unstarted login",
                "team:ENG login",
            ),
            (
                "team:ENG login",
                "team:ENG login category:started,unstarted",
                "team:ENG login",
            ),
            (
                "Category:Backlog  login",
                "category:started,unstarted login",
                "login",
            ),
        ] {
            let filters = filters(filter, false).unwrap();
            assert_eq!((&*filters[0], &*filters[2]), (active, all), "{filter}");
        }
        for own in [
            "status:Todo",
            "category:completed",
            "cycle:active category:backlog",
            "login -status:Todo",
            "(login or (status:Todo))",
            "login or category:backlog",
        ] {
            assert_eq!(filters(own, true), None, "{own}");
        }
        let quoted = r#""status: ok" -"cycle: a" label:"category:x""#;
        assert_eq!(filters(quoted, false).unwrap()[2], quoted);
        let cycles = filters("team:ENG cycle:next", true).unwrap();
        assert_eq!(
            cycles[3..],
            ["team:ENG cycle:active", "team:ENG cycle:next"]
        );
    }

    #[test]
    fn the_tab_that_is_on_does_not_depend_on_how_the_filter_is_written() {
        let replica = replica();
        for (filter, on) in [
            ("category:backlog", "Backlog"),
            ("category:unstarted,started", "Active"),
            ("login CATEGORY:Started,Unstarted", "Active"),
            ("cycle:Active", "This cycle"),
            ("login", "All"),
        ] {
            let stages = read(&replica, filter).unwrap().stages(false).unwrap();
            let now: Vec<_> = stages.iter().filter(|stage| stage.now).collect();
            assert_eq!(now.len(), 1, "{filter}");
            assert_eq!((now[0].name, &*now[0].filter), (on, filter));
        }
    }

    #[test]
    fn a_list_knows_whose_it_is() {
        let replica = replica();
        let names = replica.names();
        let scope = |filter: &str| read(&replica, filter).unwrap().scope();
        let eng = ListScope::Team(names.teams[0].id);
        let projects = names.projects.iter();
        let projects = projects.map(|project| ListScope::Project(project.id));
        let others = [ListScope::Everyone, ListScope::Mine, ListScope::Agents, eng];
        for one in others.into_iter().chain(projects) {
            assert_eq!(scope(&one.first(names)), one);
            assert!(read(&replica, &one.first(names)).unwrap().is_preset());
        }
        for (filter, expected) in [
            ("login team:ENG", eng),
            ("team:eng", eng),
            ("read:no by:agent", ListScope::Agents),
            ("by:agent team:ENG read:no", ListScope::Agents),
            ("Assignee:me", ListScope::Mine),
            ("assignee:ann", ListScope::Mine),
            ("category:unstarted,started", ListScope::Everyone),
        ] {
            assert_eq!(scope(filter), expected, "{filter}");
        }
        for several in [
            "team:ENG,OPS",
            "-team:ENG",
            "team:ENG or team:OPS",
            "project:Search,\"Login rewrite\"",
            "project:none",
            "by:agent",
        ] {
            assert_eq!(scope(several), ListScope::Everyone, "{several}");
        }
    }

    #[test]
    fn a_list_that_says_more_than_whose_and_which_tab_can_be_saved() {
        let replica = replica();
        for (filter, is_preset) in [
            ("", true),
            ("category:unstarted,started team:ENG", true),
            ("read:no by:agent cycle:active", true),
            ("team:ENG login", false),
            ("team:ENG status:Todo", false),
            ("priority:high", false),
        ] {
            let read = read(&replica, filter).unwrap();
            assert_eq!(read.is_preset(), is_preset, "{filter}");
        }
    }
}
