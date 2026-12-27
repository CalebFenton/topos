use std::collections::{BTreeSet, HashMap};

use jiff::Timestamp;
use jiff_sqlx::ToSqlx;
use topos_api::{
    Actor, Category, DescriptionVersion, Field, FieldCode, FieldError, ImportProject, Imported,
    IssueId, IssueRow, Milestone, Miss, Misses, Name, Names, NewProject, ObjectKind, Page, Problem,
    Progress, Project, ProjectId, ProjectPatch, ProjectStatus, Reason, Ref, Rewrite,
};
use uuid::Uuid;

use crate::change::{Logged, refuse_taken};
use crate::page::whole;
use crate::tx::{Scope, Tx, WriteTx};
use crate::{Error, description, favorite, issue, milestone, names};

impl Logged for Project {
    const OBJECT: ObjectKind = ObjectKind::Project;
    const LEFT_OUT: &'static [&'static str] =
        &["description", "milestones", "progress", "updated_at"];

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

pub async fn list(tx: &mut Tx) -> Result<Page<Project>, Error> {
    let mut projects = names::load(tx).await?.projects;
    fill(tx, &mut projects).await?;
    Ok(whole(tx, projects))
}

pub async fn get(tx: &mut Tx, project: &Ref) -> Result<Project, Error> {
    let names = names::load(tx).await?;
    let project = names.project(project).map_err(Miss::in_path)?;
    filled(tx, project).await
}

pub async fn create(tx: &mut WriteTx, new: NewProject) -> Result<Project, Error> {
    let names = names::load(tx).await?;
    let project = blank(&names, new, caller(tx, &names), tx.now)?;
    refuse_taken(&names.projects, &project)?;
    insert(tx, &names, &project).await?;
    Ok(project)
}

fn caller(tx: &Tx, names: &Names) -> Actor {
    let user = tx.caller.user.and_then(|user| names.user_of(user));
    Actor {
        user: user.map(|user| user.username.clone()),
        agent: tx.caller.agent(),
        client: tx.caller.client.clone(),
    }
}

fn blank(
    names: &Names,
    new: NewProject,
    created_by: Actor,
    at: Timestamp,
) -> Result<Project, Problem> {
    let NewProject {
        id,
        name,
        teams,
        status,
        lead,
        start_date,
        target_date,
        description,
    } = new;
    let blank = Project {
        id: id.0.unwrap_or_else(ProjectId::new),
        name: String::new(),
        status: ProjectStatus::default(),
        lead: None,
        teams: Vec::new(),
        start_date: None,
        target_date: None,
        milestones: Vec::new(),
        description: None,
        description_version: 0,
        progress: Some(Progress::default()),
        created_by,
        created_at: at,
        updated_at: at,
    };
    let patch = ProjectPatch {
        name: Field(Some(name)),
        teams: Field(Some(teams)),
        status,
        lead,
        start_date,
        target_date,
        description,
        ..ProjectPatch::default()
    };
    let mut project = edited(names, &blank, patch)?;
    project.description_version = 1;
    Ok(project)
}

/// `Project` shows members by username, and its row has their ids.
fn id_of(names: &Names, username: Option<&str>) -> Option<Uuid> {
    let mut users = names.users.iter();
    let user = users.find(|user| Some(user.username.as_str()) == username);
    user.map(|user| user.id.0)
}

async fn insert(tx: &mut WriteTx, names: &Names, project: &Project) -> Result<(), Error> {
    sqlx::query!(
        "insert into projects (id, name, status, lead_id, start_date, target_date,
                               description_version, user_id, agent, client, created_at, updated_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        project.id.0,
        project.name,
        project.status as _,
        id_of(names, project.lead.as_deref()),
        project.start_date.map(ToSqlx::to_sqlx) as _,
        project.target_date.map(ToSqlx::to_sqlx) as _,
        project.description_version,
        id_of(names, project.created_by.user.as_deref()),
        project.created_by.agent,
        project.created_by.client,
        project.created_at.to_sqlx() as _,
        project.updated_at.to_sqlx() as _,
    )
    .execute(&mut *tx.db)
    .await?;
    save_teams(tx, project).await?;
    save_text(tx, project).await?;
    tx.record(Scope::default(), None, Some(project));
    milestone::insert(tx, project.id, &project.milestones).await
}

