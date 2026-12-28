use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit as _};
use jiff::Timestamp;
use sha2::{Digest as _, Sha256};
use topos_api::{Problem, ProblemType, Role, TokenId, TokenKind, UserId, WorkspaceId};
use uuid::Uuid;

use crate::store::tx::WriteTx;
use crate::store::{Error, Store};

#[derive(Clone, Debug)]
pub struct Caller {
    pub(super) workspace: WorkspaceId,
    pub(super) workspace_slug: String,
    /// `None` for system (`topos`) and external program (GitHub) callers.
    pub(super) user: Option<UserId>,
    /// `None` for browser sessions and internal `topos` writes; external programs use `TokenKind::Agent`.
    pub(super) token: Option<TokenKind>,
    /// Of the member whose session or token this is, whatever the kind of the token. `None` for
    /// external programs and for people who are not members yet.
    pub(super) role: Option<Role>,
    pub(super) client: String,
    /// Token or session ID; scopes idempotency keys and rate limits.
    pub(super) credential: Uuid,
    /// The HTTP request, for the change log. `None` for background tasks and the operator.
    pub(super) request_id: Option<Uuid>,
}

impl Caller {
    /// Internal system caller for background tasks.
    pub(super) fn topos(workspace: WorkspaceId, workspace_slug: String) -> Self {
        Self {
            workspace,
            workspace_slug,
            user: None,
            token: None,
            role: Some(Role::Admin),
            client: "topos".to_owned(),
            credential: Uuid::nil(),
            request_id: None,
        }
    }

    pub(super) fn program(workspace: WorkspaceId, workspace_slug: String, client: String) -> Self {
        Self {
            token: Some(TokenKind::Agent),
            role: None,
            client,
            ..Self::topos(workspace, workspace_slug)
        }
    }

    /// Logs the changes of this caller under the request with this `X-Request-Id`.
    #[must_use]
    pub fn in_request(self, id: Uuid) -> Self {
        Self {
            request_id: Some(id),
            ..self
        }
    }

    pub fn workspace(&self) -> WorkspaceId {
        self.workspace
    }

    pub fn workspace_slug(&self) -> &str {
        &self.workspace_slug
    }

    pub fn credential(&self) -> Uuid {
        self.credential
    }

    pub fn user(&self) -> Option<UserId> {
        self.user
    }

    /// Of a caller that sent a request, where one without a user is GitHub.
    pub fn attribution(&self) -> Attribution {
        let (credential_kind, client_name) = match (self.user, self.token) {
            (None, _) => ("github", "github"),
            (Some(_), None) => ("session", BROWSER),
            (Some(_), Some(TokenKind::Person)) => ("person", self.client.as_str()),
            (Some(_), Some(TokenKind::Agent)) => ("agent", self.client.as_str()),
            (Some(_), Some(TokenKind::ReadOnly)) => ("read_only", self.client.as_str()),
        };
        Attribution {
            workspace_id: Some(self.workspace.0),
            user_id: self.user.map(|user| user.0),
            credential_id: self.user.map(|_| self.credential),
            credential_kind,
            client_name: client_name.to_owned(),
        }
    }

    /// Checks write permission early, before reading the request body.
    pub fn may_write(&self) -> Result<(), Problem> {
        if self.token == Some(TokenKind::ReadOnly) {
            let detail = "This token only reads. Use one of kind `agent`.";
            return Err(Problem::new(ProblemType::Forbidden, detail));
        }
        Ok(())
    }

    pub(super) fn agent(&self) -> bool {
        self.token == Some(TokenKind::Agent)
    }

    /// An admin in person: in a browser, or with a token of kind `person`.
    pub(super) fn admin(&self) -> bool {
        let in_person = matches!(self.token, None | Some(TokenKind::Person));
        in_person && self.role == Some(Role::Admin)
    }
}

/// Who sent a request, for the log and for `telemetry.requests`.
#[derive(Clone, Debug)]
pub struct Attribution {
    /// `None` for a session outside a workspace.
    pub workspace_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub credential_id: Option<Uuid>,
    pub credential_kind: &'static str,
    pub client_name: String,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub(super) id: Uuid,
    pub(super) user: UserId,
    pub(super) email: String,
    request_id: Option<Uuid>,
}

impl Session {
    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn attribution(&self) -> Attribution {
        Attribution {
            workspace_id: None,
            user_id: Some(self.user.0),
            credential_id: Some(self.id),
            credential_kind: "session",
            client_name: BROWSER.to_owned(),
        }
    }

    /// As `Caller::in_request`, for the workspaces that the person joins.
    #[must_use]
    pub fn in_request(self, id: Uuid) -> Self {
        Self {
            request_id: Some(id),
            ..self
        }
    }
}

type Place = (WorkspaceId, String, Role);

pub(super) const BROWSER: &str = "web";

/// Looks up credentials on every request so revocations and removals take effect immediately.
impl Store {
    pub async fn list_workspaces(&self) -> Result<Vec<Caller>, Error> {
        let workspaces = sqlx::query!(
            r#"select id as "id!: WorkspaceId", slug as "slug!" from list_workspaces()"#
        )
        .fetch_all(&self.pool)
        .await?;
        let topos = workspaces.into_iter();
        let topos = topos.map(|workspace| Caller::topos(workspace.id, workspace.slug));
        Ok(topos.collect())
    }

