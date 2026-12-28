mod account;
mod actor;
mod call;
mod change;
#[cfg(feature = "client")]
mod client;
mod comment;
mod cycle;
mod expect;
mod favorite;
mod field;
mod file;
pub mod filter;
mod github;
mod id;
mod invitation;
mod issue;
mod label;
mod link;
mod names;
mod notification;
mod page;
mod piece;
mod problem;
mod project;
mod reference;
#[cfg(feature = "replica")]
pub mod replica;
mod search;
mod sync;
mod team;
mod telemetry;
mod text;
mod token;
mod user;
mod view;
mod workspace;

pub use account::{
    AcceptInvitation, Account, CodeRequest, Membership, PendingInvitation, SignIn, SignInCode,
    SignInCodeChallenge, SignOut,
};
pub use actor::Actor;
pub use call::{Call, Method, Request, percent_encoded};
pub use change::{Change, Changes, ChangesQuery, ObjectKind, Op, Phrase, phrases};
#[cfg(feature = "client")]
pub use client::{Answer, Client, ClientError, Response, TryError};
pub use comment::{Comment, CommentBody, CommentPatch, CommentQuery, CommentVersion, NewComment};
pub use cycle::{Cycle, CycleSchedule, CycleState};
pub use expect::Expect;
pub use favorite::Favorite;
pub use field::Field;
pub use file::{File, FileQuery, NewFile};
pub use filter::Filter;
pub use github::{Branch, GitHub, GitHubDeliveryResult, GitHubEvent, PullRequest, Repository};
pub use id::{
    CodeId, CommentId, CycleId, FileId, IssueId, LabelId, LinkId, MilestoneId, NotificationId,
    ProjectId, StatusId, TeamId, TokenId, UserId, ViewId, WorkspaceId,
};
pub use invitation::{Invitation, Invitations, NewInvitations};
pub use issue::{
    CreateIssueQuery, DescriptionVersion, Issue, IssueContext, IssuePatch, IssueQuery,
    IssueRelationKind, IssueRow, Issues, IssuesPatch, MarkRead, Markdown, MergeIssue, NewIssue,
    NewIssues, Parts, Place, Priority, ReadBy, ReadMark, RelatedIssue, RelationType, Rewrite, Sort,
    SubIssues, TextEdit, Times, ranks_between,
};
pub use label::{Color, Label, LabelPatch, NewLabel};
pub use link::{Link, LinkUrl, NewLink, PullRequestState};
pub use names::{Names, UnresolvedRef, UnresolvedRefs};
pub use notification::{
    Followers, InboxState, Notification, NotificationQuery, NotificationReason, NotificationRow,
    NotificationsPatch, TrashedIssue,
};
pub use page::Page;
pub use piece::{Piece, pieces};
pub use problem::{FieldCode, FieldViolation, Problem, ProblemType};
pub use project::{
    Milestone, MilestonePatch, NewMilestone, NewProject, Progress, Project, ProjectPatch,
    ProjectStatus,
};
pub use reference::Ref;
pub use search::{MatchedIn, SearchPage, SearchQuery, SearchResult, SimilarQuery};
pub use sync::{SyncEvent, SyncPage, SyncPageQuery, SyncRows, SyncStreamQuery};
pub use team::{
    Category, NewStatus, NewTeam, Position, Status, StatusDelete, StatusPatch, Team, TeamPatch,
};
pub use telemetry::{
    AutosaveOutcome, ClientEvent, ClientEventKind, ClientSurface, CommandTrigger,
    ConflictResolution, DraftOutcome, LinkTelemetry, SimilarAction, TOPOS_CLIENT_COMMAND,
    TOPOS_CLIENT_SESSION, TOPOS_CLIENT_SURFACE, TelemetryBatch,
};
pub use text::{Email, FileName, Name, TeamKey, Title, Username};
pub use token::{NewToken, Token, TokenKind};
pub use user::{Role, User, UserPatch};
pub use view::{GroupBy, Layout, NewView, View, ViewPatch};
pub use workspace::{CurrentToken, Me, Workspace, WorkspacePatch};

pub const IDEMPOTENCY_KEY: &str = "Idempotency-Key";
pub const IDEMPOTENCY_REPLAYED: &str = "Idempotency-Replayed";
pub const TOPOS_SEQ: &str = "Topos-Seq";
pub const TIME_ZONE: &str = "Time-Zone";
/// Workspace slug header required for browser sessions; tokens carry their workspace.
pub const TOPOS_WORKSPACE: &str = "Topos-Workspace";
