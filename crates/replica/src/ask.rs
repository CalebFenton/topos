use std::time::Duration;

use serde_json::Value;
use topos_api::{Answer, Client, ClientError, Request};

use crate::sync::{ANSWER, Pause, within};

pub async fn ask(client: &Client, request: &Request) -> Result<Answer<Value>, ClientError> {
    let answer = within(patience(request), client.answer(request)).await;
    answer.unwrap_or_else(|| {
        Err(ClientError::NoAnswer {
            reason: "Topos did not answer.".to_owned(),
            key: request.key.clone(),
            problem: None,
        })
    })
}

/// Allows 1 s per 100 kB for uploads on slow connections.
fn patience(request: &Request) -> Duration {
    let bytes = request.file.as_ref().map_or(0, |file| file.len() as u64);
    ANSWER + Duration::from_secs(bytes / 100_000)
}

pub async fn read(client: &Client, request: &Request) -> Result<Answer<Value>, ClientError> {
    let mut pause = Pause::default();
    loop {
        match ask(client, request).await {
            Err(ClientError::NoAnswer { .. }) => pause.wait().await,
            answer => return answer,
        }
    }
}
