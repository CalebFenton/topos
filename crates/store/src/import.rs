//! Additive, idempotent workspace import and export: existing objects are never
//! overwritten so partial imports can be re-run safely.

use std::collections::HashMap;

use topos_api::{
    Author, Color, FieldCode, FieldError, Import, ImportProject, ImportTeam, ImportUser, Imported,
    IssueId, Miss, Name, Names, NewLabel, NewView, Problem, Reason, Ref, Role, Status, StatusId,
    Team, TeamId, TeamKey, User, UserId, Username,
};

use crate::tx::{Scope, Tx, WriteTx};
use crate::{
    Admin, Error, comment, cycle, issue, label, link, names, project, status, team, user, view,
};

pub async fn import(tx: &mut WriteTx, _by: &Admin, import: Import) -> Result<Imported, Error> {
    let Import {
        users,
        teams,
        labels,
        projects,
        issues,
        relations,
        links,
        comments,
        views,
    } = import;
    tx.keeps_times = true;
    let mut done = Imported::default();
    let mut names = names::load(tx).await?;
    for user in users {
        let created = add_user(tx, &mut names, user).await?;
        done.count(created.into(), (!created).into());
    }
    for (place, team) in teams.into_iter().enumerate() {
        let created = add_team(tx, &names, team).await;
        let created = created.map_err(|error| within(error, "teams", place))?;
        done.count(created.into(), (!created).into());
        names = names::load(tx).await?;
    }
    for new in labels {
        let known = names.label(&new.name.clone().into_inner().into()).is_ok();
        if !known {
            names.labels.push(label::create(tx, new).await?);
        }
        done.count((!known).into(), known.into());
    }
    // Mark all members active in local `names` so imported projects and issues
    // can reference former members.
    for user in &mut names.users {
        user.active = true;
    }
    for (place, new) in projects.into_iter().enumerate() {
        let added = project::import(tx, &mut names, new, &mut done).await;
        added.map_err(|error| within(error, "projects", place))?;
    }
    if !issues.is_empty() {
        issue::import(tx, &names, issues, &mut done).await?;
    }
    if !relations.is_empty() {
        issue::import_relations(tx, &names, relations, &mut done).await?;
    }
    if !links.is_empty() {
        link::import(tx, &names, links, &mut done).await?;
    }
    if !comments.is_empty() {
        comment::import(tx, &names, comments, &mut done).await?;
    }
    for new in views {
        view::import(tx, &mut names, new, &mut done).await?;
    }
    Ok(done)
}

fn within(error: Error, list: &str, place: usize) -> Error {
    match error {
        Error::Refused(problem) => problem.within(&format!("{list}[{place}]")).into(),
        error @ Error::Database(_) => error,
    }
}

/// Imports missing users as inactive (`active: false`) so they cannot sign in
/// without an invitation.
async fn add_user(tx: &mut WriteTx, names: &mut Names, user: ImportUser) -> Result<bool, Error> {
    let ImportUser {
        email,
        name,
        username,
    } = user;
    if names
        .users
        .iter()
        .any(|known| known.email == email.as_str())
    {
        return Ok(false);
    }
    let id = sqlx::query_scalar!(
        r#"select person_with($1, $2) as "id!: UserId""#,
        email.as_str(),
        UserId::new().0,
    );
    let taken = |name: &str| names.usernames.iter().any(|(_, other)| other == name);
    let wanted = username
        .0
        .unwrap_or_else(|| Username::of_email(email.as_str()));
    let user = User {
        id: id.fetch_one(&mut *tx.db).await?,
        username: wanted.free(taken).into_inner(),
        name: name.into_inner(),
        email: email.as_str().to_owned(),
        role: Role::Member,
        active: false,
        mail: true,
    };
    user::save(tx, &user).await?;
    tx.record(Scope::default(), None, Some(&user));
    names.usernames.push((user.id, user.username.clone()));
    names.users.push(user);
    Ok(true)
}

async fn add_team(tx: &mut WriteTx, names: &Names, mut new: ImportTeam) -> Result<bool, Error> {
    let cycles = std::mem::take(&mut new.cycles);
    let last_number = new.last_number.0.unwrap_or_default();
    let former_keys: Vec<_> = new
        .former_keys
        .iter()
        .cloned()
        .map(TeamKey::into_inner)
        .collect();
    let known = names.team(&new.key.clone().into_inner().into()).ok();
    let team = if let Some(team) = known {
        for new in new.statuses {
            let name = new.name.as_str().into();
            match names.status(team, &name) {
                Ok(known) if known.category == new.category => {}
                Ok(known) => return Err(other_category(team, known).into()),
                Err(_) => {
                    status::create(tx, &team.key.as_str().into(), new).await?;
                }
            }
        }
        team.id
    } else {
        let team = team::insert(tx, whole_team(new)?).await?;
        cycle::import(tx, &team, cycles).await?;
        team.id
    };
    for key in &former_keys {
        team::refuse_taken(names, team, key)?;
    }
    sqlx::query!(
        "with kept as (
           insert into team_keys (key, team_id) select key, $1 from unnest($2::text[]) key
           on conflict do nothing
         )
         update teams set last_issue_number = greatest(last_issue_number, $3) where id = $1",
        team.0,
        &former_keys,
        last_number,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(known.is_none())
}

fn other_category(team: &Team, status: &Status) -> Problem {
    let detail = format!(
        "Team {} has a status \"{}\" of another category. Give one of them another name.",
        team.key, status.name
    );
    Problem {
        existing: Some(status.name.clone()),
        ..Problem::conflict(Reason::NameTaken, detail)
    }
}

