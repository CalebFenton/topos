use reqwest::RequestBuilder;
use serde_json::{Value, json};
use topos_api::FieldCode;

use super::{Sweep, first_error};
use crate::github::signature;

const SIGNATURE: &str = "x-hub-signature-256";

impl Sweep<'_> {
    pub async fn takes_only_what_github_signed(&self) {
        let connect = self
            .place
            .http
            .put(format!("{}/api/v1/integrations/github", self.place.url));
        let made = self.place.callers.admin.sign(connect).send().await.unwrap();
        let made: Value = made.json().await.unwrap();
        let mine = made["url"].as_str().unwrap().rsplit('/').next().unwrap();
        let secret = made["secret"].as_str().unwrap();
        let valid = self.example().body.unwrap();
        let before = self.place.witness.head().await;
        self.checks_the_signature_first(mine, secret, &valid).await;
        self.holds_github_to_the_form(mine, secret, &valid).await;
        let after = self.place.witness.head().await;
        assert_eq!(after, before, "a refused call changed something");
        self.hears_an_event_once(mine, secret, valid).await;
    }

    fn to(&self, workspace: &str) -> RequestBuilder {
        let path = self.operation.path.replace("{workspaceSlug}", workspace);
        let request = self.place.http.post(format!("{}{path}", self.place.url));
        request.header("content-type", "application/json")
    }

    async fn checks_the_signature_first(&self, mine: &str, secret: &str, valid: &Value) {
        let text = valid.to_string();
        let right = signature(secret, text.as_bytes());
        let bare = self.to(mine).body(text.clone());
        self.refused(bare, 401, "no signature").await;
        let token = self.to(mine).bearer_auth(&self.place.callers.agent.token);
        self.refused(token.body(text.clone()), 401, "a token and no signature")
            .await;
        // Malformed JSON proves signature verification runs before body parsing.
        for wrong in ["", "sha256=00", &right] {
            let forged = self.to(mine).header(SIGNATURE, wrong).body("{");
            self.refused(forged, 401, "a wrong signature").await;
        }
        let mut answers = Vec::new();
        for workspace in ["zebra-space", "nobody-has-this", "%00"] {
            let elsewhere = self.to(workspace).header(SIGNATURE, &right);
            let elsewhere = elsewhere.body(text.clone());
            let problem = self.refused(elsewhere, 401, "another workspace").await;
            answers.push((problem.r#type, problem.detail));
        }
        assert!(answers.iter().all(|answer| *answer == answers[0]));
    }

    async fn holds_github_to_the_form(&self, mine: &str, secret: &str, valid: &Value) {
        let signed = |body: String| {
            let signature = signature(secret, body.as_bytes());
            self.to(mine).header(SIGNATURE, signature).body(body)
        };
        self.refused(signed("{".to_owned()), 400, "broken JSON")
            .await;
        let large = format!("{{\"x\":\"{}\"}}", "x".repeat(3 << 20));
        // Server may close the connection early on an oversized body.
        if let Ok(answer) = signed(large).send().await {
            self.is_problem(answer, 413, "a body of 3 MiB").await;
        }
        let form = "payload=%7B%7D";
        let path = self.operation.path.replace("{workspaceSlug}", mine);
        let sent = self.place.http.post(format!("{}{path}", self.place.url));
        let sent = sent
            .header("content-type", "application/x-www-form-urlencoded")
            .header(SIGNATURE, signature(secret, form.as_bytes()));
        self.refused(sent.body(form), 415, "a body that is a form")
            .await;
        let text = valid.to_string();
        let query = self.to(&format!("{mine}?colour=red"));
        let query = query.header(SIGNATURE, signature(secret, text.as_bytes()));
        let query = query.body(text);
        let problem = self.refused(query, 422, "an unknown parameter").await;
        assert_eq!(first_error(&problem), ("colour", FieldCode::UnknownField));
        for (field, wrong) in [
            ("title", Value::Null),
            ("title", json!("a\0b")),
            ("html_url", json!("ftp://github.com")),
            ("updated_at", json!("yesterday")),
        ] {
            let mut event = valid.clone();
            event["pull_request"][field] = wrong;
            let problem = self.refused(signed(event.to_string()), 422, field).await;
            assert_eq!(first_error(&problem).0, format!("pull_request.{field}"));
        }
    }

    /// Include unknown extra fields as GitHub does and verify replay is idempotent.
    async fn hears_an_event_once(&self, mine: &str, secret: &str, mut event: Value) {
        event["colour"] = json!("red");
        event["pull_request"]["colour"] = json!("red");
        let text = event.to_string();
        let mut heads = vec![self.place.witness.head().await];
        for _ in 0..2 {
            let sent = self
                .to(mine)
                .header(SIGNATURE, signature(secret, text.as_bytes()));
            let answer = sent.body(text.clone()).send().await.unwrap();
            assert_eq!(answer.status(), 200);
            let documented = &self.operation.spec["responses"]["200"];
            let schema = &documented["content"]["application/json"]["schema"];
            let body = answer.json().await.unwrap();
            self.is_documented(schema, &body, &self.name);
            assert_eq!(body["issues"], json!(["ENG-1"]));
            heads.push(self.place.witness.head().await);
        }
        assert!(heads[1] > heads[0] && heads[2] == heads[1]);
    }
}
