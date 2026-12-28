use std::cell::RefCell;
use std::future::ready;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures_channel::mpsc::unbounded;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use topos_api::replica::{Api, RequestError, Write, send};
use topos_api::{Call, Client, Problem, ProblemType, RelationType};

use crate::*;

/// What the server does with one request.
#[derive(Clone, Copy)]
enum Reply {
    /// Ends the connection without an answer.
    Drop,
    Fault,
    Refusal,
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
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Server {
    /// Gives `replies` in their order, one to each request.
    async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = asked.clone();
        tokio::spawn(async move {
            for reply in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read(&mut stream).await;
                heard.lock().unwrap().push(request);
                answer(&mut stream, reply).await;
            }
        });
        // The network is always back at once, so that no test waits for a pause.
        let api = Api::new(Client::new(&url, None), || ready(()));
        Self { api, asked }
    }

    /// Sends `writes`, and says what the replica hears of each.
    async fn send(&self, writes: Vec<Write>) -> Vec<(Uuid, Result<i64, String>)> {
        let (sender, receiver) = unbounded();
        for write in writes {
            sender.unbounded_send(write).ok().unwrap();
        }
        drop(sender);
        let mut heard = Vec::new();
        send(self.api.clone(), receiver, |event| {
            heard.push(match event {
                Event::Saved { key, seq } => (key, Ok(seq)),
                Event::Refused { key, detail } => (key, Err(detail)),
                other => panic!("no write says {other:?}"),
            });
        })
        .await;
        heard
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

async fn read(stream: &mut TcpStream) -> Asked {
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
    Asked {
        path: path.strip_prefix("/api/v1").unwrap().to_owned(),
        key: header("idempotency-key"),
        body: serde_json::from_slice(&bytes[head..]).unwrap_or_default(),
    }
}

async fn answer(stream: &mut TcpStream, reply: Reply) {
    let problem = |kind, detail| {
        let problem = Problem {
            request_id: Uuid::max(),
            ..Problem::new(kind, detail)
        };
        (problem.status, 0, serde_json::to_string(&problem).unwrap())
    };
    let (status, seq, body) = match reply {
        Reply::Drop => return,
        Reply::Fault => problem(ProblemType::Internal, "It broke."),
        Reply::Refusal => problem(ProblemType::NotFound, "It is gone."),
        Reply::Saved(seq) => (200, seq, "{}".to_owned()),
    };
    let head = format!(
        "HTTP/1.1 {status} X\r\nTopos-Seq: {seq}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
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
    // More than the tries of one request, so that the queue itself sends it again.
    let mut replies = vec![Reply::Drop; 4];
    replies.push(Reply::Saved(12));
    let server = Server::start(replies).await;
    let heard = server.send(vec![Write::from(&edit)]).await;
    assert_eq!(heard, [(edit.key, Ok(12))]);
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
