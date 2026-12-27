use jiff::Timestamp;
use serde_json::json;

use super::{Author, ImportIssue, ImportRelation, address, no_id, number_in, stored};
use crate::{
    Category, Field, FieldCode, FieldError, Issue, IssueId, IssueRow, Markdown, Miss, Misses,
    Names, NewIssue, Problem, Ref, RelationType, TeamId, Times, Title,
};

impl ImportIssue {
    pub fn key(&self) -> String {
        format!(
            "{}-{}",
            self.issue.team.as_str().to_uppercase(),
            self.number
        )
    }

    pub fn of(issue: Issue, former_keys: Vec<Ref>, names: &Names) -> (Self, Vec<ImportRelation>) {
        // Destructure exhaustively so new Issue fields cause a compile error here.
        let Issue {
            id,
            key,
            team,
            title,
            description,
            description_version,
            status,
            category: _,
            priority,
            assignee,
            labels,
            parent,
            project,
            milestone,
            cycle,
            sub_issues: _,
            blocks,
            blocked_by: _,
            duplicate_of,
            duplicated_by: _,
            related,
            due_date,
            estimate,
            rank,
            // Read marks are workspace-local and not exported.
            read: _,
            created_by,
            created_at,
            updated_at,
            started_at,
            completed_at,
            canceled_at,
            trashed_at,
            url: _,
            similar: _,
        } = issue;
        let relations = relations(&key, blocks, duplicate_of, related);
        // Export project and milestone by ID so they survive renames.
        let project = project.and_then(|project| names.project(&project.into()).ok());
        let milestone = milestone.and_then(|milestone| {
            let of = project.map(|project| project.id);
            names.milestone(of, &milestone.into()).ok()
        });
        let line = Self {
            issue: NewIssue {
                r#ref: Field(None),
                id: Field(Some(id)),
                team: team.into(),
                title: stored::<Title>(title),
                description: Field(description.map(|text| Some(Markdown(text)))),
                status: Field(Some(status.into())),
                priority: Field(Some(priority)),
                assignee: Field(assignee.map(|user| Some(address(&user, names)))),
                parent: Field(parent.map(|parent| Some(parent.into()))),
                project: Field(project.map(|project| Some(project.id.to_string().into()))),
                milestone: Field(milestone.map(|one| Some(one.id.to_string().into()))),
                cycle: Field(cycle.map(|cycle| Some(cycle.into()))),
                due_date: Field(due_date.map(Some)),
                estimate: Field(estimate.map(Some)),
                labels: Field(Some(labels.into_iter().map(Ref::from).collect())),
                blocks: Field(None),
                blocked_by: Field(None),
            },
            number: number_in(&key),
            former_keys,
            description_version: Field(Some(description_version)),
            rank,
            author: Author::of(created_by, names),
            created_at,
            updated_at,
            trashed_at: Field(trashed_at),
            started_at: Field(started_at),
            completed_at: Field(completed_at),
            canceled_at: Field(canceled_at),
        };
        (line, relations)
    }

    pub fn row(
        self,
        names: &Names,
        issue: impl Fn(&Ref) -> Option<IssueId>,
    ) -> Result<IssueRow, Problem> {
        let Self {
            issue: mut new,
            number,
            former_keys: _,
            description_version,
            rank,
            author,
            created_at,
            updated_at,
            trashed_at,
            started_at,
            completed_at,
            canceled_at,
        } = self;
        if new.id.is_absent() {
            return Err(no_id("issue.id"));
        }
        for (field, absent) in [
            ("ref", new.r#ref.is_absent()),
            ("blocks", new.blocks.is_absent()),
            ("blocked_by", new.blocked_by.is_absent()),
        ] {
            if !absent {
                let message = "Name other issues by their keys, in `parent` and in `relations`.";
                let field = format!("issue.{field}");
                let error = FieldError::new(field, FieldCode::InvalidValue, message);
                return Err(Problem::invalid(vec![error]));
            }
        }
        let created_by = author.id(names)?;
        // Bypass NewIssue's completed-cycle check so closed imported issues keep their historical cycle.
        let cycle = new.cycle.0.take().flatten();
        let row = new.row(names, issue, author.agent, &author.client, created_at);
        let mut row = row.map_err(|problem| problem.within("issue"))?;
        if let (Some(team), Some(cycle)) = (names.team_of(row.team_id), cycle) {
            let cycle = names.cycle(team, &cycle);
            let cycle = cycle.map_err(|miss| miss.in_field("issue.cycle"));
            row.cycle_id = Some(cycle.map_err(|error| Problem::invalid(vec![error]))?.id);
        }
        let times = Times {
            started_at: started_at.0,
            completed_at: completed_at.0,
            canceled_at: canceled_at.0,
        };
        let status = names.status_of(row.status_id);
        if let Some(category) = status.map(|status| status.category) {
            times.refuse_unfit(category)?;
            if category.is_open() {
                row.leave_completed_cycle(names);
            }
        }
        Ok(IssueRow {
            number,
            description_version: description_version.or(1),
            rank,
            created_by,
            updated_at,
            trashed_at: trashed_at.0,
            times,
            ..row
        })
    }

    pub fn former_numbers(&self, names: &Names) -> Result<Vec<(TeamId, i32)>, Problem> {
        let mut misses = Misses::default();
        let keys = self.former_keys.iter().enumerate();
        let numbers = keys.filter_map(|(place, key)| {
            let number = key.issue_key().ok_or_else(|| Miss::issue(key));
            let number =
                number.and_then(|(team, number)| Ok((names.team(&team.into())?.id, number)));
            misses.check(&format!("former_keys[{place}]"), number)
        });
        let numbers = numbers.collect();
        misses.done()?;
        Ok(numbers)
    }
}

fn relations(
    key: &str,
    blocks: Vec<String>,
    duplicate_of: Option<String>,
    related: Vec<String>,
) -> Vec<ImportRelation> {
    // Emit each symmetric `related` edge once, from the lexicographically smaller key.
    let related = related.into_iter().filter(|other| key < other.as_str());
    let blocks = blocks
        .into_iter()
        .map(|other| (RelationType::Blocks, other));
    let duplicate = duplicate_of.map(|other| (RelationType::DuplicateOf, other));
    let related = related.map(|other| (RelationType::Related, other));
    let all = blocks.chain(duplicate).chain(related);
    let lines = all.map(|(how, other)| ImportRelation {
        issue: key.into(),
        r#type: how,
        other: other.into(),
    });
    lines.collect()
}

impl Times {
    fn refuse_unfit(self, category: Category) -> Result<(), Problem> {
        let fit = self.entered(category, Timestamp::UNIX_EPOCH);
        let category = json!(category);
        let category = category.as_str().unwrap_or_default();
        let pairs = [
            ("started_at", self.started_at, fit.started_at),
            ("completed_at", self.completed_at, fit.completed_at),
            ("canceled_at", self.canceled_at, fit.canceled_at),
        ];
        let errors = pairs.into_iter().filter_map(|(field, has, fits)| {
            let (code, message) = match (has, fits) {
                (None, Some(_)) => (FieldCode::Required, format!("A {category} issue has one.")),
                (Some(_), None) => (
                    FieldCode::InvalidValue,
                    format!("A {category} issue has none."),
                ),
                _ => return None,
            };
            Some(FieldError::new(field, code, message))
        });
        let errors: Vec<_> = errors.collect();
        if errors.is_empty() {
            return Ok(());
        }
        Err(Problem::invalid(errors))
    }
}
