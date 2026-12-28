use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Actor, Call, FileId, FileName, Method, Ref};

/// Uploaded file. Referencing its `markdown` in a description or comment attaches it to that
/// issue or project. Erasing the last referencing comment, issue, or project erases the file;
/// editing the link out keeps the file because an earlier text can be restored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct File {
    pub id: FileId,
    pub name: String,
    /// Sniffed from bytes regardless of filename: `image/png`, `image/jpeg`, `image/gif`,
    /// `image/webp`, `text/plain`, or `application/octet-stream`. HTML and SVG are served as
    /// `text/plain` so browsers do not execute them.
    pub content_type: String,
    /// Size in bytes.
    pub size: i64,
    pub created_by: Actor,
    pub created_at: Timestamp,
    /// Markdown snippet to embed the file (`![name](/files/...)` for images, `[name](/files/...)`
    /// otherwise). External image URLs render as links rather than inline images.
    pub markdown: String,
    /// Set while in the trash, where nobody reads its bytes; modify via `DELETE /files/{file}` or
    /// `POST /files/{file}/restore`.
    pub trashed_at: Option<Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct NewFile {
    /// Display filename without directory separators.
    #[cfg_attr(feature = "schema", param(inline, example = "shot.png"))]
    pub name: FileName,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct FileQuery {
    /// Workspace slug for browser `<img>` loads, which cannot send `Topos-Workspace`.
    pub workspace: Option<String>,
}

/// Host- and API-version-independent path prefix used in stored Markdown links.
const LINK: &str = "/files/";

impl File {
    /// Maximum upload size in bytes (25 MB).
    pub const MOST: u64 = 25_000_000;

    pub fn upload(name: FileName, bytes: impl Into<bytes::Bytes>) -> Call<Self> {
        let mut call = Call::new(Method::Post, ["files"]).query(&NewFile { name });
        call.file = Some(bytes.into());
        call
    }

    /// Streams file bytes; send with `Client::open`.
    pub fn content(file: &Ref) -> Call<()> {
        Call::get(["files", file.as_str(), "content"])
    }

    pub fn delete(file: &Ref) -> Call<()> {
        Call::delete(["files", file.as_str()])
    }

    pub fn restore(file: &Ref) -> Call<Self> {
        Call::new(Method::Post, ["files", file.as_str(), "restore"])
    }

    pub fn address(id: FileId, workspace: &str) -> String {
        let query = FileQuery {
            workspace: Some(workspace.to_owned()),
        };
        let call = Self::content(&id.to_string().into()).query(&query);
        format!("/api/v1{}", call.path)
    }

    pub fn named_by(link: &str) -> Option<FileId> {
        Uuid::try_parse(link.strip_prefix(LINK)?).ok().map(FileId)
    }

    pub fn link(id: FileId) -> String {
        format!("{LINK}{id}")
    }

    pub fn is_picture(content_type: &str) -> bool {
        content_type.starts_with("image/")
    }

    pub fn markdown(id: FileId, name: &str, content_type: &str) -> String {
        let mut words = String::with_capacity(name.len());
        for letter in name.chars() {
            if r"\[]*`<>&".contains(letter) {
                words.push('\\');
            }
            words.push(letter);
        }
        let mark = if Self::is_picture(content_type) {
            "!"
        } else {
            ""
        };
        format!("{mark}[{words}]({})", Self::link(id))
    }

    pub fn shown_size(&self) -> String {
        match self.size {
            size @ ..1000 => format!("{size} B"),
            size @ 1000..1_000_000 => format!("{} kB", size / 1000),
            size => format!("{}.{} MB", size / 1_000_000, size / 100_000 % 10),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_does_not_leave_its_link() {
        let id = FileId::new();
        let text = File::markdown(id, "a](/x) *b*.log", "text/plain");
        assert_eq!(text, format!(r"[a\](/x) \*b\*.log](/files/{id})"));
        assert_eq!(File::named_by(&File::link(id)), Some(id));
        assert_eq!(File::named_by("https://topos.test/files/x"), None);
    }
}
