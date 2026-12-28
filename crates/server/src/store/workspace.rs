use sqlx::PgPool;
use topos_api::{
    Name, ObjectKind, Problem, ProblemType, Role, TokenId, TokenKind, User, UserId, Workspace,
    WorkspaceId, WorkspacePatch,
};
use uuid::Uuid;

use crate::store::caller::{Admin, new_secret, secret_hash};
use crate::store::change::Logged;
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Caller, Error, user};

impl Logged for Workspace {
    const OBJECT: ObjectKind = ObjectKind::Workspace;

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.slug.clone())
    }
}

pub async fn get(tx: &mut Tx) -> Result<Workspace, Error> {
    let workspace = sqlx::query_as!(
        Workspace,
        r#"select id as "id: WorkspaceId", slug, name from workspaces"#
    );
    Ok(workspace.fetch_one(&mut *tx.db).await?)
}

pub async fn update(
    tx: &mut WriteTx,
    _by: &Admin,
    patch: WorkspacePatch,
) -> Result<Workspace, Error> {
    let WorkspacePatch { name, expect } = patch;
    let before = get(tx).await?;
    expect.check(&before)?;
    let after = Workspace {
        name: name.0.map_or_else(|| before.name.clone(), Name::into_inner),
        ..before.clone()
    };
    sqlx::query!("update workspaces set name = $1", after.name)
        .execute(&mut *tx.db)
        .await?;
    tx.record(Scope::default(), Some(&before), Some(&after));
    Ok(after)
}

#[derive(Clone, Debug)]
pub struct NewWorkspace {
    pub slug: String,
    pub name: String,
    pub email: String,
    pub username: String,
    pub person: String,
    pub token: String,
    pub agent: bool,
}

/// Creates a workspace, its first admin, and an initial token using the
/// table-owner role (bypasses RLS).
pub async fn create(owner: &PgPool, new: NewWorkspace) -> Result<String, Error> {
    let workspace = Workspace {
        id: WorkspaceId::new(),
        slug: new.slug,
        name: new.name,
    };
    let topos = Caller::topos(workspace.id, workspace.slug.clone());
    let mut tx = WriteTx::open(owner, topos, "".into(), None, None).await?;
    sqlx::query!(
        "insert into workspaces (id, slug, name) values ($1, $2, $3)",
        workspace.id.0,
        workspace.slug,
        workspace.name,
    )
    .execute(&mut *tx.db)
    .await?;
    let user = sqlx::query_scalar!(
        r#"insert into users (id, email) values ($1, lower($2))
           on conflict (email) do update set email = excluded.email
           returning id as "id: UserId""#,
        UserId::new().0,
        new.email,
    )
    .fetch_one(&mut *tx.db)
    .await?;
    // Construct `User` directly rather than reading back because `owner` bypasses RLS.
    let admin = User {
        id: user,
        username: new.username,
        name: new.person,
        email: new.email.to_lowercase(),
        role: Role::Admin,
        active: true,
        mail: false,
    };
    user::save(&mut tx, &admin).await?;
    let secret = new_secret("topos_");
    let hash = secret_hash(&secret);
    let kind = if new.agent {
        TokenKind::Agent
    } else {
        TokenKind::Person
    };
    sqlx::query!(
        "insert into tokens (id, user_id, name, kind, secret_hash) values ($1, $2, $3, $4, $5)",
        TokenId::new().0,
        user.0,
        new.token,
        kind as _,
        hash.as_slice(),
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(Scope::default(), None, Some(&workspace));
    tx.record(Scope::default(), None, Some(&admin));
    tx.finish(201, Vec::new()).await?;
    Ok(secret)
}

#[derive(Clone, Debug)]
pub struct OperatorToken {
    pub workspace: String,
    pub user: String,
    pub name: Name,
    pub kind: TokenKind,
}

/// Mints a workspace API token for an active member using the table-owner role.
pub async fn create_token(owner: &PgPool, new: OperatorToken) -> Result<String, Error> {
    let found: Option<(Uuid, String)> =
        sqlx::query_as("select id, slug from workspaces where lower(slug) = lower($1)")
            .bind(&new.workspace)
            .fetch_optional(owner)
            .await?;
    let Some((workspace_id, slug)) = found else {
        let detail = format!("No workspace \"{}\".", new.workspace);
        return Err(Problem::new(ProblemType::NotFound, detail).into());
    };
    let member: Option<Uuid> = sqlx::query_scalar(
        "select m.id from members m join users u on u.id = m.id
         where m.workspace_id = $1 and m.removed_at is null
           and (lower(m.username) = lower($2) or lower(u.email) = lower($2))",
    )
    .bind(workspace_id)
    .bind(&new.user)
    .fetch_optional(owner)
    .await?;
    let Some(user_id) = member else {
        let detail = format!("No active member \"{}\" in {slug}.", new.user);
        return Err(Problem::new(ProblemType::NotFound, detail).into());
    };
    let topos = Caller::topos(WorkspaceId(workspace_id), slug);
    let mut tx = WriteTx::open(owner, topos, "".into(), None, None).await?;
    let name = new.name.into_inner();
    // The owner sees every workspace, and the same person may be in more than one.
    let taken: Option<String> = sqlx::query_scalar(
        "select name from tokens
         where workspace_id = $1 and user_id = $2 and lower(name) = lower($3)",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(&name)
    .fetch_optional(&mut *tx.db)
    .await?;
    if let Some(existing) = taken {
        return Err(Problem::name_taken("token", existing).into());
    }
    let secret = new_secret("topos_");
    let hash = secret_hash(&secret);
    sqlx::query(
        "insert into tokens (id, user_id, name, kind, secret_hash) values ($1, $2, $3, $4, $5)",
    )
    .bind(TokenId::new().0)
    .bind(user_id)
    .bind(name)
    .bind(new.kind)
    .bind(hash.as_slice())
    .execute(&mut *tx.db)
    .await?;
    tx.finish(201, Vec::new()).await?;
    Ok(secret)
}

/// Advances `last_issue_number` and `seq` past any values issued after the
/// backup was taken and inserts a `reset` log row so clients resync from scratch.
pub async fn after_restore(owner: &PgPool) -> Result<(), Error> {
    sqlx::query!(
        "with teams as (
           update teams set last_issue_number = last_issue_number + 1000
         ), jumped as (
           update workspaces set seq = seq + 1000000, names_seq = seq + 1000000
           returning id, slug, seq
         )
         insert into changes (workspace_id, seq, created_at, actor_is_agent, actor_client, object,
                              object_id, handle, op, changed)
         select id, seq, now(), false, 'topos', 'workspace', id, slug, 'reset', '{}' from jumped"
    )
    .execute(owner)
    .await?;
    Ok(())
}
