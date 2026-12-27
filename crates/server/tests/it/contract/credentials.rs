use reqwest::RequestBuilder;
use serde_json::json;

use super::{BYTES, Sent, Sweep};
use crate::world::{Agent, Browser};

#[derive(Debug, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    Session,
    Signature,
    Workspace,
}

/// Ordered from least to most privileged so `signed()` picks the minimum permitted caller.
pub struct Callers {
    pub reader: Agent,
    /// Agent token owned by an admin (does not carry admin privileges).
    pub agent: Agent,
    pub members_program: Agent,
    pub member: Browser,
    pub admins_program: Agent,
    pub admin: Browser,
}

enum Caller<'a> {
    Token(&'a Agent, &'static [&'static str]),
    Session(&'a Browser, &'static [&'static str]),
}

impl Callers {
    fn all(&self) -> [Caller<'_>; 6] {
        [
            Caller::Token(&self.reader, &["read_only"]),
            Caller::Token(&self.agent, &["agent"]),
            Caller::Token(&self.members_program, &["person"]),
            Caller::Session(&self.member, &[]),
            Caller::Token(&self.admins_program, &["person", "admin"]),
            Caller::Session(&self.admin, &["admin"]),
        ]
    }
}

impl Caller<'_> {
    fn sign(&self, request: RequestBuilder) -> RequestBuilder {
        match self {
            Self::Token(agent, _) => request.bearer_auth(&agent.token),
            Self::Session(browser, _) => browser.sign(request),
        }
    }

    fn may(&self, sweep: &Sweep<'_>) -> bool {
        let (scheme, is) = match self {
            Self::Token(_, is) => ("token", is),
            Self::Session(_, is) => ("session", is),
        };
        let mut any = sweep.operation.spec["security"].as_array().unwrap().iter();
        any.any(|asked| {
            let asked = asked[scheme].as_array();
            asked.is_some_and(|asked| asked.iter().all(|one| is.iter().any(|is| one == is)))
        })
    }
}

impl Sweep<'_> {
    pub fn needs(&self) -> Needs {
        match self.operation.spec["security"].to_string().as_str() {
            "[{}]" => Needs::Nothing,
            r#"[{"session":[]}]"# => Needs::Session,
            r#"[{"github":[]}]"# => Needs::Signature,
            _ => Needs::Workspace,
        }
    }

    pub fn request(&self, sent: &Sent) -> RequestBuilder {
        self.signed(self.bare(sent))
    }

    pub fn signed(&self, request: RequestBuilder) -> RequestBuilder {
        match self.needs() {
            Needs::Nothing | Needs::Signature => request,
            Needs::Session => self.place.callers.admin.sign(request),
            Needs::Workspace => {
                let all = self.place.callers.all();
                let least = all.iter().find(|caller| caller.may(self));
                let least = least.unwrap_or_else(|| panic!("{}: nobody may call it", self.name));
                least.sign(request)
            }
        }
    }

    pub fn bare(&self, sent: &Sent) -> RequestBuilder {
        let url = reqwest::Url::parse_with_params(
            &format!("{}{}", self.place.url, sent.path),
            sent.query
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        );
        let request = self
            .place
            .http
            .request(self.operation.method.clone(), url.unwrap());
        match &sent.body {
            Some(body) => request.json(body),
            None if self.operation.uploads() => request
                .header("content-type", BYTES)
                .body("The bytes of a file."),
            None => request,
        }
    }

    pub async fn refuses_strangers(&self, valid: &Sent) {
        self.refused(self.bare(valid), 401, "no credential").await;
        for caller in self.place.callers.all() {
            if !caller.may(self) {
                let (Caller::Token(_, is) | Caller::Session(_, is)) = caller;
                let case = format!("a caller that is {is:?}");
                self.refused(caller.sign(self.bare(valid)), 403, &case)
                    .await;
            }
        }
    }

    pub async fn refuses_all_but_a_session(&self, valid: &Sent) {
        self.refused(self.bare(valid), 401, "no credential").await;
        let token = &self.place.callers.admins_program.token;
        let token = self.bare(valid).bearer_auth(token);
        self.refused(token, 403, "a token").await;
    }

    pub async fn refuses_an_unknown_session(&self, valid: &Sent) {
        let unknown = Browser::new(&self.place.url, "__Host-topos_session=wrong").open("acme");
        let unknown = unknown.sign(self.bare(valid));
        self.refused(unknown, 401, "an unknown session").await;
    }

    pub async fn refuses_other_workspaces(&self, valid: &Sent) {
        let bare = || self.bare(valid);
        let Callers { agent, admin, .. } = &self.place.callers;
        let unknown = bare().bearer_auth("topos_wrong");
        self.refused(unknown, 401, "an unknown token").await;
        let elsewhere = bare().bearer_auth(&agent.token);
        let elsewhere = elsewhere.header("Topos-Workspace", "zebra-space");
        self.refused(elsewhere, 403, "a token of another workspace")
            .await;
        let elsewhere = admin.open("zebra-space").sign(bare());
        self.refused(elsewhere, 403, "a session in another workspace")
            .await;
        let nowhere = Browser::new(&self.place.url, &admin.cookie).sign(bare());
        self.refused(nowhere, 400, "a session without a workspace")
            .await;
    }

    pub async fn caller_is_gone(&self) -> bool {
        let who = self.place.http.get(format!("{}/api/v1/me", self.place.url));
        let who = self.signed(who).send().await.unwrap();
        [401, 403].contains(&who.status().as_u16())
    }
}

#[test]
fn the_document_names_kinds_of_tokens_and_admins() {
    let document = topos_server::document();
    let kinds = document["components"]["schemas"]["TokenKind"].to_string();
    for operation in super::operations() {
        for asked in operation.spec["security"].as_array().unwrap() {
            let words = asked.as_object().unwrap().values().flat_map(|words| {
                let words = words.as_array().unwrap().iter();
                words.map(|word| word.as_str().unwrap())
            });
            for word in words {
                let known = word == "admin" || kinds.contains(&json!(word).to_string());
                assert!(known, "{}: {word}", operation.path);
            }
        }
    }
}