pub(crate) async fn import(
    tx: &mut WriteTx,
    names: &mut Names,
    line: ImportProject,
    done: &mut Imported,
) -> Result<(), Error> {
    let id = line.id()?;
    let ImportProject {
        project: new,
        milestones,
        description_version,
        author,
        created_at,
        updated_at,
    } = line;
    let author = author.actor(names)?;
    let new = blank(names, new, author, created_at).map_err(|problem| problem.within("project"))?;
    let mut new = Project {
        description_version: description_version.or(1),
        updated_at,
        ..new
    };
    let known = names.projects.iter_mut().find(|project| project.id == id);
    let Some(known) = known else {
        refuse_taken(&names.projects, &new)?;
        new.milestones = milestone::in_order(&new, milestones)?;
        insert(tx, names, &new).await?;
        done.count(1, 0);
        names.projects.push(new);
        return Ok(());
    };
    for milestone in milestones {
        let id = milestone.id.0;
        let is = |here: &Milestone| {
            Some(here.id) == id || here.name.eq_ignore_ascii_case(milestone.name.as_str())
        };
        if !known.milestones.iter().any(is) {
            let project = known.id.to_string().into();
            let added = milestone::create(tx, &project, milestone).await?;
            known.milestones.push(added);
        }
    }
    // Existing issues may have auto-admitted extra teams and affect progress;
    // ignore those and milestones when checking re-import equality.
    let here = filled(tx, known).await?;
    new.teams.clone_from(&here.teams);
    new.milestones.clone_from(&here.milestones);
    new.progress = here.progress;
    if new == here {
        done.count(0, 1);
    } else {
        let left = format!("project \"{}\": it is here and differs", new.name);
        done.left_out.push(left);
    }
    Ok(())
}

pub async fn update(
    tx: &mut WriteTx,
    project: &Ref,
    patch: ProjectPatch,
) -> Result<Project, Error> {
    let names = names::load(tx).await?;
    let before = names.project(project).map_err(Miss::in_path)?;
    let before = filled(tx, before).await?;
    patch.expect.check(&before)?;
    let mut after = edited(&names, &before, patch)?;
    refuse_taken(&names.projects, &after)?;
    if after == before {
        return Ok(before);
    }
    after.updated_at = tx.now;
    let gone = before.teams.iter().filter(|key| !after.teams.contains(key));
    let gone: Vec<_> = gone.cloned().collect();
    if !gone.is_empty() {
        let of = format!("of {} ", gone.join(", "));
        vacate(tx, &names, &before, Some(&gone), &of).await?;
    }
    save(tx, &names, &after).await?;
    if after.teams != before.teams {
        save_teams(tx, &after).await?;
    }
    if after.description_version != before.description_version {
        let (id, present) = (after.id.0, before.description_version);
        if description::is_step(tx, id, present, after.description.as_deref()).await? {
            sqlx::query("delete from description_versions where project_id = $1 and version = $2")
                .bind(id)
                .bind(present)
                .execute(&mut *tx.db)
                .await?;
        }
        save_text(tx, &after).await?;
    }
    tx.record(Scope::default(), Some(&before), Some(&after));
    Ok(after)
}

