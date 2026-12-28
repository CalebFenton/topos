use jiff::Timestamp;
use jiff_sqlx::ToSqlx as _;
use topos_api::{
    CurrentToken, FieldCode, FieldViolation, NewToken, Page, Problem, ProblemType, Ref, Token,
    TokenId, TokenKind,
};

use crate::store::Error;
use crate::store::caller::{Person, new_secret, secret_hash};
use crate::store::page::whole;
use crate::store::tx::{Tx, WriteTx};

pub async fn list(tx: &mut Tx) -> Result<Page<Token>, Error> {
    let tokens = own(tx).await?;
    Ok(whole(tx, tokens))
}

async fn own(tx: &mut Tx) -> Result<Vec<Token>, Error> {
    let rows = sqlx::query!(
        r#"select id as "id: TokenId", name, kind as "kind: TokenKind",
                  created_at, last_used_at, expires_at
           from tokens where user_id = $1 order by lower(name)"#,
        tx.caller.user as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let tokens = rows.into_iter().map(|row| Token {
        id: row.id,
        name: row.name,
        kind: row.kind,
        created_at: row.created_at.to_jiff(),
        last_used_at: row.last_used_at.map(jiff_sqlx::Timestamp::to_jiff),
        expires_at: row.expires_at.map(jiff_sqlx::Timestamp::to_jiff),
        secret: None,
    });
    Ok(tokens.collect())
}

pub(super) async fn mine(tx: &mut Tx) -> Result<Option<CurrentToken>, Error> {
    let id = TokenId(tx.caller.credential);
    let token = own(tx).await?.into_iter().find(|token| token.id == id);
    Ok(token.map(|token| CurrentToken {
        name: token.name,
        kind: token.kind,
        expires_at: token.expires_at,
    }))
}

pub async fn get(tx: &mut Tx, token: &Ref) -> Result<Token, Error> {
    let itself = TokenId(tx.caller.credential);
    let named = |found: &Token| {
        (token.as_str().eq_ignore_ascii_case("me") && found.id == itself)
            || token.names(found.id.0, &found.name)
    };
    let found = own(tx).await?.into_iter().find(named);
    let missing = || {
        let detail = format!("You have no token \"{token}\". `GET /tokens` has them all.");
        Problem::new(ProblemType::NotFound, detail)
    };
    Ok(found.ok_or_else(missing)?)
}

/// Tokens cannot mint new tokens so a leaked token cannot outlive its own revocation.
pub async fn create(tx: &mut WriteTx, by: &Person, new: NewToken) -> Result<Token, Error> {
    let NewToken {
        name,
        kind,
        expires_at,
    } = new;
    if tx.caller.token.is_some() {
        let detail = "A token cannot make a token. Do it in the browser, on the page Tokens.";
        return Err(Problem::new(ProblemType::Forbidden, detail).into());
    }
    let expires_at = expires_at.0;
    if expires_at.is_some_and(|at: Timestamp| at <= tx.now) {
        let error = FieldViolation::new("expiresAt", FieldCode::InvalidValue, "It is in the past.");
        return Err(Problem::invalid(vec![error]).into());
    }
    let secret = new_secret("topos_");
    let token = Token {
        id: TokenId::new(),
        name: name.into_inner(),
        kind,
        created_at: tx.now,
        last_used_at: None,
        expires_at,
        secret: Some(secret.clone()),
    };
    let same = |other: &Token| other.name.to_lowercase() == token.name.to_lowercase();
    if let Some(other) = own(tx).await?.into_iter().find(same) {
        return Err(Problem::name_taken("token", other.name).into());
    }
    let hash = secret_hash(&secret);
    sqlx::query!(
        "insert into tokens (id, user_id, name, kind, secret_hash, created_at, expires_at)
         values ($1, $2, $3, $4, $5, $6, $7)",
        token.id.0,
        by.id.0,
        token.name,
        token.kind as _,
        hash.as_slice(),
        token.created_at.to_sqlx() as _,
        token.expires_at.map(Timestamp::to_sqlx) as _,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(token)
}

pub async fn delete(tx: &mut WriteTx, token: &Ref) -> Result<(), Error> {
    let found = get(tx, token).await?;
    if found.id.0 != tx.caller.credential {
        tx.person()?;
    }
    sqlx::query!("delete from tokens where id = $1", found.id.0)
        .execute(&mut *tx.db)
        .await?;
    Ok(())
}
