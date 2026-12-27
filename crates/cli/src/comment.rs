use clap::{Args, Subcommand};
use topos_api::{
    Comment, CommentBody, CommentPatch, CommentQuery, CommentVersion, NewComment, Ref,
};
use uuid::Uuid;

use crate::failure::Failure;
use crate::file::Attached;
use crate::input::{self, Expected};
use crate::output::{Text, at, by, quoted};
use crate::topos::{Done, Topos};

/// Comments on issues. `issue get` shows them with their ids.
#[derive(Subcommand)]
pub enum Command {
    /// List the comments on an issue, oldest first.
    List {
        /// Key, id or URL.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
    },
    /// Comment on an issue. @username tells that person.
    #[command(
        override_usage = "toposctl comment create ID (-b TEXT | --body-file FILE | --attach FILE)",
        after_help = "  toposctl comment create ENG-12 --body-file result.md --attach run.log"
    )]
    Create {
        /// Key, id or URL of the issue.
        #[arg(value_name = "ID", value_parser = input::issue)]
        issue: Ref,
        #[command(flatten)]
        body: Written,
    },
    /// Show one comment, also from the trash.
    Get {
        /// Id of the comment.
        #[arg(value_name = "COMMENT", value_parser = input::name)]
        comment: Ref,
    },
    /// Replace the text of your own comment. `versions` keeps the old one.
    #[command(override_usage = "toposctl comment update COMMENT (-b TEXT | --body-file FILE)")]
    Update {
        /// Id of the comment.
        #[arg(value_name = "COMMENT", value_parser = input::name)]
        comment: Ref,
        #[command(flatten)]
        body: Written,
        #[command(flatten)]
        expect: Expected,
    },
    /// Move your own comment to the trash. `restore` brings it back for 30 days.
    Delete {
        /// Id of the comment.
        #[arg(value_name = "COMMENT", value_parser = input::name)]
        comment: Ref,
    },
    /// Bring a comment back from the trash. `issue get` shows who deleted which.
    Restore {
        /// Id of the comment.
        #[arg(value_name = "COMMENT", value_parser = input::name)]
        comment: Ref,
    },
    /// List the replaced texts of a comment, or print version N.
    Versions {
        /// Id of the comment.
        #[arg(value_name = "COMMENT", value_parser = input::name)]
        comment: Ref,
        /// Version to print.
        #[arg(value_name = "N")]
        version: Option<Ref>,
    },
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args)]
pub struct Written {
    /// The text, as `-b` gives it.
    #[arg(
        value_name = "TEXT", value_parser = input::text,
        required_unless_present_any = ["body", "body_file", "files"]
    )]
    text: Option<String>,
    /// Markdown.
    #[arg(
        short, long, alias = "text", value_name = "TEXT", value_parser = input::text,
        allow_hyphen_values = true, conflicts_with = "text"
    )]
    body: Option<String>,
    /// Markdown from a file; - reads stdin.
    #[arg(
        long, value_name = "FILE", value_parser = input::file, conflicts_with_all = ["text", "body"]
    )]
    body_file: Option<String>,
    #[command(flatten)]
    attached: Attached,
}

impl Written {
    /// Uploads the files. The key stands for the whole command.
    async fn ready(self, topos: &Topos) -> Result<(CommentBody, String), Failure> {
        let Self {
            text,
            body,
            body_file,
            attached,
        } = self;
        let key = topos.key().unwrap_or_else(|| Uuid::now_v7().to_string());
        let text = text.or(body).or(body_file).unwrap_or_default();
        let text = attached.upload(topos, &key).await?.put_into(&text);
        let body = CommentBody::try_from(text);
        Ok((
            body.map_err(|_| Failure::usage("The comment is empty."))?,
            key,
        ))
    }
}

impl Command {
    pub async fn run(self, topos: &Topos) -> Done {
        match self {
            Self::List { issue } => {
                let query = CommentQuery {
                    limit: Some(200),
                    cursor: None,
                };
                topos.list(Comment::list(&issue, &query), true).await
            }
            Self::Create { issue, body } => {
                let (body, key) = body.ready(topos).await?;
                let id = None.into();
                let call = Comment::create(&issue, &NewComment { id, body });
                topos.show(call.key(key)).await
            }
            Self::Get { comment } => topos.view(Comment::get(&comment)).await,
            Self::Update {
                comment,
                body,
                expect,
            } => {
                let (body, key) = body.ready(topos).await?;
                let patch = CommentPatch {
                    body: Some(body).into(),
                    expect: expect.into(),
                };
                topos.show(Comment::update(&comment, &patch).key(key)).await
            }
            Self::Delete { comment } => {
                let call = Comment::delete(&comment);
                topos
                    .done(call, "Deleted", "comment", comment.as_str())
                    .await
            }
            Self::Restore { comment } => topos.show(Comment::restore(&comment)).await,
            Self::Versions { comment, version } => match version {
                None => topos.show(CommentVersion::list(&comment)).await,
                Some(version) => topos.view(CommentVersion::get(&comment, &version)).await,
            },
        }
    }
}

impl Text for Comment {
    // Omit body on write replies; the caller just sent it.
    fn text(&self) -> String {
        format!("{}  {}  version {}", self.id, self.issue, self.version)
    }

    fn listed(&self) -> String {
        let (who, when) = (by(&self.created_by), at(self.created_at));
        let edited = match (self.version, &self.edited_by) {
            (1, _) => String::new(),
            (version, editor) => {
                let editor = editor.as_ref().map(|editor| format!(" by {}", by(editor)));
                let editor = editor.unwrap_or_default();
                format!(
                    " (edited {}{editor}, version {version})",
                    at(self.updated_at)
                )
            }
        };
        let trash = self.trashed_at.map_or("", |_| "  (in the trash)");
        format!(
            "comment {} by {who}, {when}{edited}{trash}\n{}",
            self.id,
            quoted(&self.body)
        )
    }

    fn whole(&self) -> String {
        self.listed()
    }
}

impl Text for CommentVersion {
    fn text(&self) -> String {
        format!("{}  {} by {}", self.version, at(self.at), by(&self.actor))
    }

    // Raw text only so output can be piped straight back into `comment update`.
    fn whole(&self) -> String {
        self.body.clone()
    }
}
