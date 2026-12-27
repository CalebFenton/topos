mod issue;
mod plan;
mod view;

pub use plan::{ImportCycle, ImportProject};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{
    Actor, Call, Comment, CommentId, CycleSchedule, Email, Field, FieldCode, FieldError, Link,
    LinkId, Misses, Name, Names, NewComment, NewIssue, NewLabel, NewStatus, NewView, Problem,
    PutLink, Ref, RelationType, Team, TeamId, TeamKey, User, UserId, Username,
};

/// Bulk import payload (and NDJSON export line shape). Each list may reference earlier lists
/// or existing workspace objects; sub-issues must appear after their parents.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "users": [{ "email": "ann@example.com", "name": "Ann Okafor" }],
    "teams": [{ "key": "OLD", "name": "Old team", "last_number": 40,
                "statuses": [{ "name": "Shipped", "category": "completed" }] }],
    "labels": [{ "name": "from-before" }],
    "projects": [{
        "project": { "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f30", "name": "Calmer logins",
                     "teams": ["OLD"] },
        "milestones": [{ "name": "Beta" }],
        "author": { "user": "ann@example.com", "client": "linear" },
        "created_at": "2025-02-01T00:00:00Z", "updated_at": "2025-02-01T00:00:00Z"
    }],
    "issues": [{
        "issue": { "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10", "team": "OLD",
                   "title": "Login fails after a password reset", "status": "Shipped",
                   "project": "Calmer logins", "milestone": "Beta", "assignee": "ann@example.com" },
        "number": 12, "rank": 4_294_967_296_i64,
        "author": { "user": "ann@example.com", "client": "linear" },
        "created_at": "2025-03-01T09:30:00Z", "updated_at": "2025-03-04T16:00:00Z",
        "completed_at": "2025-03-04T16:00:00Z"
    }],
    "relations": [{ "issue": "OLD-12", "type": "related", "other": "ENG-1" }],
    "links": [{
        "issue": "OLD-12", "link": { "url": "https://github.com/acme/api/pull/7" },
        "author": { "user": "ann@example.com", "client": "linear" },
        "created_at": "2025-03-02T10:00:00Z"
    }],
    "comments": [{
        "issue": "OLD-12",
        "comment": { "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f20", "body": "Seen it too." },
        "author": { "user": "ann@example.com", "client": "linear" },
        "created_at": "2025-03-02T10:00:00Z"
    }],
    "views": [{ "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f40", "name": "Old team, shipped",
                "filter": "team:OLD status:Shipped" }]
})))]
pub struct Import {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub users: Vec<ImportUser>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub teams: Vec<ImportTeam>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub labels: Vec<NewLabel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub projects: Vec<ImportProject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub issues: Vec<ImportIssue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub relations: Vec<ImportRelation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub links: Vec<ImportLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub comments: Vec<ImportComment>,
    /// Existing views (matched by `id` or `name`) are left unchanged. Invalid filters are not
    /// rejected on import and instead fail when opened.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schema(max_items = 500))]
    pub views: Vec<NewView>,
}

/// Imported user, referenced by `email`. Non-members are stored as inactive former members
/// without sign-in access; inviting the same email later activates them with their history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportUser {
    pub email: Email,
    pub name: Name,
    /// Derived from `email` if omitted or already taken.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub username: Field<Username>,
}

/// Existing teams (matched by current or former key) gain only missing statuses and otherwise
/// stay unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportTeam {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<TeamId>,
    pub key: TeamKey,
    /// Historical team keys; issue keys using them continue to resolve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub former_keys: Vec<TeamKey>,
    pub name: Name,
    /// Ordered statuses; any missing category receives the default status for a new team.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<NewStatus>,
    /// Defaults to the first status of the earliest category.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub default_status: Field<Name>,
    /// Highest issue number ever assigned (including deleted issues); new issues number above it.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = i32, minimum = 0))]
    pub last_number: Field<i32>,
    /// Ignored when the team already exists.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = CycleSchedule))]
    pub schedule: Field<CycleSchedule>,
    /// Ordered by number and date; Topos advances them to the current date.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cycles: Vec<ImportCycle>,
}

/// Existing issues are never modified.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportIssue {
    /// Must include `id` for idempotent re-runs; must omit `ref`, `blocks`, and `blocked_by`
    /// (use `relations` instead). `assignee` may be a former member.
    pub issue: NewIssue,
    /// Numeric suffix of the issue key (minimum 1).
    #[cfg_attr(feature = "schema", schema(minimum = 1))]
    pub number: i32,
    /// Historical issue keys that continue to resolve to this issue.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub former_keys: Vec<Ref>,
    /// Default: 1 (minimum 1).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = i32, minimum = 1))]
    pub description_version: Field<i32>,
    /// Manual sort rank, lowest first; spacing by `4294967296` leaves room for insertions.
    pub rank: i64,
    pub author: Author,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = String, format = DateTime))]
    pub trashed_at: Field<Timestamp>,
    /// `started_at`, `completed_at`, and `canceled_at` must match the status category.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = String, format = DateTime))]
    pub started_at: Field<Timestamp>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = String, format = DateTime))]
    pub completed_at: Field<Timestamp>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = String, format = DateTime))]
    pub canceled_at: Field<Timestamp>,
}

/// Existing relations are skipped; duplicates keep their status; cycles are reported in `left_out`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportRelation {
    pub issue: Ref,
    /// Direction from `issue` to `other`.
    pub r#type: RelationType,
    pub other: Ref,
}