fn whole_team(new: ImportTeam) -> Result<Team, Problem> {
    let ImportTeam {
        id,
        key,
        former_keys: _,
        name,
        statuses: given,
        default_status,
        last_number: _,
        schedule,
        cycles: _,
    } = new;
    let given = given.into_iter().map(|new| Status {
        id: new.id.0.unwrap_or_else(StatusId::new),
        name: new.name.into_inner(),
        category: new.category,
        position: 0,
        color: new.color.or(Color::default()),
        review: new.review.or(false),
    });
    let mut statuses: Vec<_> = given.collect();
    for status in team::standard_statuses() {
        if !statuses.iter().any(|has| has.category == status.category) {
            statuses.push(status);
        }
    }
    for (status, position) in statuses.iter_mut().zip(0..) {
        status.position = position;
    }
    let default = match default_status.0.map(Name::into_inner) {
        Some(name) => statuses.iter().find(|status| status.name == name),
        None => statuses.iter().min_by_key(|status| status.category),
    };
    let default = default.ok_or_else(|| {
        let message = "It is not the name of one of `statuses`.";
        let error = FieldError::new("default_status", FieldCode::InvalidValue, message);
        Problem::invalid(vec![error])
    })?;
    let default_status = default.name.clone();
    Ok(Team {
        id: id.0.unwrap_or_else(TeamId::new),
        key: key.into_inner(),
        name: name.into_inner(),
        default_status,
        cycles: schedule.0,
        statuses,
    })
}

/// Exports one page of single-object `Import` entries; omits per-user favorites,
/// and sub-issues may precede their parents.
pub async fn export(
    tx: &mut Tx,
    after: Option<IssueId>,
) -> Result<(Vec<Import>, Option<IssueId>), Error> {
    let names = names::load(tx).await?;
    let mut lines = Vec::new();
    if after.is_none() {
        let numbers = sqlx::query!(r#"select id as "id: TeamId", last_issue_number from teams"#);
        let numbers = numbers.fetch_all(&mut *tx.db).await?;
        let numbers = numbers
            .into_iter()
            .map(|row| (row.id, row.last_issue_number));
        lines = small_objects(&names, &numbers.collect());
        let projects = project::list(tx).await?.items.into_iter();
        let projects = projects.map(|project| ImportProject::of(project, &names));
        lines.extend(each(projects.collect(), |line| &mut line.projects));
    }
    let (issues, next) = issue::export(tx, &names, after).await?;
    let ids = issues.iter().filter_map(|(line, _)| line.issue.id.0);
    let ids: Vec<_> = ids.map(|id| id.0).collect();
    let (issues, relations): (Vec<_>, Vec<_>) = issues.into_iter().unzip();
    let relations = relations.into_iter().flatten().collect();
    let urls = link::export(tx, &names, &ids).await?;
    let comments = comment::export(tx, &names, &ids).await?;
    lines.extend(each(issues, |line| &mut line.issues));
    lines.extend(each(relations, |line| &mut line.relations));
    lines.extend(each(urls, |line| &mut line.links));
    lines.extend(each(comments, |line| &mut line.comments));
    Ok((lines, next))
}

fn small_objects(names: &Names, numbers: &HashMap<TeamId, i32>) -> Vec<Import> {
    let users = names.users.iter().cloned().map(ImportUser::from);
    let teams = names.teams.iter().map(|team| {
        let keys = names.team_keys.iter();
        let former = keys.filter(|(id, key)| *id == team.id && *key != team.key);
        let former = former.map(|(_, key)| key.clone().into()).collect();
        ImportTeam::of(team.clone(), former, numbers[&team.id], names)
    });
    let labels = names.labels.iter().cloned().map(NewLabel::from);
    let views = names.views.iter().cloned().map(NewView::from);
    let mut lines = each(users.collect(), |line| &mut line.users);
    lines.extend(each(teams.collect(), |line| &mut line.teams));
    lines.extend(each(labels.collect(), |line| &mut line.labels));
    lines.extend(each(views.collect(), |line| &mut line.views));
    lines
}

fn each<T>(objects: Vec<T>, list: fn(&mut Import) -> &mut Vec<T>) -> Vec<Import> {
    let lines = objects.into_iter().map(|object| {
        let mut line = Import::default();
        list(&mut line).push(object);
        line
    });
    lines.collect()
}

pub(crate) struct Lines {
    list: &'static str,
    seen: usize,
    errors: Vec<FieldError>,
}

impl Lines {
    pub fn of(list: &'static str) -> Self {
        Self {
            list,
            seen: 0,
            errors: Vec::new(),
        }
    }

    pub fn next<T>(&mut self, line: Result<T, Problem>) -> Option<T> {
        let list = self.list;
        let part = format!("{list}[{}]", self.seen);
        self.seen += 1;
        line.map_err(|problem| self.errors.extend(problem.within(&part).errors))
            .ok()
    }

    pub fn done(self) -> Result<(), Problem> {
        if self.errors.is_empty() {
            return Ok(());
        }
        Err(Problem::invalid(self.errors))
    }
}

pub(crate) fn whose(
    names: &Names,
    issues: &issue::Named,
    issue: &Ref,
    author: &Author,
) -> Result<(IssueId, Option<UserId>), Problem> {
    let user = author.id(names)?;
    let found = issues.id(issue).ok_or_else(|| Miss::issue(issue));
    let found = found.map_err(|miss| Problem::invalid(vec![miss.in_field("issue")]))?;
    Ok((found, user))
}
