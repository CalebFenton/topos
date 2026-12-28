//! Which server and token a command uses. A guess here would write to the wrong workspace, so
//! there is none.

use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::failure::Failure;

pub const HOW: &str = "Run: toposctl auth login https://HOST < TOKEN-FILE\n\
                       or set TOPOS_URL and TOPOS_TOKEN.";

/// A token. It goes into a request and into the file of the login, and into no message or log.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(token: String) -> Self {
        Self(token)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        "[REDACTED]".fmt(f)
    }
}

#[derive(Clone, Debug)]
pub struct Connection {
    pub server: String,
    pub token: Secret,
    pub source: Source,
}

#[derive(Clone, Debug)]
pub enum Source {
    Environment,
    File(PathBuf),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Environment => f.write_str("TOPOS_URL and TOPOS_TOKEN"),
            Self::File(path) => path.display().fmt(f),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Login {
    pub server: String,
    pub token: Secret,
}

pub fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|text| !text.is_empty())
}

/// The server that `TOPOS_URL` names.
pub fn named_server() -> Result<Option<String>, Failure> {
    let read = |url: String| {
        origin(&url).ok_or_else(|| {
            Failure::usage(format!("TOPOS_URL \"{url}\" is not an http or https URL."))
        })
    };
    variable("TOPOS_URL").map(read).transpose()
}

impl Connection {
    pub fn find() -> Result<Self, Failure> {
        let (server, token) = (named_server()?, variable("TOPOS_TOKEN").map(Secret));
        if let (Some(server), Some(token)) = (&server, &token) {
            return Ok(Self {
                server: server.clone(),
                token: token.clone(),
                source: Source::Environment,
            });
        }
        if token.is_some() {
            return Err(Failure::auth(
                "TOPOS_TOKEN is set and TOPOS_URL is not, so nothing says which server the token \
                 is for. Set both.",
            ));
        }
        let kept = Login::kept()?;
        match (server, kept) {
            // A token goes only to the server that it was saved for.
            (Some(server), Some((login, _))) if login.server != server => {
                Err(Failure::auth(format!(
                    "TOPOS_URL is {server}, and the saved login is for {}. Set TOPOS_TOKEN too.",
                    login.server
                )))
            }
            (_, Some((Login { server, token }, path))) => Ok(Self {
                server,
                token,
                source: Source::File(path),
            }),
            (Some(server), None) => Err(Failure::auth(format!("Not signed in to {server}. {HOW}"))),
            (None, None) => Err(Failure::auth(format!("Not signed in. {HOW}"))),
        }
    }
}

impl Login {
    /// The file of `TOPOS_CONFIG`, else the user's. A debug build has only the first: it runs in
    /// checkouts, and the user's login is for the workspace that people work in.
    fn file() -> Option<PathBuf> {
        let path = |name| std::env::var_os(name).filter(|path| !path.is_empty());
        if let Some(named) = path("TOPOS_CONFIG") {
            return Some(named.into());
        }
        if cfg!(debug_assertions) {
            return None;
        }
        let config = path("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = config.or_else(|| Some(PathBuf::from(path("HOME")?).join(".config")))?;
        Some(config.join("topos/login.json"))
    }

    pub fn kept() -> Result<Option<(Self, PathBuf)>, Failure> {
        let Some(file) = Self::file() else {
            return Ok(None);
        };
        let damaged = |error: &dyn fmt::Display| {
            Failure::auth(format!(
                "The login in {} cannot be read: {error}. Delete the file and sign in again. {HOW}",
                file.display()
            ))
        };
        let text = match fs::read(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(damaged(&error)),
        };
        let login = serde_json::from_slice(&text).map_err(|error| damaged(&error))?;
        Ok(Some((login, file)))
    }

    pub fn can_be_kept() -> Result<(), Failure> {
        let none = "There is no place to save a login. Name a file in TOPOS_CONFIG (a debug build \
                    does not use the login of your user).";
        Self::file().map(drop).ok_or_else(|| Failure::usage(none))
    }

    pub fn keep(&self) -> std::io::Result<PathBuf> {
        let file = Self::file().ok_or_else(|| std::io::Error::other("no file to save it in"))?;
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        // Write atomically via a fresh 0600 temp file (removing any stale one first
        // so `create_new` sets the mode cleanly and readers never see a partial file).
        let new = file.with_extension("new");
        _ = fs::remove_file(&new);
        let mut options = fs::OpenOptions::new();
        let mut writer = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        writer.write_all(serde_json::json!(self).to_string().as_bytes())?;
        fs::rename(new, &file)?;
        Ok(file)
    }
}

/// `https://topos.example.com` of the address of any page there.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_lowercase();
    let host = rest.split(['/', '?', '#']).next()?;
    let is_host = !host.is_empty() && !host.contains(|c: char| c.is_whitespace() || c == '@');
    let is_web = matches!(scheme.as_str(), "http" | "https");
    (is_web && is_host).then(|| format!("{scheme}://{}", host.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_in_no_debug_output() {
        let token = Secret::new("topos_1234".to_owned());
        let server = "https://topos.test".to_owned();
        let login = Login {
            server: server.clone(),
            token: token.clone(),
        };
        let connection = Connection {
            server: server.clone(),
            token: token.clone(),
            source: Source::Environment,
        };
        let client = topos_api::Client::new(&server, Some(token.expose().to_owned()));
        for shown in [
            format!("{login:?}"),
            format!("{connection:?}"),
            format!("{client:?}"),
        ] {
            assert!(!shown.contains("1234"), "{shown}");
            assert!(
                shown.contains("[REDACTED]") && shown.contains(&server),
                "{shown}"
            );
        }
    }

    #[test]
    fn any_page_names_the_server() {
        let topos = Some("https://topos.example.com".to_owned());
        for url in [
            "https://topos.example.com",
            "https://topos.example.com/",
            "HTTPS://Topos.example.com/acme/ENG-12?x#y",
        ] {
            assert_eq!(origin(url), topos, "{url}");
        }
        let local = origin("http://127.0.0.1:7310/acme");
        assert_eq!(local.as_deref(), Some("http://127.0.0.1:7310"));
        for url in [
            "notaurl",
            "ftp://host",
            "https://",
            "https://a b",
            "http://u:p@h",
        ] {
            assert_eq!(origin(url), None, "{url}");
        }
    }
}
