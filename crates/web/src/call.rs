use dioxus::prelude::*;
use serde::de::DeserializeOwned;
use topos_api::replica::ask;
use topos_api::{Answer, Call, Client, ClientError};

use crate::platform;

#[derive(Clone, Copy, PartialEq)]
pub struct Calls {
    client: CopyValue<Client>,
    waiting: Signal<usize>,
    failure: Signal<Option<String>>,
}

pub fn use_calls() -> Calls {
    let client = try_consume_context::<Client>();
    Calls {
        client: use_hook(|| {
            CopyValue::new(client.unwrap_or_else(|| Client::new(&platform::server(), None)))
        }),
        waiting: use_signal(|| 0),
        failure: use_signal(|| None),
    }
}

impl Calls {
    pub fn send<T: DeserializeOwned + 'static>(
        self,
        call: Call<T>,
        then: impl FnOnce(T) + 'static,
    ) {
        spawn(async move {
            match self.ask(call).await {
                Ok(value) => then(value),
                Err(error) => self.fail(words(&error)),
            }
        });
    }

    pub async fn ask<T: DeserializeOwned>(mut self, call: Call<T>) -> Result<T, ClientError> {
        self.waiting += 1;
        let _waiting = Waiting(self.waiting);
        self.failure.set(None);
        let client = self.client.peek().clone();
        ask(&client, &call).await.and_then(Answer::read)
    }

    pub fn read<T: for<'a> TryFrom<&'a str, Error = String>>(self, text: &str) -> Option<T> {
        T::try_from(text).map_err(|why| self.fail(why)).ok()
    }

    pub fn fail(mut self, why: String) {
        self.failure.set(Some(why));
    }

    pub fn busy(&self) -> bool {
        *self.waiting.read() > 0
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.read().clone()
    }

    pub fn dismiss(mut self) {
        self.failure.set(None);
    }
}

struct Waiting(Signal<usize>);

impl Drop for Waiting {
    fn drop(&mut self) {
        // Component may have unmounted while the request was in flight.
        if let Ok(mut waiting) = self.0.try_write() {
            *waiting -= 1;
        }
    }
}

fn words(error: &ClientError) -> String {
    match error {
        ClientError::Refused(problem) if !problem.violations.is_empty() => {
            let messages: Vec<_> = problem
                .violations
                .iter()
                .map(|e| e.message.as_str())
                .collect();
            messages.join(" ")
        }
        error => error.to_string(),
    }
}

#[component]
pub fn Failure(calls: Calls) -> Element {
    rsx! {
        if let Some(message) = calls.failure() {
            p { class: "failure", role: "alert", "{message}" }
        }
    }
}
