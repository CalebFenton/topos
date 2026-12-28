use std::cell::{Cell, RefCell};
use std::future::ready;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_channel::mpsc::unbounded;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use topos_api::replica::{Api, RequestError, Write, send};
use topos_api::{
    Call, Client, ClientError, ClientSurface, Issue, NewToken, Problem, ProblemType, RelationType,
    Token, TokenKind,
};

use crate::*;

/// What the server does with one request.
#[derive(Clone, Copy)]
enum Reply {
    /// Ends the connection without an answer.
    Drop,
    Fault,
    Refusal,
    /// What a proxy answers with this status, which is no JSON.
    Page(u16),
    /// Too many requests, and how many seconds to wait.
    Busy(u64),
    Saved(i64),
}

#[derive(Clone, Debug, PartialEq)]
struct Asked {
    path: String,
    key: Option<String>,
    body: Value,
}

struct Server {
    api: Api,
    client: Client,
    asked: Arc<Mutex<Vec<Asked>>>,
    /// The first line and the headers of each request.
    heads: Arc<Mutex<Vec<String>>>,
    /// How often the replica heard that the link is lost.
    lost: Cell<usize>,
}

impl Server {
    /// Gives `replies` in their order, one to each request.
    async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let kept = (asked.clone(), heads.clone());
        tokio::spawn(async move {
            for reply in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (head, request) = read(&mut stream).await;
                kept.0.lock().unwrap().push(request);
                kept.1.lock().unwrap().push(head);
                answer(&mut stream, reply).await;
            }
        });
        let client = Client::new(&url, None);
        // The network is always back at once, so that no test waits for a pause.
        let api = Api::new(client.clone(), || ready(()));
        Self {
            api,
            client,
            asked,
            heads,
            lost: Cell::default(),
        }
    }

    /// Sends `writes`, and says what the replica hears of each.
    async fn send(&self, writes: Vec<Write>) -> Vec<(Uuid, Result<i64, String>)> {
        let (sender, receiver) = unbounded();
        for write in writes {
            sender.unbounded_send(write).ok().unwrap();
        }
        drop(sender);
        let mut heard = Vec::new();
        let sent = send(self.api.clone(), receiver, |event| match event {
            Event::Saved { key, seq } => heard.push((key, Ok(seq))),
            Event::Refused { key, detail } => heard.push((key, Err(detail))),
            Event::Link(Link::Lost) => self.lost.update(|times| times + 1),
            other => panic!("no write says {other:?}"),
        });
        let sent = tokio::time::timeout(Duration::from_secs(20), sent).await;
        sent.expect("a write holds back the later ones for ever");
        heard
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

async fn read(stream: &mut TcpStream) -> (String, Asked) {
    let mut bytes = Vec::new();
    let head = loop {
        let end = bytes.windows(4).position(|four| four == b"\r\n\r\n");
        if let Some(end) = end {
            break end + 4;
        }
        assert!(stream.read_buf(&mut bytes).await.unwrap() > 0);
    };
    let text = String::from_utf8(bytes[..head].to_vec()).unwrap();
    let header = |name: &str| {
        let mut lines = text.lines().filter_map(|line| line.split_once(": "));
        let (_, value) = lines.find(|(found, _)| found.eq_ignore_ascii_case(name))?;
        Some(value.to_owned())
    };
    let length = header("content-length").map_or(0, |length| length.parse().unwrap());
    while bytes.len() < head + length {
        assert!(stream.read_buf(&mut bytes).await.unwrap() > 0);
    }
    let path = text.split(' ').nth(1).unwrap();
    let asked = Asked {
        path: path.strip_prefix("/api/v1").unwrap().to_owned(),
        key: header("idempotency-key"),
        body: serde_json::from_slice(&bytes[head..]).unwrap_or_default(),
    };
    (text, asked)
}

async fn answer(stream: &mut TcpStream, reply: Reply) {
    let problem = |kind, detail| {
        let problem = Problem {
            request_id: Uuid::max(),
            ..Problem::new(kind, detail)
        };
        (problem.status, 0, serde_json::to_string(&problem).unwrap())
    };
    let wait = match reply {
        Reply::Busy(wait) => format!("Retry-After: {wait}\r\n"),
        _ => String::new(),
    };
    let (status, seq, body) = match reply {
        Reply::Drop => return,
        Reply::Page(status) => (status, 0, "<h1>Sorry</h1>".to_owned()),
        Reply::Busy(_) => problem(ProblemType::RateLimited, "Too many."),
        Reply::Fault => problem(ProblemType::Internal, "It broke."),
        Reply::Refusal => problem(ProblemType::NotFound, "It is gone."),
        Reply::Saved(seq) => (200, seq, "{}".to_owned()),
    };
    let head = format!(
        "HTTP/1.1 {status} X\r\nTopos-Seq: {seq}\r\n{wait}Connection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all((head + &body).as_bytes()).await.unwrap();
}

fn low() -> IssuePatch {
    priority(Priority::Low)
}

#[tokio::test]
async fn a_write_without_an_answer_is_sent_again_with_its_key() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    let edit = world.edit(&issue, &low());
    // More than the tries of the CLI, and of a write that the server fails at.
    let mut replies = vec![Reply::Drop; 4];
    replies.push(Reply::Saved(12));
    let server = Server::start(replies).await;
    let heard = server.send(vec![Write::from(&edit)]).await;
    assert_eq!(heard, [(edit.key, Ok(12))]);
    assert_eq!(server.lost.get(), 4, "the page says that it is offline");
    let expected = Asked {
        path: format!("/issues/{}", issue.id),
        key: Some(edit.key.to_string()),
        body: json!({ "priority": "low" }),
    };
    assert_eq!(server.asked(), vec![expected; 5]);
}

#[tokio::test]
async fn a_write_that_the_server_fails_at_three_times_makes_way_for_the_next() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    let first = world.edit(&issue, &low());
    let next = world.edit(&issue, &status(world.team.statuses[3].id));
    let replies = vec![Reply::Fault, Reply::Fault, Reply::Fault, Reply::Saved(12)];
    let server = Server::start(replies).await;
    let heard = server
        .send(vec![Write::from(&first), Write::from(&next)])
        .await;
    let fault = format!("It broke. Request {}.", Uuid::max());
    assert_eq!(heard, [(first.key, Err(fault)), (next.key, Ok(12))]);
    let keys: Vec<_> = server.asked().into_iter().map(|one| one.key).collect();
    let [first, next] = [first.key, next.key].map(|key| Some(key.to_string()));
    assert_eq!(keys, [first.clone(), first.clone(), first, next]);
}

