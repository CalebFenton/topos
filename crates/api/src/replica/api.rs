use std::fmt;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::time::Duration;

use futures_timer::Delay;
use futures_util::future::{Either, select};
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;

use crate::{Answer, Call, Client, ClientError, Problem, ProblemType, Request};

/// Request timeout to recover from silent dead connections reused by the browser.
pub(crate) const ANSWER: Duration = Duration::from_secs(20);

/// Gives up a write after this many server faults, so that it does not hold back the later ones.
const FAULTS: u32 = 3;

/// Why a request has no result. Each kind asks for something else.
#[derive(Clone, Debug, PartialEq)]
pub enum RequestError {
    /// The server says no, and would say so again.
    Refused(Problem),
    /// The server failed (500). The network is fine, and to wait for it changes nothing.
    ServerFault(Problem),
    /// No answer, or the server is busy: the same request can succeed later.
    Offline(String),
}

impl From<ClientError> for RequestError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Refused(problem) => Self::Refused(*problem),
            ClientError::NoAnswer {
                problem, reason, ..
            } => match problem {
                Some(problem) if problem.status == 500 => Self::ServerFault(*problem),
                _ => Self::Offline(reason),
            },
        }
    }
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(problem) => problem.fmt(f),
            Self::ServerFault(problem) if problem.request_id.is_nil() => problem.fmt(f),
            Self::ServerFault(problem) => write!(f, "{problem} Request {}.", problem.request_id),
            Self::Offline(reason) => f.write_str(reason),
        }
    }
}

type Online = Rc<dyn Fn() -> Pin<Box<dyn Future<Output = ()>>>>;

/// The one way from the browser to the server: how long to wait, what to send again, and when to
/// give up.
#[derive(Clone)]
pub struct Api {
    client: Client,
    online: Online,
}

impl Api {
    /// `online` ends when the network comes back.
    pub fn new<F: Future<Output = ()> + 'static>(
        client: Client,
        online: impl Fn() -> F + 'static,
    ) -> Self {
        Self {
            client,
            online: Rc::new(move || Box::pin(online())),
        }
    }

    /// Asks once, for a person who waits at a form and can press the button again.
    pub async fn send<T: DeserializeOwned>(&self, call: &Call<T>) -> Result<T, RequestError> {
        value_of(self.once(call).await?)
    }

    /// Waits for the network. A server fault ends it, so that the page can say so.
    pub async fn read<T: DeserializeOwned>(&self, call: &Call<T>) -> Result<T, RequestError> {
        value_of(self.settle(call, 1, || {}).await?)
    }

    /// Sends a write until the server gives a final answer, each time with the same key.
    /// `offline` hears of each try that got no answer.
    pub async fn write(
        &self,
        mut request: Request,
        offline: impl FnMut(),
    ) -> Result<Answer<Value>, RequestError> {
        let key = request.key.take();
        request.key = Some(key.unwrap_or_else(|| Uuid::now_v7().to_string()));
        self.settle(&request, FAULTS, offline).await
    }

    async fn settle(
        &self,
        request: &Request,
        faults: u32,
        mut offline: impl FnMut(),
    ) -> Result<Answer<Value>, RequestError> {
        let mut pause = Pause::default();
        let mut left = faults;
        loop {
            match self.once(request).await {
                Err(RequestError::Offline(_)) => offline(),
                Err(RequestError::ServerFault(_)) if left > 1 => left -= 1,
                outcome => return outcome,
            }
            pause.wait_for((self.online)()).await;
        }
    }

    async fn once(&self, request: &Request) -> Result<Answer<Value>, RequestError> {
        // Allows 1 s per 100 kB for uploads on slow connections.
        let bytes = request.file.as_ref().map_or(0, |file| file.len() as u64);
        let patience = ANSWER + Duration::from_secs(bytes / 100_000);
        match within(patience, self.client.answer(request)).await {
            Some(answer) => answer.map_err(RequestError::from),
            None => Err(RequestError::Offline("Topos did not answer.".to_owned())),
        }
    }
}

/// An answer that this page cannot read stays so, however often it asks.
pub fn value_of<T: DeserializeOwned>(answer: Answer<Value>) -> Result<T, RequestError> {
    let read = answer.read();
    read.map_err(|error| {
        RequestError::ServerFault(Problem::new(ProblemType::Internal, error.to_string()))
    })
}

pub(crate) async fn within<T>(limit: Duration, future: impl Future<Output = T>) -> Option<T> {
    match select(pin!(future), Delay::new(limit)).await {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}

pub(crate) struct Pause(Duration);

impl Default for Pause {
    fn default() -> Self {
        Self(Duration::from_millis(500))
    }
}

impl Pause {
    /// Waits no longer than until `online` ends.
    pub async fn wait_for(&mut self, online: impl Future<Output = ()>) {
        let pause = Delay::new(self.0);
        self.0 = match select(pause, pin!(online)).await {
            Either::Left(_) => (self.0 * 2).min(Duration::from_secs(15)),
            Either::Right(_) => Self::default().0,
        };
    }
}
