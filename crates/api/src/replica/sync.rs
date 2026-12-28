use std::pin::pin;
use std::time::Duration;

use crate::{Client, ClientError, IssueId, ProblemType, Request, SyncEvent, SyncPage};
use futures_timer::Delay;
use futures_util::future::{Either, select};
use futures_util::{Stream, StreamExt as _};

use super::{Event, Rows};

/// Server sends a heartbeat at least every 15 s; 45 s of silence means the stream died.
const SILENCE: Duration = Duration::from_secs(45);

/// Request timeout to recover from silent dead connections reused by the browser.
pub(crate) const ANSWER: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// Initial sync in progress; holds the issue count loaded so far.
    Loading(usize),
    Live,
    Lost,
    Refused(String),
    /// Protocol or schema mismatch with the server; requires a page reload.
    Outdated,
}

impl Default for Link {
    fn default() -> Self {
        Self::Loading(0)
    }
}

/// `online` ends when the network comes back. The stream then starts again at once: the one from
/// before can be dead without an error.
pub async fn follow(client: Client, online: impl AsyncFn(), mut emit: impl FnMut(Event)) {
    let mut reached = None;
    let mut pause = Pause::default();
    loop {
        let end = {
            let reading = pin!(read(&client, &mut reached, &mut pause, &mut emit));
            match select(reading, pin!(online())).await {
                Either::Left((end, _)) => end,
                Either::Right(_) => continue,
            }
        };
        match end {
            Link::Lost => {
                emit(Event::Link(Link::Lost));
                pause.wait_for(online()).await;
            }
            end => return emit(Event::Link(end)),
        }
    }
}

async fn read(
    client: &Client,
    reached: &mut Option<i64>,
    pause: &mut Pause,
    emit: &mut impl FnMut(Event),
) -> Link {
    let result: Result<(), Link> = async {
        let after = match *reached {
            Some(seq) => seq,
            None => *reached.insert(load(client, emit).await?),
        };
        let mut lines = lines(open(client, &SyncEvent::stream(after)).await?);
        while let Some(line) = within(SILENCE, lines.next()).await.flatten() {
            match line? {
                SyncEvent::Rows { seq, rows } => {
                    *reached = Some(seq);
                    *pause = Pause::default();
                    emit(Event::Changed { seq, rows });
                }
                SyncEvent::Reset => {
                    *reached = None;
                    break;
                }
            }
        }
        Ok(())
    }
    .await;
    result.err().unwrap_or(Link::Lost)
}

async fn load(client: &Client, emit: &mut impl FnMut(Event)) -> Result<i64, Link> {
    let mut rows = Rows::default();
    let first = page(client, None).await?;
    rows.merge(first.rows);
    let mut next = first.next;
    while next.is_some() {
        emit(Event::Link(Link::Loading(rows.issues.len())));
        let page = page(client, next).await?;
        rows.merge(page.rows);
        next = page.next;
    }
    emit(Event::Loaded {
        seq: first.seq,
        me: first.me,
        rows: Box::new(rows),
    });
    Ok(first.seq)
}

async fn page(client: &Client, after: Option<IssueId>) -> Result<SyncPage, Link> {
    let answer = open(client, &SyncPage::get(after)).await?;
    let body = within(ANSWER, answer.bytes()).await;
    let body = body.and_then(Result::ok).ok_or(Link::Lost)?;
    serde_json::from_slice(&body).map_err(|_| Link::Outdated)
}

async fn open(client: &Client, call: &Request) -> Result<reqwest::Response, Link> {
    match within(ANSWER, client.open(call)).await {
        Some(Ok(answer)) => Ok(answer),
        Some(Err(ClientError::Refused(problem))) => Err(match problem.r#type {
            ProblemType::Unauthenticated | ProblemType::Forbidden => Link::Refused(problem.detail),
            _ => Link::Outdated,
        }),
        Some(Err(ClientError::NoAnswer { .. })) | None => Err(Link::Lost),
    }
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
    pub async fn wait(&mut self) {
        Delay::new(self.0).await;
        self.0 = (self.0 * 2).min(Duration::from_secs(15));
    }

    /// Waits no longer than until `online` ends.
    pub async fn wait_for(&mut self, online: impl Future<Output = ()>) {
        let is_online = matches!(
            select(pin!(self.wait()), pin!(online)).await,
            Either::Right(_)
        );
        if is_online {
            *self = Self::default();
        }
    }
}

fn lines(answer: reqwest::Response) -> impl Stream<Item = Result<SyncEvent, Link>> + Unpin {
    let state = (Box::pin(answer.bytes_stream()), Vec::new());
    Box::pin(futures_util::stream::try_unfold(
        state,
        |(mut body, mut unread)| async move {
            // Track scanned prefix so multi-chunk lines are not rescanned O(n^2).
            let mut seen = 0;
            loop {
                if let Some(end) = unread[seen..].iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = unread.drain(..=seen + end).collect();
                    let event = serde_json::from_slice(&line).map_err(|_| Link::Outdated)?;
                    return Ok(Some((event, (body, unread))));
                }
                seen = unread.len();
                match body.next().await {
                    Some(chunk) => unread.extend_from_slice(&chunk.map_err(|_| Link::Lost)?),
                    None => return Ok(None),
                }
            }
        },
    ))
}