#[tokio::test]
async fn a_relation_waits_for_the_edit_that_was_made_before_it() {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    let edit = world.edit(&issue, &low());
    let named = issue.id.to_string().into();
    let answer = Rc::new(RefCell::new(None));
    let kept = answer.clone();
    let relate = Write {
        key: world.replica.await_write(vec![issue.id]),
        request: RelationType::Blocks
            .add(&named, &"ENG-2".into())
            .into_request(),
        then: Some(Box::new(move |answer| {
            kept.replace(Some(answer));
        })),
    };
    let relation = relate.key;
    assert_eq!(world.replica.unsaved().count(), 2);
    let mut replies = vec![Reply::Drop; 4];
    replies.extend([Reply::Saved(12), Reply::Refusal]);
    let server = Server::start(replies).await;
    let heard = server.send(vec![Write::from(&edit), relate]).await;
    let gone = "It is gone.".to_owned();
    assert_eq!(heard, [(edit.key, Ok(12)), (relation, Err(gone.clone()))]);
    let last = server.asked().pop().unwrap();
    assert_eq!(
        last.path,
        format!("/issues/{}/relations/blocks/ENG-2", issue.id)
    );
    assert_eq!(server.asked().len(), 6);
    let answer = answer.take();
    assert!(
        matches!(&answer, Some(Err(RequestError::Refused(_)))),
        "{answer:?}"
    );

    world.replica.apply(Event::Refused {
        key: relation,
        detail: gone,
    });
    assert_eq!(world.replica.refusals()[0].issues, [issue.id]);
    assert_eq!(world.drawn(&issue).priority, Priority::Low);
}

