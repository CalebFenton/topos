//! Writes the schema `telemetry` (docs/telemetry.md). Its rows are the operator's: no workspace
//! is set, and nothing here takes the lock of one.

use std::net::IpAddr;

use jiff::Timestamp;
use jiff_sqlx::ToSqlx as _;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::store::caller::Attribution;
use crate::store::{Error, Store};

/// One row of `telemetry.requests`, and one line of the log.
#[derive(Clone, Debug, Default)]
pub struct RequestRow {
    pub id: Uuid,
    pub started_at: Timestamp,
    pub method: String,
    pub http_route: Option<String>,
    pub operation_id: Option<String>,
    pub path: String,
    pub query: Option<String>,
    pub status_code: u16,
    pub duration_ms: i32,
    pub response_bytes: Option<i64>,
    pub seq: Option<i64>,
    pub replayed: bool,
    pub problem_type: Option<String>,
    pub problem_fields: Option<Vec<String>>,
    pub problem_detail: Option<String>,
    pub caller: Option<Attribution>,
    pub client_surface: Option<&'static str>,
    pub client_command: Option<String>,
    pub client_address: Option<IpAddr>,
    pub user_agent: Option<String>,
    pub client_session: Option<String>,
}

/// One row of `telemetry.events`.
#[derive(Clone, Debug)]
pub struct EventRow {
    pub request_id: Uuid,
    pub ordinal: i16,
    pub workspace_id: Uuid,
    pub user_id: Option<Uuid>,
    pub client_session: Option<String>,
    pub occurred_at: Timestamp,
    pub received_at: Timestamp,
    pub event_name: &'static str,
    pub properties: Value,
}

fn column<'a, R, T>(rows: &'a [R], value: impl Fn(&'a R) -> T) -> Vec<T> {
    rows.iter().map(value).collect()
}

/// Of the caller, when the request had one.
fn of_caller<'a, T>(
    rows: &'a [RequestRow],
    value: impl Fn(&'a Attribution) -> Option<T>,
) -> Vec<Option<T>> {
    column(rows, |row| row.caller.as_ref().and_then(&value))
}

impl Store {
    pub async fn insert_requests(&self, build: &str, rows: &[RequestRow]) -> Result<(), Error> {
        sqlx::query!(
            "insert into telemetry.requests (
               build, id, started_at, method, http_route, operation_id, path, query, status_code,
               duration_ms, response_bytes, seq, replayed, problem_type, problem_detail,
               workspace_id, user_id, credential_id, credential_kind, client_name, client_surface,
               client_command, user_agent, client_session, client_address, problem_fields)
             select $1, id, started_at, method, http_route, operation_id, path, query, status_code,
               duration_ms, response_bytes, seq, replayed, problem_type, problem_detail,
               workspace_id, user_id, credential_id, credential_kind, client_name, client_surface,
               client_command, user_agent, client_session, client_address::inet,
               case when problem_fields is not null
                 then array(select jsonb_array_elements_text(problem_fields)) end
             from unnest(
               $2::uuid[], $3::timestamptz[], $4::text[], $5::text[], $6::text[], $7::text[],
               $8::text[], $9::int2[], $10::int4[], $11::int8[], $12::int8[], $13::bool[],
               $14::text[], $15::text[], $16::uuid[], $17::uuid[], $18::uuid[], $19::text[],
               $20::text[], $21::text[], $22::text[], $23::text[], $24::text[], $25::text[],
               $26::jsonb[]) as r(
               id, started_at, method, http_route, operation_id, path, query, status_code,
               duration_ms, response_bytes, seq, replayed, problem_type, problem_detail,
               workspace_id, user_id, credential_id, credential_kind, client_name, client_surface,
               client_command, user_agent, client_session, client_address, problem_fields)",
            build,
            &column(rows, |row| row.id) as _,
            &column(rows, |row| row.started_at.to_sqlx()) as _,
            &column(rows, |row| row.method.as_str()) as _,
            &column(rows, |row| row.http_route.as_deref()) as _,
            &column(rows, |row| row.operation_id.as_deref()) as _,
            &column(rows, |row| row.path.as_str()) as _,
            &column(rows, |row| row.query.as_deref()) as _,
            &column(rows, |row| row.status_code.cast_signed()) as _,
            &column(rows, |row| row.duration_ms) as _,
            &column(rows, |row| row.response_bytes) as _,
            &column(rows, |row| row.seq) as _,
            &column(rows, |row| row.replayed) as _,
            &column(rows, |row| row.problem_type.as_deref()) as _,
            &column(rows, |row| row.problem_detail.as_deref()) as _,
            &of_caller(rows, |caller| caller.workspace_id) as _,
            &of_caller(rows, |caller| caller.user_id) as _,
            &of_caller(rows, |caller| caller.credential_id) as _,
            &of_caller(rows, |caller| Some(caller.credential_kind)) as _,
            &of_caller(rows, |caller| Some(caller.client_name.as_str())) as _,
            &column(rows, |row| row.client_surface) as _,
            &column(rows, |row| row.client_command.as_deref()) as _,
            &column(rows, |row| row.user_agent.as_deref()) as _,
            &column(rows, |row| row.client_session.as_deref()) as _,
            &column(rows, |row| row.client_address.map(|ip| ip.to_string())) as _,
            // An array of arrays wants all of one length.
            &column(rows, |row| row
                .problem_fields
                .as_ref()
                .map(|all| json!(all))) as _,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn insert_events(&self, rows: &[EventRow]) -> Result<(), Error> {
        sqlx::query!(
            "insert into telemetry.events (request_id, ordinal, workspace_id, user_id,
               client_session, occurred_at, received_at, event_name, properties)
             select * from unnest($1::uuid[], $2::int2[], $3::uuid[], $4::uuid[], $5::text[],
               $6::timestamptz[], $7::timestamptz[], $8::text[], $9::jsonb[])",
            &column(rows, |row| row.request_id) as _,
            &column(rows, |row| row.ordinal) as _,
            &column(rows, |row| row.workspace_id) as _,
            &column(rows, |row| row.user_id) as _,
            &column(rows, |row| row.client_session.as_deref()) as _,
            &column(rows, |row| row.occurred_at.to_sqlx()) as _,
            &column(rows, |row| row.received_at.to_sqlx()) as _,
            &column(rows, |row| row.event_name) as _,
            &column(rows, |row| &row.properties) as _,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Deletes what is older than 90 days.
    pub(super) async fn prune_telemetry(&self) -> Result<(), Error> {
        sqlx::query!("select telemetry.prune()")
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
