//! File bytes on local disk: `<dir>/<workspace_id>/<file_id>` (user filenames are never paths).
//! Bytes are immutable and written before database rows; `sweep` deletes unreferenced files.
//! Workspace quota is measured from disk so unswept deletions and active uploads count.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::store::file::{self, Stored};
use crate::store::{Error, Store};
use axum::body::Body;
use futures_util::StreamExt as _;
use sha2::{Digest as _, Sha256};
use tokio::fs;
use tokio::io::AsyncWriteExt as _;
use topos_api::{FileId, Problem, ProblemType, WorkspaceId};
use uuid::Uuid;

use crate::middleware::ApiError;

#[derive(Clone, Debug)]
pub struct Disk {
    dir: PathBuf,
    pub limits: StorageLimits,
    /// Serializes workspace quota checks and file pre-allocation.
    turn: Arc<Mutex<()>>,
}

#[derive(Clone, Copy, Debug)]
pub struct StorageLimits {
    pub per_file: u64,
    pub per_workspace: u64,
}

/// Max idle time between upload chunks.
const STALL: Duration = Duration::from_secs(30);

/// Grace period so `sweep` does not delete an in-flight upload before its row commits.
const YOUNG: Duration = Duration::from_hours(1);

impl Disk {
    pub fn new(dir: PathBuf, limits: StorageLimits) -> Self {
        let turn = Arc::default();
        Self { dir, limits, turn }
    }

    pub fn open(dir: PathBuf, limits: StorageLimits) -> io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let probe = dir.join(".probe");
        std::fs::write(&probe, "")?;
        std::fs::remove_file(probe)?;
        Ok(Self::new(dir, limits))
    }

    pub fn place(&self, workspace: WorkspaceId, file: FileId) -> PathBuf {
        self.of(workspace).join(file.0.to_string())
    }

    fn of(&self, workspace: WorkspaceId) -> PathBuf {
        self.dir.join(workspace.0.to_string())
    }

    /// Pre-allocate a file if it fits the workspace quota (scans the workspace directory).
    fn take_room(
        &self,
        workspace: WorkspaceId,
        file: FileId,
        length: u64,
    ) -> io::Result<Option<(std::fs::File, Unfinished)>> {
        let dir = self.of(workspace);
        std::fs::create_dir_all(&dir)?;
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let mut used = length;
        for entry in std::fs::read_dir(&dir)? {
            // Ignore files concurrently removed by `sweep`.
            used += entry?.metadata().map_or(0, |known| known.len());
        }
        if used > self.limits.per_workspace {
            return Ok(None);
        }
        let path = self.place(workspace, file);
        let made = std::fs::File::create_new(&path)?;
        let unfinished = Unfinished(Some(path));
        made.set_len(length)?;
        Ok(Some((made, unfinished)))
    }

    /// Stream and hash an upload body to disk.
    ///
    /// Always reads and hashes the full body even when over workspace quota so an
    /// idempotent retry can match its stored response; the inner error applies only
    /// when no replay matches.
    pub async fn receive(
        &self,
        workspace: WorkspaceId,
        length: u64,
        body: Body,
    ) -> Result<(Result<Stored, Problem>, [u8; 32]), ApiError> {
        let id = FileId::new();
        let disk = self.clone();
        let room = tokio::task::spawn_blocking(move || disk.take_room(workspace, id, length));
        let room = room.await.map_err(io::Error::other).flatten();
        let (mut file, unfinished) = room
            .map_err(|e| failed(&e))?
            .map(|(file, unfinished)| (fs::File::from_std(file), unfinished))
            .unzip();
        let mut body = body.into_data_stream();
        let (mut hash, mut look, mut size) = (Sha256::new(), Look::default(), 0);
        while let Some(piece) = tokio::time::timeout(STALL, body.next())
            .await
            .map_err(|_| cut())?
        {
            let piece = piece.map_err(|_| cut())?;
            hash.update(&piece);
            look.see(&piece);
            size += piece.len() as u64;
            if let Some(file) = &mut file {
                file.write_all(&piece).await.map_err(|e| failed(&e))?;
            }
        }
        if size != length {
            return Err(cut());
        }
        let hash = hash.finalize().into();
        let (Some(mut file), Some(unfinished)) = (file, unfinished) else {
            return Ok((Err(self.full()), hash));
        };
        // Sync file and parent directories so committed uploads survive power loss.
        file.flush().await.map_err(|e| failed(&e))?;
        file.sync_all().await.map_err(|e| failed(&e))?;
        for dir in [&self.of(workspace), &self.dir] {
            let dir = fs::File::open(dir).await.map_err(|e| failed(&e))?;
            dir.sync_all().await.map_err(|e| failed(&e))?;
        }
        unfinished.done();
        let stored = Stored {
            id,
            content_type: look.content_type(),
            size: i64::try_from(size).unwrap_or(i64::MAX),
        };
        Ok((Ok(stored), hash))
    }

    fn full(&self) -> Problem {
        let most = self.limits.per_workspace;
        let detail = format!(
            "The files of a workspace are at most {most} bytes together, and this one does not \
             fit. Ask whoever runs Topos for more. A file that you delete stays in the trash \
             for 30 days, and its room is free after that."
        );
        Problem::new(ProblemType::TooLarge, detail)
    }

    pub async fn erase(&self, workspace: WorkspaceId, file: FileId) {
        if let Err(error) = fs::remove_file(self.place(workspace, file)).await {
            tracing::warn!(%error, %file, "a file cannot be erased");
        }
    }

    /// Delete disk files older than `YOUNG` that have no database row.
    ///
    /// Skips directories not present in the database to avoid deleting data if pointed
    /// at the wrong database.
    pub async fn sweep(&self, store: &Store) -> Result<(), Error> {
        for topos in store.list_workspaces().await? {
            let dir = self.of(topos.workspace());
            let old = match old_files(&dir).await {
                Ok(old) if old.is_empty() => continue,
                Ok(old) => old,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    tracing::warn!(%error, "the files of a workspace cannot be listed");
                    continue;
                }
            };
            let read = store.read(&topos, async |tx| file::known(tx, &old).await);
            let known: std::collections::HashSet<_> = read.await?.0.into_iter().collect();
            for gone in old.iter().filter(|id| !known.contains(id)) {
                self.erase(topos.workspace(), FileId(*gone)).await;
            }
        }
        Ok(())
    }
}

