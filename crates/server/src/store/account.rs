//! Pre-workspace account operations via `SECURITY DEFINER` SQL functions.

use jiff::{SignedDuration, Timestamp};
use topos_api::{
    AcceptInvitation, Account, CodeId, Email, FieldCode, FieldViolation, Membership,
    PendingInvitation, Problem, ProblemType, Role, SignIn, SignInCodeChallenge, UserId,
    WorkspaceId,
};
use uuid::Uuid;

use crate::store::caller::{Caller, new_secret, random, secret_hash};
use crate::store::tx::Answer;
use crate::store::{Error, Session, Store, invitation, user};

/// Must match the expiry interval enforced in the database.
const CODE_LIFE: SignedDuration = SignedDuration::from_mins(10);

impl Store {
    pub async fn request_code(
        &self,
        email: &Email,
    ) -> Result<(SignInCodeChallenge, Option<String>), Error> {
        let sent = SignInCodeChallenge {
            id: CodeId::new(),
            expires_at: Timestamp::now() + CODE_LIFE,
        };
        let digits = format!("{:08}", u64::from_le_bytes(random()) % 100_000_000);
        let hash = code_hash(sent.id, &digits);
        let kept = sqlx::query!(
            r#"select retry_after, invited as "invited!" from request_code($1, $2, $3)"#,
            sent.id.0,
            email.as_str(),
            hash.as_slice(),
        )
        .fetch_one(&self.pool)
        .await?;
        if let Some(seconds) = kept.retry_after {
            let detail = format!("Four codes for one address in 10 minutes. Wait {seconds} s.");
            return Err(Problem {
                retry_after: u64::try_from(seconds).ok(),
                ..Problem::new(ProblemType::RateLimited, detail)
            }
            .into());
        }
        Ok((sent, kept.invited.then_some(digits)))
    }

    pub async fn sign_in(&self, sign_in: &SignIn) -> Result<String, Error> {
        let hash = code_hash(sign_in.id, &sign_in.code.0);
        let secret = new_secret("");
        let secret_hash = secret_hash(&secret);
        let right = sqlx::query_scalar!(
            r#"select sign_in($1, $2, $3, $4, $5) as "right!""#,
            sign_in.id.0,
            hash.as_slice(),
            UserId::new().0,
            Uuid::now_v7(),
            secret_hash.as_slice(),
        )
        .fetch_one(&self.pool)
        .await?;
        if right {
            return Ok(secret);
        }
        let message = "This code is wrong, or it no longer works. A code works for 10 minutes and \
                       for five tries. Ask for a new one if you are not sure.";
        let error = FieldViolation::new("code", FieldCode::InvalidValue, message);
        Err(Problem::invalid(vec![error]).into())
    }

    pub async fn sign_out(&self, session: &Session, everywhere: bool) -> Result<(), Error> {
        sqlx::query!("select sign_out($1, $2)", session.id, everywhere)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn account(&self, session: &Session) -> Result<Account, Error> {
        let mut account = Account {
            email: session.email.clone(),
            workspaces: Vec::new(),
            invitations: Vec::new(),
        };
        for place in self.places(session).await? {
            let Place {
                slug, name, role, ..
            } = place;
            match place.invited_by.zip(place.expires_at) {
                None => account.workspaces.push(Membership { slug, name, role }),
                Some((invited_by, expires_at)) => account.invitations.push(PendingInvitation {
                    slug,
                    name,
                    role,
                    invited_by,
                    expires_at: expires_at.to_jiff(),
                }),
            }
        }
        Ok(account)
    }

    pub async fn join(&self, session: &Session, accept: AcceptInvitation) -> Result<Answer, Error> {
        let slug = accept.workspace_slug.clone();
        // The body names the workspace, so a wrong one is a wrong field and not a missing page.
        let wrong = || {
            let message = not_invited(&slug).detail;
            Problem::invalid(vec![FieldViolation::new(
                "workspaceSlug",
                FieldCode::UnknownReference,
                message,
            )])
        };
        let caller = self.invited(session, &slug).await?.ok_or_else(wrong)?;
        self.write(&caller, None, 201, async |tx| {
            let role = invitation::take(tx, &session.email).await?;
            let role = role.ok_or_else(wrong)?;
            user::join(tx, session, role, accept).await
        })
        .await
    }

    pub async fn decline(&self, session: &Session, workspace: &str) -> Result<Answer, Error> {
        let caller = self.invited(session, workspace).await?;
        let caller = caller.ok_or_else(|| not_invited(workspace))?;
        self.write(&caller, None, 204, async |tx| {
            let role = invitation::take(tx, &session.email).await?;
            role.map(drop).ok_or_else(|| not_invited(workspace).into())
        })
        .await
    }

    async fn invited(&self, session: &Session, workspace: &str) -> Result<Option<Caller>, Error> {
        let mut places = self.places(session).await?.into_iter();
        let place = places
            .find(|place| place.expires_at.is_some() && place.slug.eq_ignore_ascii_case(workspace));
        Ok(place.map(|place| session.caller(place.workspace_id, place.slug, None)))
    }

    async fn places(&self, session: &Session) -> Result<Vec<Place>, Error> {
        let places = sqlx::query_as!(
            Place,
            r#"select workspace_id as "workspace_id!: WorkspaceId", slug as "slug!", name as "name!",
                      role as "role!: Role", invited_by, expires_at
               from list_user_workspaces($1)"#,
            session.user.0,
        );
        Ok(places.fetch_all(&self.pool).await?)
    }
}

/// Workspace membership (`expiresAt` is `None`) or pending invitation (`Some`).
struct Place {
    workspace_id: WorkspaceId,
    slug: String,
    name: String,
    role: Role,
    invited_by: Option<String>,
    expires_at: Option<jiff_sqlx::Timestamp>,
}

fn not_invited(workspace: &str) -> Problem {
    let detail = format!("No workspace \"{workspace}\" invites your address now.");
    Problem::new(ProblemType::NotFound, detail)
}

/// Includes `id` as a salt so identical 8-digit codes hash differently;
/// brute force is bounded by expiry and the 5-try limit.
fn code_hash(id: CodeId, digits: &str) -> [u8; 32] {
    secret_hash(&format!("{id} {digits}"))
}