pub async fn delete(tx: &mut WriteTx, project: &Ref) -> Result<(), Error> {
    let names = names::load(tx).await?;
    let project = names.project(project).map_err(Miss::in_path)?;
    vacate(tx, &names, project, None, "").await?;
    favorite::remove_all(tx, &[project.id.0]).await?;
    sqlx::query!("delete from projects where id = $1", project.id.0)
        .execute(&mut *tx.db)
        .await?;
    for milestone in &project.milestones {
        tx.record(Scope::default(), Some(milestone), None);
    }
    tx.record(Scope::default(), Some(project), None);
    Ok(())
}

pub async fn versions(tx: &mut Tx, project: &Ref) -> Result<Page<DescriptionVersion>, Error> {
    let names = names::load(tx).await?;
    let project = names.project(project).map_err(Miss::in_path)?;
    let found = description::before(tx, project.id.0, project.description_version).await?;
    Ok(whole(tx, found))
}

/// Any version, the present one too: nothing else says who wrote that.
pub async fn version(
    tx: &mut Tx,
    project: &Ref,
    version: &Ref,
) -> Result<DescriptionVersion, Error> {
    let names = names::load(tx).await?;
    let id = names.project(project).map_err(Miss::in_path)?.id;
    let versions = description::before(tx, id.0, i32::MAX).await?;
    Ok(description::pick(versions, project, version)?)
}

/// Auto-adds an issue's team to its project when missing.
pub(crate) async fn admit(
    tx: &mut WriteTx,
    names: &Names,
    issues: impl Iterator<Item = &IssueRow>,
) -> Result<(), Error> {
    let places: BTreeSet<_> = issues
        .filter_map(|row| Some((row.project_id?, row.team_id)))
        .collect();
    if places.is_empty() {
        return Ok(());
    }
    for before in &names.projects {
        let mut after = before.clone();
        for (_, team) in places.iter().filter(|(project, _)| *project == before.id) {
            let team = names.team_of(*team).map(|team| &team.key);
            after
                .teams
                .extend(team.filter(|key| !before.teams.contains(key)).cloned());
        }
        if after.teams == before.teams {
            continue;
        }
        after.teams.sort_unstable();
        if !tx.keeps_times {
            after.updated_at = tx.now;
        }
        save(tx, names, &after).await?;
        save_teams(tx, &after).await?;
        tx.record(Scope::default(), Some(before), Some(&after));
    }
    Ok(())
}

fn edited(names: &Names, before: &Project, patch: ProjectPatch) -> Result<Project, Problem> {
    let ProjectPatch {
        name,
        teams,
        status,
        lead,
        start_date,
        target_date,
        description,
        description_edits,
        description_version,
        expect: _,
    } = patch;
    let mut after = before.clone();
    let mut misses = Misses::default();
    if let Some(teams) = teams.0 {
        let key = |team: &Ref| names.team(team).map(|team| team.key.clone());
        let keys: BTreeSet<_> = misses.check_all("teams", &teams, key).into_iter().collect();
        after.teams = keys.into_iter().collect();
        if teams.is_empty() {
            let message = "A project has at least one team.";
            let empty = FieldError::new("teams", FieldCode::InvalidValue, message);
            return Err(Problem::invalid(vec![empty]));
        }
    }
    match &lead.0 {
        Some(Some(user)) => {
            let found = misses.check("lead", names.active_user(user));
            after.lead = found.map(|user| user.username.clone());
        }
        Some(None) => after.lead = None,
        None => {}
    }
    misses.done()?;
    after.name = name.0.map_or(after.name, Name::into_inner);
    after.status = status.or(after.status);
    after.start_date = start_date.or(after.start_date);
    after.target_date = target_date.or(after.target_date);
    if let (Some(start), Some(target)) = (after.start_date, after.target_date)
        && target < start
    {
        return Err(Problem::invalid(vec![FieldError::new(
            "target_date",
            FieldCode::InvalidValue,
            format!("The project would start on {start} and end before it, on {target}."),
        )]));
    }
    let rewrite = Rewrite {
        whole: description.0,
        edits: description_edits.0,
        read: description_version.0,
    };
    rewrite.apply(&mut after.description, &mut after.description_version)?;
    Ok(after)
}

