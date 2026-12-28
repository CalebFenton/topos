//! A TCP proxy in front of the server that breaks the answer to one request.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy)]
pub enum Fault {
    /// The server does what the request asks, and nobody hears of it.
    Lost,
    /// The connection ends in the middle of the answer.
    CutShort,
}

/// Address of a proxy that breaks the answers to the requests that start with `request`, such as
/// `PATCH /api/v1/issues/ENG-1 `. The server sees the first of them only: when the client tries
/// again by itself, it gets no answer either.
pub fn start(server: &str, request: &'static str, fault: Fault) -> String {
    let server = server.strip_prefix("http://").unwrap().to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let broken = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let (server, broken) = (server.clone(), broken.clone());
            std::thread::spawn(move || forward(client?, &server, request, fault, &broken));
        }
    });
    url
}

fn forward(
    client: TcpStream,
    server: &str,
    request: &str,
    fault: Fault,
    broken: &AtomicBool,
) -> std::io::Result<()> {
    let mut client = BufReader::new(client);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if client.read_line(&mut head)? == 0 {
            return Ok(());
        }
    }
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        let is_length = name.eq_ignore_ascii_case("content-length");
        is_length.then(|| value.parse().unwrap())
    });
    let mut body = vec![0; length.unwrap_or(0)];
    client.read_exact(&mut body)?;
    let breaks = head.starts_with(request);
    if breaks && broken.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    // One request for each connection, so that the answer ends where the connection does.
    let head = head.replacen("\r\n", "\r\nConnection: close\r\n", 1);
    let mut upstream = TcpStream::connect(server)?;
    upstream.write_all(head.as_bytes())?;
    upstream.write_all(&body)?;
    let mut answer = Vec::new();
    upstream.read_to_end(&mut answer)?;
    let sent = match fault {
        _ if !breaks => answer.len(),
        Fault::Lost => 0,
        Fault::CutShort => answer.len() - 1,
    };
    client.get_mut().write_all(&answer[..sent])
}