#[tokio::test]
async fn a_move_of_many_issues_goes_out_in_parts_that_follow_each_other() {
    let mut world = world();
    let rows: Vec<_> = (1..=121).map(|number| world.issue(number, 1)).collect();
    world.arrive(11, &rows.iter().collect::<Vec<_>>());
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    let (moved, last) = (&ids[..120], ids[120]);
    let after = IssuePatch {
        rank_after: Field(Some(Some(last.to_string().into()))),
        ..IssuePatch::default()
    };
    let edits = world.replica.edit(moved, &after);
    let replies = (12..15).map(Reply::Saved).collect();
    let server = Server::start(replies).await;
    let heard = server.send(edits.iter().map(Write::from).collect()).await;
    let seqs: Vec<_> = heard.into_iter().map(|(_, seq)| seq.unwrap()).collect();
    assert_eq!(seqs, [12, 13, 14]);
    let bodies: Vec<_> = server.asked().into_iter().map(|one| one.body).collect();
    let part = |issues: &[IssueId], after: IssueId| json!({ "issues": issues, "set": { "rankAfter": after } });
    assert_eq!(
        bodies,
        [
            part(&moved[..50], last),
            part(&moved[50..100], moved[49]),
            part(&moved[100..], moved[99]),
        ]
    );
}

#[tokio::test]
async fn a_read_waits_for_the_network_and_not_for_a_server_that_fails() {
    let mut replies = vec![Reply::Drop; 4];
    replies.extend([
        Reply::Saved(0),
        Reply::Fault,
        Reply::Refusal,
        Reply::Saved(0),
    ]);
    let server = Server::start(replies).await;
    let call = || Call::<Value>::get(["issues"]);
    assert_eq!(server.api.read(&call()).await, Ok(json!({})));
    let fault = server.api.read(&call()).await;
    assert!(
        matches!(fault, Err(RequestError::ServerFault(_))),
        "{fault:?}"
    );
    let refused = server.api.read(&call()).await;
    assert!(
        matches!(refused, Err(RequestError::Refused(_))),
        "{refused:?}"
    );
    // An answer that the page cannot read does not get better either.
    let strange = server.api.read(&Call::<Vec<i32>>::get(["issues"])).await;
    assert!(
        matches!(strange, Err(RequestError::ServerFault(_))),
        "{strange:?}"
    );
    assert_eq!(server.asked().len(), 8);
}

/// Two writes of one issue, the first of which meets `replies`.
async fn two(replies: Vec<Reply>) -> (Server, Vec<Result<i64, String>>) {
    let mut world = world();
    let issue = world.issue(1, 1);
    world.arrive(11, &[&issue]);
    let first = world.edit(&issue, &low());
    let next = world.edit(&issue, &status(world.team.statuses[3].id));
    let server = Server::start(replies).await;
    let writes = vec![Write::from(&first), Write::from(&next)];
    let heard = server.send(writes).await;
    (server, heard.into_iter().map(|(_, end)| end).collect())
}

#[tokio::test]
async fn a_refusal_of_a_proxy_ends_a_write_and_the_next_one_goes() {
    for status in [400, 403, 404, 413] {
        let (server, heard) = two(vec![Reply::Page(status), Reply::Saved(12)]).await;
        let [Err(why), Ok(12)] = &heard[..] else {
            panic!("{status}: {heard:?}");
        };
        assert!(why.contains(&status.to_string()), "{why}");
        assert_eq!(server.asked().len(), 2, "{status}");
        assert_eq!(server.lost.get(), 0, "{status}");
    }
}

#[tokio::test]
async fn a_fault_that_is_no_json_ends_a_write_after_three_tries() {
    for status in [500, 200] {
        let mut replies = vec![Reply::Page(status); 3];
        replies.push(Reply::Saved(12));
        let (server, heard) = two(replies).await;
        assert!(matches!(heard[..], [Err(_), Ok(12)]), "{status}: {heard:?}");
        assert_eq!(server.asked().len(), 4, "{status}");
    }
}