/// Rejects if active issues belong to `teams` (`None` = any team); trashed
/// issues are detached because they are read-only.
async fn vacate(
    tx: &mut WriteTx,
    names: &Names,
    project: &Project,
    teams: Option<&[String]>,
    of: &str,
) -> Result<(), Error> {
    let found = sqlx::query!(
        r#"select i.id as "id: IssueId", i.trashed_at is not null as "trashed!"
           from issues i join teams t on t.id = i.team_id
           where i.project_id = $1 and ($2::text[] is null or t.key = any($2)) order by i.id"#,
        project.id.0,
        teams,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let count = found.iter().filter(|issue| !issue.trashed).count();
    if count == 0 {
        let trashed: Vec<_> = found.iter().map(|issue| issue.id).collect();
        return issue::change_all(tx, names, &trashed, |row| {
            row.project_id = None;
            row.milestone_id = None;
        })
        .await;
    }
    let detail = format!(
        "{count} issues {of}are in the project \"{}\". Move them out first. To hide a project \
         that is over, set its status to `completed` or `canceled`.",
        project.name
    );
    let conflict = Problem::conflict(Reason::ProjectInUse, detail);
    Err(conflict.with("count", count).into())
}

async fn save(tx: &mut Tx, names: &Names, project: &Project) -> Result<(), Error> {
    sqlx::query!(
        "update projects set name = $2, status = $3, lead_id = $4, start_date = $5,
           target_date = $6, description_version = $7, updated_at = $8
         where id = $1",
        project.id.0,
        project.name,
        project.status as _,
        id_of(names, project.lead.as_deref()),
        project.start_date.map(ToSqlx::to_sqlx) as _,
        project.target_date.map(ToSqlx::to_sqlx) as _,
        project.description_version,
        project.updated_at.to_sqlx() as _,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

async fn save_teams(tx: &mut Tx, project: &Project) -> Result<(), Error> {
    sqlx::query!(
        "with now as (select id from teams where key = any($2)), gone as (
           delete from project_teams where project_id = $1 and team_id not in (select id from now)
         )
         insert into project_teams (project_id, team_id) select $1, id from now
         on conflict do nothing",
        project.id.0,
        &project.teams,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Stores the current description in `description_versions` rather than
/// `projects` so `names::load` stays small.
async fn save_text(tx: &mut Tx, project: &Project) -> Result<(), Error> {
    sqlx::query!(
        "insert into description_versions (project_id, version, description) values ($1, $2, $3)",
        project.id.0,
        project.description_version,
        project.description,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

async fn filled(tx: &mut Tx, project: &Project) -> Result<Project, Error> {
    let mut one = [project.clone()];
    fill(tx, &mut one).await?;
    let [project] = one;
    Ok(project)
}

async fn fill(tx: &mut Tx, projects: &mut [Project]) -> Result<(), Error> {
    let ids: Vec<_> = projects.iter().map(|project| project.id.0).collect();
    let texts = sqlx::query!(
        r#"select p.id as "id: ProjectId", v.description from projects p
           join description_versions v on v.object = p.id and v.version = p.description_version
           where p.id = any($1)"#,
        &ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut texts: HashMap<_, _> = texts
        .into_iter()
        .map(|row| (row.id, row.description))
        .collect();
    let counts = sqlx::query!(
        r#"select i.project_id as "id!: ProjectId", s.category as "category: Category",
                  count(*) as "issues!"
           from issues i join statuses s on s.id = i.status_id
           where i.project_id = any($1) and i.trashed_at is null group by 1, 2"#,
        &ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    for project in projects {
        project.description = texts.remove(&project.id).flatten();
        let mut progress = Progress::default();
        for count in counts.iter().filter(|count| count.id == project.id) {
            progress.add(count.category, count.issues);
        }
        project.progress = Some(progress);
    }
    Ok(())
}
