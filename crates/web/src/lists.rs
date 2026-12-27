use topos_api::Names;
use topos_api::filter::quoted;

pub const STAGES: [(&str, &str); 3] = [
    ("Active", "category:started,unstarted"),
    ("Backlog", "category:backlog"),
    ("All", ""),
];

const CYCLES: &[(&str, &str)] = &[("This cycle", "cycle:active"), ("Next cycle", "cycle:next")];

const FIRST: &str = STAGES[0].1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Whose {
    Everyone,
    Mine,
    Agents,
    Team(String),
    Project(String),
}

impl Whose {
    fn term(&self) -> String {
        match self {
            Self::Everyone => String::new(),
            Self::Mine => "assignee:me".to_owned(),
            Self::Agents => "by:agent read:no".to_owned(),
            Self::Team(key) => format!("team:{key}"),
            Self::Project(name) => format!("project:{}", quoted(name.clone())),
        }
    }

    pub fn title(&self, names: &Names) -> String {
        match self {
            Self::Everyone => "All issues".to_owned(),
            Self::Mine => "My issues".to_owned(),
            Self::Agents => "Agent activity".to_owned(),
            Self::Team(key) => {
                let team = names.teams.iter().find(|team| team.key == *key);
                team.map_or_else(|| key.clone(), |team| team.name.clone())
            }
            Self::Project(name) => name.clone(),
        }
    }

    pub fn first(&self) -> String {
        match self {
            // Omit the active-stage filter so backlog items are included; finished ones sort last.
            Self::Mine | Self::Agents => self.term(),
            _ => joined(&self.term(), FIRST),
        }
    }

    pub fn stage(&self, place: usize) -> String {
        joined(&self.term(), STAGES[place].1)
    }

    pub fn of(filter: &str) -> Self {
        let words = words(filter);
        if words.starts_with(&["by:agent", "read:no"]) {
            return Self::Agents;
        }
        let first = words.into_iter().next().unwrap_or_default();
        match first.split_once(':') {
            Some(("assignee", "me")) => Self::Mine,
            Some(("team", key)) if !key.contains([',', '"']) => Self::Team(key.to_uppercase()),
            Some(("project", name)) if name != "none" => {
                let quoted = name
                    .strip_prefix('"')
                    .and_then(|name| name.strip_suffix('"'));
                let name = quoted.map(|name| name.replace("\\\"", "\""));
                let one =
                    name.or_else(|| (!first.contains([',', '"'])).then(|| first[8..].to_owned()));
                one.map_or(Self::Everyone, Self::Project)
            }
            _ => Self::Everyone,
        }
    }
}

/// The terms of a filter, except that one with brackets comes in pieces.
pub fn words(filter: &str) -> Vec<&str> {
    let (mut in_quotes, mut before) = (false, ' ');
    let ends = |c: char| {
        if c == '"' && before != '\\' {
            in_quotes = !in_quotes;
        }
        before = c;
        c.is_whitespace() && !in_quotes
    };
    let words = filter.split(ends).filter(|word| !word.is_empty());
    words.collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub name: &'static str,
    pub filter: String,
    pub now: bool,
}

pub fn stages(filter: &str, has_cycles: bool) -> Option<Vec<Stage>> {
    let words = words(filter);
    let all = || STAGES.iter().chain(CYCLES);
    let now = all()
        .filter(|(_, term)| words.contains(term))
        .collect::<Vec<_>>();
    let now = match now[..] {
        [] => &STAGES[STAGES.len() - 1],
        [one] => one,
        _ => return None,
    };
    let rest: Vec<_> = words.into_iter().filter(|word| *word != now.1).collect();
    let is_of_a_stage = |word: &&str| {
        let word = word.trim_start_matches(['-', '(']);
        let fields = ["category:", "status:", "cycle:"];
        fields.iter().any(|field| word.starts_with(field))
    };
    if rest.iter().any(is_of_a_stage) {
        return None;
    }
    let rest = rest.join(" ");
    let offered = all().filter(|stage| has_cycles || STAGES.contains(stage) || *stage == now);
    let stage = |stage: &(&'static str, &str)| Stage {
        name: stage.0,
        filter: joined(&rest, stage.1),
        now: stage == now,
    };
    Some(offered.map(stage).collect())
}

fn joined(first: &str, second: &str) -> String {
    let terms = [first, second].into_iter().filter(|term| !term.is_empty());
    terms.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_takes_the_place_of_another_and_keeps_the_rest() {
        let filter = Whose::Team("ENG".to_owned()).first();
        assert_eq!(filter, "team:ENG category:started,unstarted");
        let filters = |filter: &str, has_cycles| {
            let stages = stages(filter, has_cycles)?.into_iter();
            Some(stages.map(|stage| stage.filter).collect::<Vec<_>>())
        };
        let expected = [
            "team:ENG login category:started,unstarted",
            "team:ENG login category:backlog",
            "team:ENG login",
        ];
        for filter in [
            "team:ENG category:backlog login",
            "team:ENG login",
            expected[0],
        ] {
            assert_eq!(filters(filter, false).unwrap(), expected);
        }
        for own in [
            "status:Todo",
            "cycle:active category:backlog",
            "login -status:Todo",
            "(login or (status:Todo))",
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
        let stages = stages("category:backlog", false).unwrap();
        let now: Vec<_> = stages.iter().map(|stage| stage.now).collect();
        assert_eq!(now, [false, true, false]);
    }

    #[test]
    fn a_list_knows_whose_it_is() {
        let projects = ["Search", "Login rewrite", "The \"big\" one, 2"];
        let projects = projects.map(|name| Whose::Project(name.to_owned()));
        let others = [
            Whose::Everyone,
            Whose::Mine,
            Whose::Agents,
            Whose::Team("ENG".to_owned()),
        ];
        for whose in others.into_iter().chain(projects) {
            assert_eq!(Whose::of(&whose.first()), whose);
        }
        for several in ["team:ENG,OPS", "project:a,b", "project:none", "by:agent"] {
            assert_eq!(Whose::of(several), Whose::Everyone);
        }
    }
}
