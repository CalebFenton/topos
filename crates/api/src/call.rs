use std::fmt::Write as _;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use bytes::Bytes;
use serde::Serialize;
use serde_json::Value;

/// Typed API request paired with its expected response type `T`.
#[derive(Debug)]
pub struct Call<T> {
    request: Request,
    answer: PhantomData<fn() -> T>,
}

/// Type-erased request so transport code is monomorphized once rather than per response type.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    /// Path relative to `/api/v1`, including query string.
    pub path: String,
    pub body: Option<Value>,
    /// Raw upload bytes sent instead of a JSON body.
    pub file: Option<Bytes>,
    /// `Idempotency-Key` header value; the client generates one for writes when `None`.
    pub key: Option<String>,
}

// Manual impl to avoid requiring `T: Clone`.
impl<T> Clone for Call<T> {
    fn clone(&self) -> Self {
        Self {
            request: self.request.clone(),
            answer: PhantomData,
        }
    }
}

impl<T> Deref for Call<T> {
    type Target = Request;

    fn deref(&self) -> &Request {
        &self.request
    }
}

impl<T> DerefMut for Call<T> {
    fn deref_mut(&mut self) -> &mut Request {
        &mut self.request
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl<T> Call<T> {
    /// Percent-encodes each path segment individually so values containing `/` stay single segments.
    pub fn new<'a>(method: Method, path: impl IntoIterator<Item = &'a str>) -> Self {
        let mut encoded = String::new();
        for segment in path {
            encoded.push('/');
            encode(&mut encoded, segment);
        }
        Self {
            request: Request {
                method,
                path: encoded,
                body: None,
                file: None,
                key: None,
            },
            answer: PhantomData,
        }
    }

    pub fn get<'a>(path: impl IntoIterator<Item = &'a str>) -> Self {
        Self::new(Method::Get, path)
    }

    pub fn post<'a>(path: impl IntoIterator<Item = &'a str>, body: &impl Serialize) -> Self {
        Self::new(Method::Post, path).body(body)
    }

    pub fn patch<'a>(path: impl IntoIterator<Item = &'a str>, body: &impl Serialize) -> Self {
        Self::new(Method::Patch, path).body(body)
    }

    pub fn put<'a>(path: impl IntoIterator<Item = &'a str>) -> Self {
        Self::new(Method::Put, path)
    }

    pub fn delete<'a>(path: impl IntoIterator<Item = &'a str>) -> Self {
        Self::new(Method::Delete, path)
    }

    #[must_use]
    pub fn body(mut self, body: &impl Serialize) -> Self {
        self.body = Some(to_value(body));
        self
    }

    /// Appends non-null fields of `query` as URL query parameters.
    #[must_use]
    pub fn query(mut self, query: &impl Serialize) -> Self {
        let Value::Object(fields) = to_value(query) else {
            unreachable!("a query is a struct")
        };
        for (name, value) in fields {
            let text = match value {
                Value::Null => continue,
                Value::String(text) => text,
                other => other.to_string(),
            };
            let and = if self.path.contains('?') { '&' } else { '?' };
            self.path.push(and);
            self.path.push_str(&name);
            self.path.push('=');
            encode(&mut self.path, &text);
        }
        self
    }

    pub fn into_request(self) -> Request {
        self.request
    }

    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }
}

fn to_value(value: &impl Serialize) -> Value {
    serde_json::to_value(value).expect("API types serialize to JSON")
}

pub fn percent_encoded(text: &str) -> String {
    let mut encoded = String::new();
    encode(&mut encoded, text);
    encoded
}

/// Percent-encodes all bytes except RFC 3986 unreserved characters.
fn encode(out: &mut String, text: &str) {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            write!(out, "%{byte:02X}").expect("writing to a string");
        }
    }
}
