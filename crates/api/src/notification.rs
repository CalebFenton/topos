use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::problem::open_enum;
use crate::{Actor, Call, CommentId, Field, IssueId, NotificationId, Page, Ref, TeamId, UserId};

/// Inbox entry visible only to the notified member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Notification {
    pub id: NotificationId,
    pub reason: NotificationReason,
    /// Issue key.
    pub issue: String,
    pub title: String,
    /// True for news that the issue went to the trash, while it is there.
    pub trashed: bool,
    pub comment: Option<CommentId>,
    /// Plain-text excerpt of `comment` with Markdown stripped.
    pub text: Option<String>,
    pub actor: Actor,
    pub created_at: Timestamp,
    /// `null` while unread.
    pub read_at: Option<Timestamp>,
    pub url: String,
}

open_enum!(
    /// Notification trigger in precedence order (one notification per recipient per write):
    /// `mentioned` (newly `@`-mentioned), `assigned` (newly assigned), `review` (moved to or
    /// created in a review status by the recipient's agent, or moved by a PR on a followed issue),
    /// `changed` (title or description edited after the recipient marked it as read, once per
    /// mark), `commented` (comment on a followed issue), `closed` (followed issue completed or
    /// canceled). A person who created an issue or a comment also hears of each time that an
    /// agent edits its text (`changed`), closes it (`closed`), merges it into another issue
    /// (`commented`, with the comment there), or moves it or a file of theirs to the trash
    /// (`trashed`, `file_trashed`).
    NotificationReason {
        Mentioned,
        Assigned,
        Review,
        Changed,
        Commented,
        Closed,
        Trashed,
        FileTrashed,
    }
);

impl NotificationReason {
    /// `of_comment` is whether the notification names a comment.
    pub const fn did(self, of_comment: bool) -> &'static str {
        match self {
            Self::Mentioned => "mentioned you",
            Self::Assigned => "assigned it to you",
            Self::Review => "moved it to review",
            Self::Changed if of_comment => "changed your comment",
            Self::Changed => "changed its title or description",
            Self::Commented => "commented",
            Self::Closed => "closed it",
            Self::Trashed if of_comment => "deleted your comment",
            Self::Trashed => "moved it to the trash",
            Self::FileTrashed => "deleted your file",
            Self::Unknown => "changed it",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationRow {
    pub id: NotificationId,
    pub issue_id: IssueId,
    pub reason: NotificationReason,
    pub comment_id: Option<CommentId>,
    pub text: Option<String>,
    pub created_by_user_id: Option<UserId>,
    pub created_by_is_agent: bool,
    pub created_by_client: String,
    pub created_at: Timestamp,
    pub read_at: Option<Timestamp>,
    /// Set as `Notification::trashed` is: the browser holds no row of an issue in the trash.
    pub trashed: Option<TrashedIssue>,
}

/// Fields of an issue that cannot change while it is in the trash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedIssue {
    pub team_id: TeamId,
    pub number: i32,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "read": true, "issues": ["ENG-1"] })))]
pub struct NotificationsPatch {
    pub read: bool,
    /// Limit to notifications for these issues (max 500); omit to affect all.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<Ref>, max_items = 500))]
    pub issues: Field<Vec<Ref>>,
    /// Cutoff `createdAt` timestamp so newer notifications remain unread.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub until: Field<Timestamp>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct NotificationQuery {
    /// `true` for those that are not read, `false` for those that are, and both without it.
    pub unread: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct InboxState {
    pub unread: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Followers {
    /// Usernames notified on comments and closure.
    pub followers: Vec<String>,
}

impl Notification {
    pub fn list(query: &NotificationQuery) -> Call<Page<Self>> {
        Call::get(["notifications"]).query(query)
    }

    pub fn update(patch: &NotificationsPatch) -> Call<InboxState> {
        Call::patch(["notifications"], patch)
    }
}

impl Followers {
    pub fn follow(issue: &Ref, follows: bool) -> Call<Self> {
        let path = ["issues", issue.as_str(), "subscription"];
        if follows {
            Call::put(path)
        } else {
            Call::delete(path)
        }
    }
}
