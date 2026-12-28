use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use topos_api::{Call, Client, File, FileName, Ref, Request, Response};
use uuid::Uuid;

use crate::failure::{Exit, Failure};
use crate::output::{Text, by, line, written};
use crate::session::{ApiSession, CommandResult};

/// Files of issues and comments. To put one on an issue use --attach of issue create, issue update or
/// comment create. `issue get` lists an issue's files.
#[derive(Subcommand)]
pub enum Command {
    /// Upload files and print the Markdown that embeds each. A file that no text names is erased after
    /// 30 days.
    Upload {
        /// At most 25 MB each.
        #[arg(required = true, value_name = "PATH", value_parser = read)]
        files: Vec<Attachment>,
    },
    /// Print a text file, or save any file with -o. With -j: its name, type, size and who made it.
    Get {
        /// Id or /files/... address.
        #[arg(value_parser = named)]
        file: Ref,
        /// Where to save it.
        #[arg(short, long, value_name = "PATH")]
        output: Option<PathBuf>,
    },
    /// Move a file that you uploaded to the trash, where nobody can read it. `restore` brings it back
    /// for 30 days.
    Delete {
        /// Id or /files/... address.
        #[arg(value_parser = named)]
        file: Ref,
    },
    /// Bring a file back from the trash. `issue get` shows who deleted which.
    Restore {
        /// Id or /files/... address.
        #[arg(value_parser = named)]
        file: Ref,
    },
}

/// Local file read eagerly during argument parsing so invalid paths fail before
/// any request.
#[derive(Clone)]
pub struct Attachment {
    /// Raw path as passed on the CLI, matched against Markdown links in `put_into`.
    path: String,
    pub name: FileName,
    pub bytes: Vec<u8>,
}

pub fn read(path: &str) -> Result<Attachment, String> {
    let unread = |error: std::io::Error| format!("cannot be read: {error}");
    let file = std::fs::metadata(path).map_err(unread)?;
    if file.len() > File::MOST {
        let most = File::MOST / 1_000_000;
        return Err(format!("is over {most} MB: compress it, or cut it"));
    }
    let name = std::path::Path::new(path).file_name();
    let name = name.and_then(|name| name.to_str()).unwrap_or_default();
    Ok(Attachment {
        path: path.to_owned(),
        name: FileName::try_from(name).map_err(|why| format!("has a wrong name: {why}"))?,
        bytes: std::fs::read(path).map_err(unread)?,
    })
}

#[expect(clippy::unnecessary_wraps, reason = "clap asks for a result")]
fn named(text: &str) -> Result<Ref, String> {
    let id = File::named_by(text).map(|id| id.to_string());
    Ok(id.unwrap_or_else(|| text.to_owned()).into())
}

#[derive(Args)]
pub struct Attached {
    /// Upload and embed; repeatable.
    #[arg(long = "attach", value_name = "FILE", value_parser = read)]
    files: Vec<Attachment>,
}

impl Attached {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn bytes<'a>(&'a self) -> impl Iterator<Item = &'a [u8]> {
        let parts = |file: &'a Attachment| [file.path.as_bytes(), file.bytes.as_slice()];
        self.files.iter().flat_map(parts)
    }

    /// Uploads attachments under `{key}:file-{index}` so retrying with `key`
    /// produces identical file IDs and Markdown text.
    pub async fn upload(self, session: &ApiSession, key: &str) -> Result<Uploaded, Failure> {
        if session.dry_run() && !self.is_empty() {
            let why = "--attach uploads a file, so it does not go with --dry-run.";
            return Err(Failure::usage(why));
        }
        let mut uploaded = Vec::new();
        for (number, file) in self.files.into_iter().enumerate() {
            let Attachment { path, name, bytes } = file;
            let call = File::upload(name, bytes).key(format!("{key}:file-{number}"));
            let file = session.send(&call).await;
            let file = file.map_err(|error| Failure::from(error).of_command(key))?;
            uploaded.push((path, file));
        }
        Ok(Uploaded(uploaded))
    }
}

pub struct Uploaded(Vec<(String, File)>);

