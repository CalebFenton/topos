use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::replica::RequestError;
use topos_api::{
    Actor, Change, ChangesQuery, Comment, CommentQuery, File, IssueContext, IssueId, Link,
    ObjectKind, Op, Ref,
};

use crate::saved_text::{Text, take};
use crate::session::Workspace;

#[derive(Clone, Copy, PartialEq)]
pub struct Details {
    /// `None` until loaded so an unloaded description cannot be overwritten with empty text.
    pub text: Signal<Option<Text>>,
    /// Oldest first; `files` and `history` use the same order.
    pub comments: Signal<Vec<Comment>>,
    pub links: Signal<Vec<Link>>,
    pub files: Signal<Vec<File>>,
    pub history: Signal<Vec<Change>>,
    /// Usernames.
    pub followers: Signal<Vec<String>>,
    pub refused: Signal<Option<String>>,
}

impl Details {
    pub fn text_written(self, issue: IssueId, version: i32) -> Option<(Actor, Timestamp)> {
        let history = self.history.read();
        let wrote = |change: &&Change| {
            let written = change.changed.get("descriptionVersion");
            // Filter out history entries carried over from issues merged into this one.
            change.id == issue.0 && written.is_some_and(|written| written["to"] == version)
        };
        let change = history.iter().rev().find(wrote)?;
        Some((change.actor.clone(), change.at))
    }

    /// How many issues were merged into this one.
    pub fn merged(self, issue: IssueId) -> usize {
        let history = self.history.read();
        let ends = history.iter().filter(|change| {
            change.object == ObjectKind::Issue && change.op == Op::Delete && change.id != issue.0
        });
        ends.count()
    }

    pub fn take_comment(mut self, new: Comment) {
        let place = self.comments.peek().iter().position(|old| old.id == new.id);
        let mut comments = self.comments.write();
        match place {
            Some(place) => comments[place] = new,
            None => comments.push(new),
        }
    }
}

pub fn use_details(issue: IssueId) -> Details {
    let workspace: Workspace = use_context();
    let details = Details {
        text: use_signal(|| None),
        comments: use_signal(Vec::new),
        links: use_signal(Vec::new),
        files: use_signal(Vec::new),
        history: use_signal(Vec::new),
        followers: use_signal(Vec::new),
        refused: use_signal(|| None),
    };
    use_context_provider(|| details);
    // Track `row.read` alongside `updatedAt` because marking read does not bump `updatedAt`.
    let updated = use_memo(move || {
        let replica = workspace.replica.read();
        replica.issue(issue).map(|row| (row.updated_at, row.read))
    });
    let read_to = use_signal(|| 0);
    use_resource(move || {
        updated.read();
        let mut refused = details.refused;
        async move {
            let read = async {
                read_context(workspace, issue, details).await?;
                read_history(workspace, issue, details, read_to).await
            };
            refused.set(read.await.err().map(|error| error.to_string()));
        }
    });
    details
}

async fn read_context(
    workspace: Workspace,
    issue: IssueId,
    mut details: Details,
) -> Result<(), RequestError> {
    let named = Ref::from(issue.to_string());
    let context = workspace.read(IssueContext::get(&named)).await?;
    let (mut comments, mut cursor) = (context.comments, context.next_cursor);
    while cursor.is_some() {
        let query = CommentQuery {
            limit: Some(200),
            cursor,
        };
        let page = workspace.read(Comment::list(&named, &query)).await?;
        comments.extend(page.items);
        cursor = page.next_cursor;
    }
    let text = Text {
        markdown: context.issue.description.unwrap_or_default(),
        version: context.issue.description_version,
    };
    take(details.text, text);
    // Skip signal writes when unchanged to avoid unnecessary re-renders.
    if *details.links.peek() != context.links {
        details.links.set(context.links);
    }
    if *details.followers.peek() != context.followers {
        details.followers.set(context.followers);
    }
    if *details.files.peek() != context.files {
        details.files.set(context.files);
    }
    if *details.comments.peek() != comments {
        details.comments.set(comments);
    }
    Ok(())
}

async fn read_history(
    workspace: Workspace,
    issue: IssueId,
    mut details: Details,
    mut read_to: Signal<i64>,
) -> Result<(), RequestError> {
    loop {
        let query = ChangesQuery {
            after: *read_to.peek(),
            issue: Some(issue.to_string().into()),
            limit: Some(200),
            ..ChangesQuery::default()
        };
        let page = workspace.read(Change::list(&query)).await?;
        read_to.set(page.next_after);
        if !page.items.is_empty() {
            details.history.write().extend(page.items);
        }
        if page.next_after == page.head {
            return Ok(());
        }
    }
}
