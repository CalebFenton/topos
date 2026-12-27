use rustc_hash::{FxHashMap, FxHashSet};
use topos_api::{Favorite, IssueId, IssueRow, Names, NotificationRow, Ref, SyncRows, TeamId};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    pub names: Names,
    pub issues: FxHashMap<IssueId, IssueRow>,
    pub favorites: Vec<Favorite>,
    pub inbox: Vec<NotificationRow>,
    numbers: FxHashMap<(TeamId, i32), IssueId>,
    /// Former keys (after team moves and merges) and trashed issues, matching `SyncRows::other_numbers`.
    other_numbers: FxHashMap<(TeamId, i32), IssueId>,
}

impl Rows {
    pub fn named(&self, issue: &Ref) -> Option<IssueId> {
        if let Some(id) = issue.id().map(IssueId) {
            let mut others = self.other_numbers.values();
            let known = self.issues.contains_key(&id) || others.any(|other| *other == id);
            return known.then_some(id);
        }
        let (team, number) = issue.issue_key()?;
        let number = (self.names.team(&team.into()).ok()?.id, number);
        let found = self.numbers.get(&number);
        found.or_else(|| self.other_numbers.get(&number)).copied()
    }

    /// The server sends the numbers of a trashed issue, and no row.
    pub(crate) fn trashed(&self) -> impl Iterator<Item = IssueId> {
        let named = self.other_numbers.values().copied();
        named.filter(|id| !self.issues.contains_key(id))
    }

    pub fn merge(&mut self, rows: SyncRows) {
        let SyncRows {
            names,
            issues,
            gone,
            other_numbers,
            favorites,
            inbox,
        } = rows;
        if let Some(inbox) = inbox {
            self.inbox = inbox;
        }
        if let Some(favorites) = favorites {
            self.favorites = favorites;
        }
        if let Some(names) = names {
            let me = self.names.me;
            self.names = Names { me, ..*names };
        }
        if !self.other_numbers.is_empty() {
            let come = issues.iter().map(|row| row.id);
            let changed: FxHashSet<_> = come.chain(gone.iter().copied()).collect();
            self.other_numbers.retain(|_, id| !changed.contains(id));
        }
        let others = other_numbers.into_iter();
        self.other_numbers
            .extend(others.map(|(team, number, id)| ((team, number), id)));
        for row in issues {
            let (id, number) = (row.id, (row.team_id, row.number));
            let before = self.issues.insert(id, row);
            if let Some(before) = before.map(|row| (row.team_id, row.number))
                && before != number
            {
                self.numbers.remove(&before);
            }
            self.numbers.insert(number, id);
        }
        for id in gone {
            if let Some(row) = self.issues.remove(&id) {
                self.numbers.remove(&(row.team_id, row.number));
            }
        }
    }
}
