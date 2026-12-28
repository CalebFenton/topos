use crate::{IssueId, NotificationRow, TrashedIssue};
use jiff::Timestamp;

use super::Replica;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxItem {
    pub issue: IssueId,
    /// Non-empty, newest first. Contains only unread items when `is_unread` is true.
    pub notifications: Vec<NotificationRow>,
    /// True when the issue has unread notifications.
    pub is_unread: bool,
}

impl InboxItem {
    pub fn at(&self) -> Timestamp {
        self.notifications[0].created_at
    }

    /// The issue of news that it went to the trash; the replica has no row of it.
    pub fn trashed(&self) -> Option<&TrashedIssue> {
        self.notifications
            .iter()
            .find_map(|told| told.trashed.as_ref())
    }
}

impl Replica {
    pub fn inbox(&self) -> Vec<InboxItem> {
        // Relies on server order: unread first, then newest first.
        let mut all: Vec<InboxItem> = Vec::new();
        let is_shown =
            |told: &&NotificationRow| self.issue(told.issue_id).is_some() || told.trashed.is_some();
        for told in self.confirmed.inbox.iter().filter(is_shown) {
            let known = all.iter_mut().find(|known| known.issue == told.issue_id);
            match known {
                Some(known) if known.is_unread && told.read_at.is_some() => {}
                Some(known) => known.notifications.push(told.clone()),
                None => all.push(InboxItem {
                    issue: told.issue_id,
                    notifications: vec![told.clone()],
                    is_unread: told.read_at.is_none(),
                }),
            }
        }
        all
    }

    /// The key of an issue that the replica holds, or that the inbox shows from the trash.
    pub fn key_in_inbox(&self, issue: IssueId) -> Option<String> {
        if let Some(row) = self.issue(issue) {
            return Some(self.key_of(row));
        }
        let mut told = self.confirmed.inbox.iter();
        let trashed = told.find_map(|told| {
            let trashed = told.trashed.as_ref();
            trashed.filter(|_| told.issue_id == issue)
        })?;
        let team = self.names().team_of(trashed.team_id)?;
        Some(format!("{}-{}", team.key, trashed.number))
    }

    pub fn unread_since(&self, issue: IssueId) -> Option<Timestamp> {
        let told = self.confirmed.inbox.iter();
        let mut unread = told.filter(|told| told.issue_id == issue && told.read_at.is_none());
        unread.next().map(|told| told.created_at)
    }

    /// Adjacent unread issue by timestamp, even after `issue` has been marked read.
    pub fn unread_beside(&self, issue: IssueId, below: bool) -> Option<IssueId> {
        let inbox = self.inbox();
        let here = inbox.iter().find(|told| told.issue == issue)?;
        let here = (here.at(), here.notifications[0].id);
        let mut waiting = inbox
            .iter()
            .filter(|told| told.is_unread && told.issue != issue);
        let place = |told: &&InboxItem| (told.at(), told.notifications[0].id);
        let next = if below {
            waiting.find(|told| place(told) < here)
        } else {
            waiting.rfind(|told| place(told) > here)
        };
        next.map(|told| told.issue)
    }
}