/// First link per `(issue, url)` wins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportLink {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<LinkId>,
    pub issue: Ref,
    pub link: PutLink,
    pub author: Author,
    pub created_at: Timestamp,
}

/// Existing comments are never modified.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportComment {
    pub issue: Ref,
    /// Must include `id` for idempotent re-runs.
    pub comment: NewComment,
    /// Default: 1 (minimum 1).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = i32, minimum = 1))]
    pub version: Field<i32>,
    pub author: Author,
    pub created_at: Timestamp,
    /// Defaults to `created_at`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = String, format = DateTime))]
    pub updated_at: Field<Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Author {
    /// Omit for automated writes with no user.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub user: Field<Ref>,
    /// True if written by an automated agent or integration.
    #[serde(default)]
    pub agent: bool,
    /// Source program identifier, such as `linear`.
    #[cfg_attr(feature = "schema", schema(min_length = 1, max_length = 255))]
    pub client: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Imported {
    pub created: usize,
    /// Count of objects skipped because they already existed.
    pub unchanged: usize,
    /// Skipped items with reasons (differing existing issues/comments or impossible relations).
    pub left_out: Vec<String>,
}

impl Imported {
    pub fn count(&mut self, created: usize, unchanged: usize) {
        self.created += created;
        self.unchanged += unchanged;
    }
}

impl Import {
    pub fn send(&self) -> Call<Imported> {
        Call::post(["import"], self)
    }

    pub fn export() -> Call<()> {
        Call::get(["export"])
    }
}

impl From<User> for ImportUser {
    fn from(user: User) -> Self {
        let User {
            id: _,
            username,
            name,
            email,
            role: _,
            active: _,
            mail: _,
        } = user;
        Self {
            email: email.into(),
            name: stored(name),
            username: Field(Some(stored(username))),
        }
    }
}

impl ImportTeam {
    pub fn of(team: Team, former_keys: Vec<TeamKey>, last_number: i32, names: &Names) -> Self {
        let past_and_present = names.cycles_of(&team).cloned();
        let cycles = past_and_present.map(ImportCycle::from).collect();
        let Team {
            id,
            key,
            name,
            default_status,
            cycles: schedule,
            statuses,
        } = team;
        Self {
            id: Field(Some(id)),
            key: key.into(),
            former_keys,
            name: stored(name),
            statuses: statuses.into_iter().map(NewStatus::from).collect(),
            default_status: Field(Some(stored(default_status))),
            last_number: Field(Some(last_number)),
            schedule: Field(schedule),
            cycles,
        }
    }
}

fn stored<T: TryFrom<String, Error: std::fmt::Debug>>(text: String) -> T {
    T::try_from(text).expect("a stored text is a valid one")
}

fn number_in(key: &str) -> i32 {
    let (_, number) = Ref::from(key).issue_key().expect("an issue has a key");
    number
}

impl Author {
    fn of(actor: Actor, names: &Names) -> Self {
        let Actor {
            user,
            agent,
            client,
        } = actor;
        Self {
            user: Field(user.map(|user| address(&user, names))),
            agent,
            client,
        }
    }

    pub fn actor(self, names: &Names) -> Result<Actor, Problem> {
        let user = self.id(names)?.and_then(|user| names.user_of(user));
        Ok(Actor {
            user: user.map(|user| user.username.clone()),
            agent: self.agent,
            client: self.client,
        })
    }

    pub fn id(&self, names: &Names) -> Result<Option<UserId>, Problem> {
        let mut misses = Misses::default();
        let user = self.user.0.as_ref();
        let user = user.and_then(|user| misses.check("author.user", names.user(user)));
        misses.done()?;
        Ok(user.map(|user| user.id))
    }
}

/// Converts a workspace-local username to the user's cross-workspace email address.
fn address(username: &str, names: &Names) -> Ref {
    let user = names.user(&username.into());
    user.map_or(username, |user| &user.email).into()
}

impl ImportLink {
    pub fn of(link: Link, names: &Names) -> Self {
        let Link {
            id,
            issue,
            url,
            title,
            // Re-populated by the next GitHub webhook event.
            pull_request: _,
            created_by,
            created_at,
        } = link;
        Self {
            id: Field(Some(id)),
            issue: issue.into(),
            link: PutLink {
                url: stored(url),
                title: Field(title.map(|title| Some(stored(title)))),
            },
            author: Author::of(created_by, names),
            created_at,
        }
    }
}

impl ImportComment {
    pub fn id(&self) -> Result<CommentId, Problem> {
        self.comment.id.0.ok_or_else(|| no_id("comment.id"))
    }

    pub fn of(comment: Comment, names: &Names) -> Self {
        let Comment {
            id,
            issue,
            body,
            version,
            mentions: _,
            created_by,
            created_at,
            // An import has one author for a comment, the first.
            edited_by: _,
            updated_at,
            // The export leaves out a comment in the trash.
            trashed_at: _,
        } = comment;
        Self {
            issue: issue.into(),
            comment: NewComment {
                id: Field(Some(id)),
                body: stored(body),
            },
            version: Field(Some(version)),
            author: Author::of(created_by, names),
            created_at,
            updated_at: Field(Some(updated_at)),
        }
    }
}

fn no_id(field: &str) -> Problem {
    let message = "An import needs it: a second run knows the object by it.";
    Problem::invalid(vec![FieldError::new(field, FieldCode::Required, message)])
}
