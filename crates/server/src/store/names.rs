use std::sync::{Arc, PoisonError};

use sqlx::types::Json;
use topos_api::Names;

use crate::store::Error;
use crate::store::tx::Tx;

/// Loads all non-issue workspace metadata in one query, reusing the `names_seq`
/// cache when unchanged. Uses `json` rather than `jsonb` (~3x faster), which
/// preserves duplicate object keys instead of deduplicating them: do not shadow
/// column names in subqueries.
pub async fn load(tx: &mut Tx) -> Result<Names, Error> {
    let (workspace, me) = (tx.caller.workspace, tx.caller.user);
    let kept = tx.kept.take();
    if let Some((seq, kept)) = &kept {
        let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, names)) = kept.get(&workspace).filter(|(at, _)| at == seq) {
            let names = Names::clone(names);
            return Ok(Names { me, ..names });
        }
    }
    let Json(names) = sqlx::query_scalar!(
        r#"select json_build_object(
             'workspace', (select json_build_object('id', w.id, 'slug', w.slug, 'name', w.name)
               from workspaces w),
             'teams', (select coalesce(json_agg(r order by r.key), '[]') from (
               select t.*, d.name as default_status,
                 (select json_agg(s order by s.position) from statuses s where s.team_id = t.id)
                   as statuses
               from teams t join statuses d on d.id = t.default_status_id) r),
             'team_keys', (select coalesce(json_agg(json_build_array(k.team_id, k.key)), '[]')
               from team_keys k),
             'labels', (select coalesce(json_agg(l order by lower(l.name), l.id), '[]')
               from labels l),
             'views', (select coalesce(json_agg(v order by lower(v.name), v.id), '[]')
               from views v),
             'projects', (select coalesce(json_agg(r order by lower(r.name), r.id), '[]') from (
               select p.*, lead.username as lead,
                 json_build_object('user', creator.username, 'agent', p.agent, 'client', p.client)
                   as created_by,
                 (select json_agg(t.key order by t.key)
                  from project_teams pt join teams t on t.id = pt.team_id
                  where pt.project_id = p.id) as teams,
                 (select coalesce(json_agg(r order by r.position), '[]')
                  from (select m.*, p.name as project from milestones m
                        where m.project_id = p.id) r) as milestones
               from projects p left join members lead on lead.id = p.lead_id
               left join members creator on creator.id = p.user_id) r),
             'cycles', (select coalesce(json_agg(r order by r.team, r.number), '[]') from (
               select c.*, t.key as team from cycles c join teams t on t.id = c.team_id) r),
             'users', (select coalesce(json_agg(r order by lower(r.username), r.id), '[]') from (
               select m.*, u.email, m.removed_at is null as active
               from members m join users u on u.id = m.id) r),
             'usernames', (select coalesce(json_agg(json_build_array(n.user_id, n.username)), '[]')
               from usernames n)
           ) as "names!: Json<Names>""#
    )
    .fetch_one(&mut *tx.db)
    .await?;
    if let Some((seq, kept)) = kept {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        // Do not overwrite a newer cached `Names` with an older snapshot.
        if kept.get(&workspace).is_none_or(|(at, _)| *at < seq) {
            kept.insert(workspace, (seq, Arc::new(names.clone())));
        }
    }
    Ok(Names { me, ..names })
}