async fn old_files(dir: &Path) -> io::Result<Vec<Uuid>> {
    let mut old = Vec::new();
    let mut entries = fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let id: Option<Uuid> = entry.file_name().to_str().and_then(|n| n.parse().ok());
        // Treat future mtimes (clock skew) as young.
        let age = entry.metadata().await?.modified()?.elapsed();
        if age.is_ok_and(|age| age >= YOUNG) {
            old.extend(id);
        }
    }
    Ok(old)
}

/// Removes the partial file on drop unless `done` is called (including on disconnect).
struct Unfinished(Option<PathBuf>);

impl Unfinished {
    fn done(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            // Files that fail to remove here are cleaned up by `sweep`.
            _ = std::fs::remove_file(path);
        }
    }
}

pub fn cut() -> ApiError {
    let detail = "The body did not arrive whole.";
    ApiError(Problem::new(ProblemType::MalformedRequest, detail))
}

fn failed(error: &io::Error) -> ApiError {
    tracing::error!(%error, "a file cannot be stored");
    let detail = "Topos cannot store the file now. Send it again with the same Idempotency-Key.";
    ApiError(Problem::new(ProblemType::Unavailable, detail))
}

/// Sniffs content type from the streamed bytes; user filename and headers are ignored.
struct Look {
    start: Vec<u8>,
    is_text: bool,
    /// Incomplete trailing UTF-8 sequence carried into the next chunk.
    split: Vec<u8>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            start: Vec::new(),
            is_text: true,
            split: Vec::new(),
        }
    }
}

const PICTURES: [(&[u8], &str); 4] = [
    (b"\x89PNG\r\n\x1a\n", "image/png"),
    (b"\xff\xd8\xff", "image/jpeg"),
    (b"GIF87a", "image/gif"),
    (b"GIF89a", "image/gif"),
];

pub const TEXT: &str = "text/plain";

impl Look {
    fn see(&mut self, mut piece: &[u8]) {
        let missing = 12_usize.saturating_sub(self.start.len());
        self.start.extend(piece.iter().take(missing));
        while !self.split.is_empty()
            && self.is_text
            && let Some((next, rest)) = piece.split_first()
        {
            self.split.push(*next);
            piece = rest;
            match std::str::from_utf8(&self.split) {
                Ok(_) => self.split.clear(),
                Err(error) => self.is_text = error.error_len().is_none(),
            }
        }
        // Allow ESC (0x1b) so ANSI-colored logs stay text/plain.
        let control = |b: &u8| *b < b' ' && !b"\t\n\r\x0c\x1b".contains(b);
        if !self.is_text || piece.iter().any(control) {
            self.is_text = false;
            return;
        }
        if let Err(error) = std::str::from_utf8(piece) {
            self.is_text = error.error_len().is_none();
            self.split = piece[error.valid_up_to()..].to_vec();
        }
    }

    fn content_type(&self) -> &'static str {
        let known = PICTURES.iter().find(|(s, _)| self.start.starts_with(s));
        match known {
            Some((_, picture)) => picture,
            None if self.start.starts_with(b"RIFF") && self.start.ends_with(b"WEBP") => {
                "image/webp"
            }
            None if self.is_text && self.split.is_empty() => TEXT,
            None => "application/octet-stream",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Look;

    #[test]
    fn the_bytes_say_what_a_file_is_however_they_arrive() {
        let cases: [(&[u8], &str); 10] = [
            (b"\x89PNG\r\n\x1a\n<script>", "image/png"),
            (b"\xff\xd8\xff\xe0", "image/jpeg"),
            (b"GIF89a", "image/gif"),
            (b"RIFF\x10\0\0\0WEBPVP8 ", "image/webp"),
            (b"RIFF\x10\0\0\0WAVEfmt ", "application/octet-stream"),
            (b"<svg onload=alert(1)>", "text/plain"),
            ("\u{1b}[31mżółw 🐢".as_bytes(), "text/plain"),
            (b"", "text/plain"),
            (b"a\0b", "application/octet-stream"),
            (b"cut \xf0\x9f\x90", "application/octet-stream"),
        ];
        for (bytes, expected) in cases {
            for size in [1, 3, 1000] {
                let mut look = Look::default();
                bytes.chunks(size).for_each(|piece| look.see(piece));
                assert_eq!(look.content_type(), expected, "{bytes:?} by {size}");
            }
        }
    }
}
