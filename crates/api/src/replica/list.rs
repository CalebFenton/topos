use std::iter;
use std::ops::Range;

use crate::{
    Category, Color, Filter, GroupBy, IssueId, Layout, Sort, Status, StatusId, Team, TeamId, View,
};
use rustc_hash::FxHashMap;

use super::Replica;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub filter: String,
    pub sort: Sort,
    pub group_by: GroupBy,
    pub layout: Layout,
}

impl Default for Listing {
    fn default() -> Self {
        Self {
            filter: String::new(),
            sort: View::SORT,
            group_by: GroupBy::default(),
            layout: Layout::default(),
        }
    }
}

impl From<&View> for Listing {
    fn from(view: &View) -> Self {
        Self {
            filter: view.filter.clone(),
            sort: view.sort,
            group_by: view.group_by,
            layout: view.layout,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    pub rows: Vec<Row>,
    pub groups: Vec<Group>,
    pub listing: Listing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Index into `List::groups`. Unused in `Layout::Board`.
    Heading(usize),
    Issue(IssueId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    /// `None` for a group that is no status, such as the matches of a search.
    pub status: Option<(Category, Color)>,
    pub count: usize,
    /// Index into `List::rows` of this group's heading (or first issue in `Layout::Board`).
    pub start: usize,
}

impl Group {
    pub fn status_in<'a>(&self, team: &'a Team) -> Option<&'a Status> {
        team.statuses.iter().find(|status| self.has(status))
    }

    fn has(&self, status: &Status) -> bool {
        self.category() == Some(status.category) && self.name == status.name
    }

    pub fn category(&self) -> Option<Category> {
        self.status.as_ref().map(|(category, _)| *category)
    }

    pub fn is(&self, other: &Self) -> bool {
        self.category() == other.category() && self.name == other.name
    }
}

impl List {
    pub fn new(replica: &Replica, listing: &Listing, filter: &Filter) -> Self {
        let layout = listing.layout;
        let group_by = match layout {
            Layout::List => listing.group_by,
            Layout::Board => GroupBy::Workflow,
        };
        let statuses = Statuses::new(replica, group_by, |team, status| {
            layout == Layout::List || filter.admits(team, status)
        });
        let category = |status| {
            let known = statuses.category_of.get(&status);
            known.copied().unwrap_or(Category::Backlog)
        };
        let status = |issue| replica.issue(issue).map(|row| row.status_id);
        let mut order: Vec<_> = replica
            .issues()
            .filter_map(|issue| {
                // An issue can arrive a moment before its new status.
                let group = *statuses.group_of.get(&issue.status_id)?;
                let shown = filter.matches(issue, category, status);
                let group = if group_by == GroupBy::None { 0 } else { group };
                shown.then(|| (group, listing.sort.rank(issue), issue.id))
            })
            .collect();
        order.sort_unstable();
        // As `Sort::compare`: the ties of an order that goes down go down by id.
        if listing.sort.is_down() {
            let ties = order.chunk_by_mut(|a, b| (a.0, a.1) == (b.0, b.1));
            ties.for_each(<[_]>::reverse);
        }

        let mut groups = statuses.groups;
        if group_by == GroupBy::None {
            groups.clear();
        }
        let mut rows = Vec::with_capacity(order.len() + groups.len());
        for (group, _, issue) in order {
            if let Some(counted) = groups.get_mut(group) {
                if counted.count == 0 && layout == Layout::List {
                    counted.start = rows.len();
                    rows.push(Row::Heading(group));
                }
                counted.count += 1;
            }
            rows.push(Row::Issue(issue));
        }
        if layout == Layout::Board {
            let mut start = 0;
            for group in &mut groups {
                group.start = start;
                start += group.count;
            }
        }
        Self {
            rows,
            groups,
            listing: listing.clone(),
        }
    }

    pub fn panes(&self) -> Vec<Range<usize>> {
        match self.listing.layout {
            Layout::List => iter::once(0..self.rows.len()).collect(),
            Layout::Board => {
                let groups = self.groups.iter();
                groups.map(|g| g.start..g.start + g.count).collect()
            }
        }
    }

    pub fn issues(&self) -> usize {
        match self.listing.layout {
            Layout::List => {
                let headings = self.groups.iter().filter(|group| group.count > 0);
                self.rows.len() - headings.count()
            }
            Layout::Board => self.rows.len(),
        }
    }

    pub fn place(&self, issue: IssueId) -> Option<usize> {
        self.rows.iter().position(|row| *row == Row::Issue(issue))
    }
}

struct Statuses {
    groups: Vec<Group>,
    group_of: FxHashMap<StatusId, usize>,
    /// Covers every status, including those excluded from `groups`, for filter predicates on related issues.
    category_of: FxHashMap<StatusId, Category>,
}

impl Statuses {
    fn new(replica: &Replica, order: GroupBy, admitted: impl Fn(TeamId, &Status) -> bool) -> Self {
        let teams = replica.names().teams.iter();
        let all = teams.clone().flat_map(|team| &team.statuses);
        let category_of = all.map(|status| (status.id, status.category)).collect();
        let mut statuses: Vec<_> = teams
            .flat_map(|team| team.statuses.iter().map(|status| (team.id, status)))
            .filter(|(team, status)| admitted(*team, status))
            .map(|(_, status)| {
                let rank = if order == GroupBy::Workflow {
                    (status.category as i32, status.position)
                } else {
                    let category = match status.category {
                        Category::Started => 0,
                        Category::Unstarted => 1,
                        Category::Backlog => 2,
                        Category::Completed => 3,
                        Category::Canceled => 4,
                    };
                    (category, -status.position)
                };
                ((rank, &status.name), status)
            })
            .collect();
        statuses.sort_unstable_by_key(|(place, _)| *place);

        let mut groups: Vec<Group> = Vec::new();
        let mut group_of = FxHashMap::default();
        for (_, status) in statuses {
            let known = groups.iter().position(|group| group.has(status));
            let place = known.unwrap_or_else(|| {
                groups.push(Group {
                    name: status.name.clone(),
                    status: Some((status.category, status.color.clone())),
                    count: 0,
                    start: 0,
                });
                groups.len() - 1
            });
            group_of.insert(status.id, place);
        }
        Self {
            groups,
            group_of,
            category_of,
        }
    }
}