    pub async fn authenticate_token(&self, secret: &str) -> Result<Caller, Error> {
        let refused = |detail: &str| {
            let detail = format!("{detail} Make another in Topos and run `toposctl auth login`.");
            Problem::new(ProblemType::Unauthenticated, detail)
        };
        let hash = secret_hash(secret);
        let holder = sqlx::query!(
            r#"select token_id as "token_id!: TokenId", token_name as "token_name!",
                      token_kind as "token_kind!: TokenKind", expires_at,
                      user_id as "user_id!: UserId", active as "active!",
                      workspace_id as "workspace_id!: WorkspaceId",
                      workspace_slug as "workspace_slug!",
                      role as "role!: Role"
               from authenticate_token($1)"#,
            hash.as_slice(),
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| {
            refused("Topos does not know this token: it is wrong, it was revoked, or its user left the workspace.")
        })?;
        if !holder.active {
            return Err(refused("This token's user left the workspace.").into());
        }
        if holder
            .expires_at
            .is_some_and(|at| at.to_jiff() <= Timestamp::now())
        {
            return Err(refused("This token has expired.").into());
        }
        Ok(Caller {
            workspace: holder.workspace_id,
            workspace_slug: holder.workspace_slug,
            user: Some(holder.user_id),
            token: Some(holder.token_kind),
            role: Some(holder.role),
            client: holder.token_name,
            credential: holder.token_id.0,
            request_id: None,
        })
    }

    pub async fn authenticate_session(&self, secret: &str) -> Result<Session, Error> {
        Ok(self.session(secret, None).await?.0)
    }

    /// Also the caller in `workspace`: `None` when it is missing and when the user is not a member,
    /// which nobody is told apart.
    pub async fn session_in(
        &self,
        secret: &str,
        workspace: &str,
    ) -> Result<(Session, Option<Caller>), Error> {
        let (session, place) = self.session(secret, Some(workspace)).await?;
        let caller = place.map(|(id, slug, role)| session.caller(id, slug, Some(role)));
        Ok((session, caller))
    }

    async fn session(
        &self,
        secret: &str,
        workspace: Option<&str>,
    ) -> Result<(Session, Option<Place>), Error> {
        let hash = secret_hash(secret);
        let holder = sqlx::query!(
            r#"select session_id as "session_id!", user_id as "user_id!: UserId", email as "email!",
                      workspace_id as "workspace_id?: WorkspaceId", workspace_slug,
                      role as "role: Role"
               from authenticate_session($1, $2)"#,
            hash.as_slice(),
            workspace,
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| {
            Problem::new(
                ProblemType::Unauthenticated,
                "You are signed out. Sign in again.",
            )
        })?;
        let session = Session {
            id: holder.session_id,
            user: holder.user_id,
            email: holder.email,
            request_id: None,
        };
        let place = holder.workspace_id.zip(holder.workspace_slug);
        let place = place.zip(holder.role);
        Ok((session, place.map(|((id, slug), role)| (id, slug, role))))
    }
}

impl Session {
    pub(super) fn caller(
        &self,
        workspace: WorkspaceId,
        workspace_slug: String,
        role: Option<Role>,
    ) -> Caller {
        Caller {
            workspace,
            workspace_slug,
            user: Some(self.user),
            token: None,
            role,
            client: BROWSER.to_owned(),
            credential: self.id,
            request_id: self.request_id,
        }
    }
}

/// Type-level proof of a human workspace member (not an agent), required by
/// account and workspace mutations.
#[derive(Debug)]
pub struct Person {
    pub(super) id: UserId,
    admin: bool,
}

#[derive(Debug)]
pub struct Admin(());

impl WriteTx {
    pub fn person(&self) -> Result<Person, Problem> {
        let forbidden = |detail| Err(Problem::new(ProblemType::Forbidden, detail));
        if self.caller.agent() {
            return forbidden(
                "This is for a person, and a token of kind `agent` is not one. Ask your person to do \
                 it in Topos.",
            );
        }
        match self.caller.user.filter(|_| self.caller.role.is_some()) {
            Some(id) => Ok(Person {
                id,
                admin: self.caller.admin(),
            }),
            None => forbidden("This is for a member of the workspace."),
        }
    }

    pub fn admin(&self) -> Result<Admin, Problem> {
        self.person()?.admin()
    }

    /// Unlike `admin`, true for the agents of an admin: they move issues from another tracker.
    pub(super) fn may_number_issues(&self) -> Result<(), Problem> {
        if self.caller.user.is_some() && self.caller.role == Some(Role::Admin) {
            return Ok(());
        }
        let detail = "Only an admin or an agent of one sets the `number` of a new issue. Leave it \
                      out, and the issue gets the next number of its team.";
        Err(Problem::new(ProblemType::Forbidden, detail))
    }
}

impl Person {
    pub(super) fn admin(&self) -> Result<Admin, Problem> {
        if self.admin {
            return Ok(Admin(()));
        }
        let detail = "Only an admin can do this. The list of users says who is one.";
        Err(Problem::new(ProblemType::Forbidden, detail))
    }
}

pub(super) fn new_secret(prefix: &str) -> String {
    format!("{prefix}{}", BASE64_URL_SAFE_NO_PAD.encode(random::<32>()))
}

pub(super) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system has random bytes");
    bytes
}

/// SHA-256 without key stretching is sufficient because secrets have 256 bits of entropy.
pub(super) fn secret_hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret).into()
}

pub(super) fn signer(key: &[u8]) -> Hmac<Sha256> {
    Hmac::new_from_slice(key).expect("a key of any length is one")
}
