mod complete;
mod days;
mod matches;
mod parse;

use jiff::Timestamp;
use jiff::civil::Date;

pub use complete::{Completion, quoted};
pub use days::{Clock, Span};
pub use parse::FIELDS;

use crate::{
    Category, CycleId, IssueId, LabelId, LinkUrl, MilestoneId, Names, Priority, ProjectId, Ref,
    StatusId, TeamId, UserId,
};

/// Conjunction of terms; all must hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub terms: Vec<Term>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    pub negated: bool,
    pub test: Test,
}

/// Disjunction over values. Never matches an empty field unless `None` is in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Test {
    Key(Vec<IssueId>),
    Team(Vec<TeamId>),
    Status(Vec<StatusId>),
    Category(Vec<Category>),
    Priority(Vec<Priority>),
    Assignee(Vec<Option<UserId>>),
    Creator(Vec<UserId>),
    Label(Vec<Option<LabelId>>),
    ByAgent(Vec<bool>),
    /// Whether a person read the current title and description.
    Read(Vec<bool>),
    Parent(Vec<Option<IssueId>>),
    Project(Vec<Option<ProjectId>>),
    Milestone(Vec<Option<MilestoneId>>),
    Cycle(Vec<Option<CycleId>>),
    /// Open issue waiting on an open issue.
    Blocked(Vec<bool>),
    /// Open issue that an open issue waits on.
    Blocking(Vec<bool>),
    Link(Vec<Option<Address>>),
    Created(Vec<Span<Timestamp>>),
    Updated(Vec<Span<Timestamp>>),
    Completed(Vec<Span<Timestamp>>),
    /// Completed or canceled timestamp.
    Closed(Vec<Span<Timestamp>>),
    Due(Vec<Option<Span<Date>>>),
    Estimate(Vec<Option<Span<i32>>>),
    /// Omitted `trashed` filters default to `[false]`.
    Trashed(Vec<bool>),
    /// Lowercased substring matched against issue title.
    Title(String),
    /// `or` alternatives within a group or top-level filter.
    Any(Vec<Filter>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Url(LinkUrl),
    /// Host suffix match: `github.com` matches `gist.github.com`.
    Site(String),
}

pub struct Scope<'a> {
    pub names: &'a Names,
    pub issue: &'a dyn Fn(&Ref) -> Option<IssueId>,
    pub clock: Clock<'a>,
}

const MAX_LENGTH: usize = 10_000;
const MAX_TERMS: usize = 50;
const MAX_VALUES: usize = 200;