impl Uploaded {
    /// Rewrites `](path)` links to uploaded `/files/{id}` URLs and appends any
    /// unreferenced files.
    pub fn put_into(&self, text: &str) -> String {
        let mut text = text.to_owned();
        let mut below = Vec::new();
        for (path, file) in &self.0 {
            let there = format!("]({path})");
            let link = File::link(file.id);
            if text.contains(&there) {
                text = text.replace(&there, &format!("]({link})"));
            } else if !text.contains(&link) {
                below.push(file.markdown.as_str());
            }
        }
        if !below.is_empty() {
            let above = text.trim_end().len();
            text.truncate(above);
            if above > 0 {
                text.push_str("\n\n");
            }
            text.push_str(&below.join("\n"));
        }
        text
    }
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::Upload { files } => {
                let key = session.command_key();
                let Uploaded(files) = Attached { files }.upload(session, &key).await?;
                for (_, file) in files {
                    session.say(&file);
                }
                Ok(())
            }
            Self::Get { file, output } => {
                if output.is_none() && session.json() {
                    return session
                        .show(Call::<File>::get(["files", file.as_str()]))
                        .await;
                }
                let call = File::content(&file);
                let text = fetch(session.client(), &call, output.as_deref()).await?;
                if output.is_some() {
                    session.say(&Said { said: text });
                    return Ok(());
                }
                if std::io::stdout().is_terminal() {
                    // Strip terminal control characters when printing to a TTY.
                    line(&crate::output::harmless(&text));
                } else {
                    written(std::io::stdout().write_all(text.as_bytes()));
                }
                Ok(())
            }
            Self::Delete { file } => {
                session
                    .done(File::delete(&file), "Deleted", "file", file.as_str())
                    .await
            }
            Self::Restore { file } => session.show(File::restore(&file)).await,
        }
    }
}

/// The text of a file, or where its bytes are now.
pub async fn fetch(
    client: &Client,
    call: &Request,
    save_to: Option<&Path>,
) -> Result<String, Failure> {
    let answer = client.download(call).await?;
    if let Some(path) = save_to {
        let size = save(answer, path).await?;
        return Ok(format!("Saved {size} bytes at {}.", path.display()));
    }
    let kind = answer.headers().get("content-type");
    if !kind.is_some_and(|kind| kind.as_bytes().starts_with(b"text/plain")) {
        let why = "This file is no text. Say where to save it: -o PATH, or `saveTo`.";
        return Err(Failure::usage(why));
    }
    answer.text().await.map_err(|error| broke_off(&error))
}

/// Puts the bytes at `path` when all of them are here. Until then what was there stays.
async fn save(mut answer: Response, path: &Path) -> Result<usize, Failure> {
    let cannot = |error| Failure::io(&format!("saving file {}", path.display()), &error);
    let part = Part(path.with_file_name(format!(".{}.part", Uuid::now_v7())));
    let mut file = std::fs::File::create_new(&part.0).map_err(cannot)?;
    let mut size = 0;
    while let Some(piece) = answer.chunk().await.map_err(|error| broke_off(&error))? {
        file.write_all(&piece).map_err(cannot)?;
        size += piece.len();
    }
    std::fs::rename(&part.0, path).map_err(cannot)?;
    Ok(size)
}

/// A file that is not whole yet, beside the one that it becomes. It goes with this value.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        // It is not there any more when it was renamed.
        _ = std::fs::remove_file(&self.0);
    }
}

fn broke_off(error: &impl std::fmt::Display) -> Failure {
    Failure::new(Exit::Error, format!("The file broke off: {error}"))
}

/// A sentence, for a command that has no object to print.
#[derive(Serialize, Deserialize)]
struct Said {
    said: String,
}

impl Text for Said {
    fn text(&self) -> String {
        self.said.clone()
    }
}

impl Text for File {
    fn text(&self) -> String {
        self.markdown.clone()
    }

    fn listed(&self) -> String {
        let (size, by) = (self.shown_size(), by(&self.created_by));
        format!(
            "{}  {}  {}, {size}, by {by}",
            self.id, self.name, self.content_type
        )
    }
}

#[cfg(test)]
mod tests {
    use topos_api::{Actor, FileId};

    use super::*;

    #[test]
    fn a_file_goes_where_the_text_names_it_and_else_below() {
        let file = |name: &str, content_type: &str| {
            let id = FileId::new();
            let file = File {
                id,
                name: name.to_owned(),
                content_type: content_type.to_owned(),
                size: 1,
                created_by: Actor {
                    user: None,
                    agent: true,
                    client: "test".to_owned(),
                },
                created_at: "2026-12-22T12:00:00Z".parse().unwrap(),
                markdown: File::markdown(id, name, content_type),
                trashed_at: None,
            };
            (format!("out/{name}"), file)
        };
        let files = Uploaded(vec![
            file("a.png", "image/png"),
            file("b.log", "text/plain"),
        ]);
        let [a, b] = [&files.0[0].1, &files.0[1].1];
        let text = files.put_into("See ![it](out/a.png).\n");
        let expected = format!("See ![it](/files/{}).\n\n[b.log](/files/{})", a.id, b.id);
        assert_eq!(text, expected);
        assert_eq!(files.put_into(&text), text);
        assert_eq!(
            files.put_into(""),
            format!("{}\n{}", a.markdown, b.markdown)
        );
    }
}