#[tokio::test]
async fn a_write_waits_for_a_proxy_that_does_not_reach_the_server() {
    let statuses = [408, 502, 503, 504, 502];
    let mut replies: Vec<_> = statuses.map(Reply::Page).into();
    replies.extend([Reply::Saved(12), Reply::Saved(13)]);
    let (server, heard) = two(replies).await;
    assert_eq!(heard, [Ok(12), Ok(13)]);
    assert_eq!(server.lost.get(), statuses.len());
}

#[tokio::test]
async fn a_busy_server_gets_the_pause_that_it_asks_for() {
    let start = Instant::now();
    let replies = vec![Reply::Busy(1), Reply::Saved(12), Reply::Saved(13)];
    let (server, heard) = two(replies).await;
    assert_eq!(heard, [Ok(12), Ok(13)]);
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(server.asked().len(), 3);
}

#[tokio::test]
async fn a_read_ends_with_the_page_of_a_proxy() {
    let server = Server::start([404, 500, 200].map(Reply::Page).into()).await;
    let read = async || {
        let call = Call::<Value>::get(["issues"]);
        let read = server.api.read(&call);
        let read = tokio::time::timeout(Duration::from_secs(20), read).await;
        read.expect("it reads for ever").unwrap_err()
    };
    let RequestError::Refused(problem) = read().await else {
        panic!("a 404 is a refusal");
    };
    assert_eq!(problem.status, 404);
    for status in [500, 200] {
        let error = read().await;
        assert!(
            matches!(error, RequestError::ServerFault(_)),
            "{status}: {error:?}"
        );
    }
}

/// The server cannot give the secret of a token twice, and the name is taken by then.
#[tokio::test]
async fn a_token_is_asked_for_once() {
    for reply in [Reply::Drop, Reply::Page(503), Reply::Busy(0), Reply::Fault] {
        let server = Server::start(vec![reply; 3]).await;
        let new = NewToken {
            name: "laptop".try_into().unwrap(),
            kind: TokenKind::Agent,
            expires_at: Field(None),
        };
        let made = server.api.send(&Token::create(&new)).await;
        assert!(made.is_err());
        let paths: Vec<_> = server.asked().into_iter().map(|one| one.path).collect();
        assert_eq!(paths, ["/tokens"]);
    }
}

#[tokio::test]
async fn the_cli_tries_three_times_and_not_after_a_refusal() {
    let call = Issue::get(&"ENG-1".into());
    let server = Server::start(vec![Reply::Page(502), Reply::Drop, Reply::Page(504)]).await;
    let lost = server.client.answer(&call).await;
    assert!(
        matches!(lost, Err(ClientError::NoAnswer { .. })),
        "{lost:?}"
    );
    assert_eq!(server.asked().len(), 3);

    let server = Server::start(vec![Reply::Page(413)]).await;
    match server.client.answer(&call).await {
        Err(ClientError::Refused(problem)) => assert_eq!(problem.status, 413),
        other => panic!("a 413 is final, and not {other:?}"),
    }
}

#[tokio::test]
async fn each_request_says_what_sends_it() {
    let server = Server::start(vec![Reply::Saved(0); 2]).await;
    let client = server.client.clone().user_agent("toposctl/1.2.3");
    let client = client.surface(ClientSurface::Mcp);
    let client = client.command("tool:topos_claim_issue").session("pi:one");
    client.answer(&Issue::get(&"ENG-1".into())).await.unwrap();
    client.open(&Issue::get(&"ENG-1".into())).await.unwrap();
    for head in server.heads.lock().unwrap().iter() {
        for line in [
            "user-agent: toposctl/1.2.3",
            "topos-client-surface: mcp",
            "topos-client-command: tool:topos_claim_issue",
            "topos-client-session: pi:one",
        ] {
            assert!(head.contains(&format!("\r\n{line}\r\n")), "{line}: {head}");
        }
    }
}

/// What the environment calls a session can have a line break, which no header has.
#[tokio::test]
async fn a_name_that_no_header_can_have_is_left_out() {
    let server = Server::start(vec![Reply::Saved(0)]).await;
    let client = server.client.clone().session("pi:one\r\nCookie: two");
    client.answer(&Issue::get(&"ENG-1".into())).await.unwrap();
    let head = server.heads.lock().unwrap().remove(0);
    assert!(!head.contains("two") && !head.contains("session"), "{head}");
}
