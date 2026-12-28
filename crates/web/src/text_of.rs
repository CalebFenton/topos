use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde_json::{Map, json};
use topos_api::replica::{Api, RequestError, value_of};
use topos_api::{
    Actor, Call, Comment, CommentBody, CommentId, CommentPatch, CommentVersion, DescriptionVersion,
    Expect, Issue, IssueId, IssuePatch, Markdown, Problem, ProblemType, Project, ProjectId,
    ProjectPatch, Ref,
};

use crate::saved_text::{Text, Unsaved};
use crate::session::Workspace;

/// What has a text with versions.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextOf {
    Issue(IssueId),
    Project(ProjectId),
    Comment(CommentId),
}

/// An earlier version of a text.
#[derive(Clone, PartialEq)]
pub struct Version {
    pub number: i32,
    /// Key of the merged issue whose description it was.
    pub from_issue: Option<String>,
    pub actor: Actor,
    pub at: Timestamp,
}

impl From<DescriptionVersion> for Version {
    fn from(old: DescriptionVersion) -> Self {
        Self {
            number: old.version,
            from_issue: old.from_issue,
            actor: old.actor,
            at: old.at,
        }
    }
}

impl From<CommentVersion> for Version {
    fn from(old: CommentVersion) -> Self {
        Self {
            number: old.version,
            from_issue: None,
            actor: old.actor,
            at: old.at,
        }
    }
}

impl From<Comment> for Text {
    fn from(comment: Comment) -> Self {
        Self {
            markdown: comment.body,
            version: comment.version,
        }
    }
}

impl TextOf {
    fn named(self) -> Ref {
        match self {
            Self::Issue(id) => id.to_string().into(),
            Self::Project(id) => id.to_string().into(),
            Self::Comment(id) => id.to_string().into(),
        }
    }

    pub fn draft_name(self) -> String {
        match self {
            Self::Issue(id) => format!("description:{id}"),
            Self::Project(id) => format!("description:{id}"),
            Self::Comment(id) => format!("comment:{id}"),
        }
    }

    /// Replaces the version of `text`, and no later one. `offline` hears of each try without an
    /// answer.
    pub async fn save(self, api: &Api, text: Text, offline: impl FnMut()) -> Result<Text, Unsaved> {
        match self.replace(api, text, offline).await {
            Ok(saved) => Ok(saved),
            Err(RequestError::Refused(problem)) => match problem.r#type {
                ProblemType::DescriptionChanged => {
                    let newer = newer_description(&problem);
                    Err(newer
                        .map_or_else(|| Unsaved::Refused(problem.to_string()), Unsaved::Overtaken))
                }
                ProblemType::ValueChanged => {
                    let newer = api.read(&Comment::get(&self.named())).await;
                    Err(newer.map_or_else(
                        |error| Unsaved::Refused(error.to_string()),
                        |newer| Unsaved::Overtaken(newer.into()),
                    ))
                }
                _ => Err(Unsaved::Refused(problem.to_string())),
            },
            Err(error) => Err(Unsaved::Refused(error.to_string())),
        }
    }

    async fn replace(
        self,
        api: &Api,
        text: Text,
        offline: impl FnMut(),
    ) -> Result<Text, RequestError> {
        let description = || Some(Some(Markdown(text.markdown.clone()))).into();
        let description_version = Some(text.version).into();
        let (markdown, version) = match self {
            Self::Issue(_) => {
                let patch = IssuePatch {
                    description: description(),
                    description_version,
                    ..IssuePatch::default()
                };
                let saved = write(api, Issue::update(&self.named(), &patch), offline).await?;
                (saved.description, saved.description_version)
            }
            Self::Project(_) => {
                let patch = ProjectPatch {
                    description: description(),
                    description_version,
                    ..ProjectPatch::default()
                };
                let saved = write(api, Project::update(&self.named(), &patch), offline).await?;
                (saved.description, saved.description_version)
            }
            Self::Comment(_) => {
                let body = CommentBody::try_from(text.markdown).map_err(|why| {
                    RequestError::Refused(Problem::new(ProblemType::ValidationFailed, why))
                })?;
                let expected = Map::from_iter([("version".to_owned(), json!(text.version))]);
                let patch = CommentPatch {
                    body: Some(body).into(),
                    expect: Expect(expected),
                };
                let saved = write(api, Comment::update(&self.named(), &patch), offline).await?;
                return Ok(saved.into());
            }
        };
        Ok(Text {
            markdown: markdown.unwrap_or_default(),
            version,
        })
    }

    /// Oldest first.
    pub async fn versions(self, workspace: Workspace) -> Result<Vec<Version>, RequestError> {
        let call = match self {
            Self::Comment(_) => {
                let page = workspace.read(CommentVersion::list(&self.named())).await?;
                return Ok(page.items.into_iter().map(Version::from).collect());
            }
            Self::Issue(_) => DescriptionVersion::list(&self.named()),
            Self::Project(_) => Project::description_versions(&self.named()),
        };
        let page = workspace.read(call).await?;
        Ok(page.items.into_iter().map(Version::from).collect())
    }

    pub async fn read(self, workspace: Workspace, old: Version) -> Result<String, RequestError> {
        let number = old.number.to_string().into();
        let call = match self {
            Self::Comment(_) => {
                let call = CommentVersion::get(&self.named(), &number);
                return Ok(workspace.read(call).await?.body);
            }
            Self::Issue(_) => {
                let issue = old.from_issue.map_or_else(|| self.named(), Ref::from);
                DescriptionVersion::get(&issue, &number)
            }
            Self::Project(_) => Project::description_version(&self.named(), &number),
        };
        Ok(workspace.read(call).await?.description)
    }
}

async fn write<T: DeserializeOwned>(
    api: &Api,
    call: Call<T>,
    offline: impl FnMut(),
) -> Result<T, RequestError> {
    value_of(api.write(call.into_request(), offline).await?)
}

fn newer_description(problem: &Problem) -> Option<Text> {
    let current = problem.current.as_ref()?;
    let version = current.get("descriptionVersion")?.as_i64()?;
    let text = current.get("description")?;
    Some(Text {
        markdown: text.as_str().unwrap_or_default().to_owned(),
        version: version.try_into().ok()?,
    })
}
