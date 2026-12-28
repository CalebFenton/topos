//! How the page reaches the server. `topos_api::replica::Api` decides what is sent again; a
//! [`FormRequest`] adds what a person at a form sees of a request.

use dioxus::prelude::*;
use serde::de::DeserializeOwned;
use topos_api::replica::{Api, RequestError};
use topos_api::{Call, Client, ClientSurface};
use uuid::Uuid;

use crate::platform;

thread_local! {
    /// Names this load of the page in each request.
    static PAGE_LOAD: String = format!("page:{}", Uuid::now_v7());
}

pub fn client() -> Client {
    let client = Client::new(&platform::server(), None).surface(ClientSurface::Web);
    PAGE_LOAD.with(|id| client.session(id))
}

pub fn api(client: Client) -> Api {
    Api::new(client, platform::online)
}

/// The requests of one form: whether one is under way, and why the last one failed.
#[derive(Clone, Copy, PartialEq)]
pub struct FormRequest {
    api: CopyValue<Api>,
    waiting: Signal<usize>,
    failure: Signal<Option<String>>,
}

pub fn use_form_request() -> FormRequest {
    let shared = try_consume_context::<Api>();
    FormRequest {
        api: use_hook(|| CopyValue::new(shared.unwrap_or_else(|| api(client())))),
        waiting: use_signal(|| 0),
        failure: use_signal(|| None),
    }
}

impl FormRequest {
    pub fn send<T: DeserializeOwned + 'static>(
        self,
        call: Call<T>,
        then: impl FnOnce(T) + 'static,
    ) {
        spawn(async move {
            match self.ask(call).await {
                Ok(value) => then(value),
                Err(error) => self.refuse(&error),
            }
        });
    }

    pub async fn ask<T: DeserializeOwned>(mut self, call: Call<T>) -> Result<T, RequestError> {
        self.waiting += 1;
        let _waiting = Waiting(self.waiting);
        self.failure.set(None);
        let api = self.api.peek().clone();
        api.send(&call).await
    }

    /// Reads what is typed. The form says what is wrong with it.
    pub fn parse<T: for<'a> TryFrom<&'a str, Error = String>>(self, text: &str) -> Option<T> {
        T::try_from(text).map_err(|why| self.fail(why)).ok()
    }

    pub fn refuse(self, error: &RequestError) {
        self.fail(words(error));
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

/// A form shows the message beside its fields, so the names of the fields are left out.
fn words(error: &RequestError) -> String {
    match error {
        RequestError::Refused(problem) if !problem.violations.is_empty() => {
            let violations = problem.violations.iter();
            let messages: Vec<_> = violations.map(|one| one.message.as_str()).collect();
            messages.join(" ")
        }
        error => error.to_string(),
    }
}

#[component]
pub fn Failure(form: FormRequest) -> Element {
    rsx! {
        if let Some(message) = form.failure() {
            p { class: "failure", role: "alert", "{message}" }
        }
    }
}
