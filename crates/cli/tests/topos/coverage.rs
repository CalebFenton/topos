//! Each operation that an agent may call has a command of its own.

use std::collections::BTreeSet;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::Cli;

/// One command for each operation, by the noun. What the server answers does not matter here: other
/// tests run these commands to their end.
const COMMANDS: &str = "
issue list
issue get ENG-1
issue create -T ENG -t Title
issue create-many [{}]
issue update ENG-1 --status Done
issue update ENG-1 ENG-2 --status Done
issue claim ENG-1
issue delete ENG-1
issue restore ENG-1
issue merge ENG-1 --into ENG-2 --yes
issue similar ENG-1
issue versions ENG-1
issue versions ENG-1 2
issue activity ENG-1
search words
comment list ENG-1
comment create ENG-1 -b Text
comment get ID
comment update ID -b Text
comment delete ID
comment restore ID
comment versions ID
comment versions ID 1
link list ENG-1
link get ID
link create ENG-1 https://x.test/
link delete ENG-1 https://x.test/
relation create ENG-1 blocks ENG-2
relation delete ENG-1 blocks ENG-2
file upload Cargo.toml
file get ID
file get ID -j
file delete ID
file restore ID
project list
project get Login
project create Login -T ENG
project update Login --status started
project delete Login --yes
project versions Login
project versions Login 1
milestone list Login
milestone get Login Beta
milestone create Login Beta
milestone update Login Beta --name Gamma
milestone delete Login Beta --yes
team list
team get ENG
team create ENG Engineering
team update ENG --name Core
status list ENG
status get Done -T ENG
status create Blocked -T ENG --category started
status update Done -T ENG --name Finished
status delete Done -T ENG --yes
label list
label get bug
label create bug
label update bug --name defect
label delete bug --yes
cycle list ENG
cycle get active -T ENG
view list
view get Bugs
view create Bugs --filter label:bug
view update Bugs --name Defects
view delete Bugs --yes
user list
user get me
inbox list
token list
token get me
token delete me
favorite list
favorite create issue ENG-1
favorite create project Login
favorite create view Bugs
favorite delete issue ENG-1
favorite delete project Login
favorite delete view Bugs
workspace get
workspace github
workspace invitations
auth status
changes --after 0
";

/// Notes what it is asked for, and knows one link and nothing else.
fn listen(asked: Arc<Mutex<Vec<(String, String)>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let link = json!({ "items": [{
        "id": "0193a7c2-9d14-7c55-8e21-4f0b6a7c8d9e", "issue": "ENG-1", "url": "https://x.test/",
        "title": null, "pullRequest": null, "createdAt": "2026-12-22T12:00:00Z",
        "createdBy": { "user": "ann", "agent": false, "client": "web" },
    }], "head": 1 });
    let missing = json!({
        "type": "/problems/not-found", "title": "Not found", "status": 404, "detail": "Not here.",
        "requestId": "0193a7c2-9d14-7c55-8e21-4f0b6a7c8d9e",
    });
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let mut client = BufReader::new(client.unwrap());
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                client.read_line(&mut head).unwrap();
            }
            let length = head.to_lowercase();
            let length = length
                .split_once("content-length: ")
                .map_or(0, |(_, rest)| rest.lines().next().unwrap().parse().unwrap());
            client.read_exact(&mut vec![0; length]).unwrap();
            let mut words = head.split([' ', '?']);
            let (method, path) = (words.next().unwrap(), words.next().unwrap());
            let (status, body) = match (method, path) {
                ("GET", "/api/v1/issues/ENG-1/links") => ("200 OK", link.to_string()),
                _ => ("404 Not Found", missing.to_string()),
            };
            let mut asked = asked.lock().unwrap();
            asked.push((method.to_lowercase(), path.to_owned()));
            write!(
                client.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    url
}

/// The operation that the server runs for a request: the path with the fewest variables.
fn operation(document: &Value, method: &str, path: &str) -> String {
    let parts: Vec<_> = path.split('/').collect();
    let variables = |template: &str| template.matches('{').count();
    let matches = |template: &str| {
        let template: Vec<_> = template.split('/').collect();
        let mut pairs = template.iter().zip(&parts);
        template.len() == parts.len() && pairs.all(|(t, p)| t.starts_with('{') || t == p)
    };
    let paths = document["paths"].as_object().unwrap().iter();
    let found = paths.filter(|(template, item)| matches(template) && item.get(method).is_some());
    let (_, item) = found
        .min_by_key(|(template, _)| variables(template))
        .unwrap_or_else(|| panic!("no operation {method} {path}"));
    item[method]["operationId"].as_str().unwrap().to_owned()
}

#[test]
fn every_operation_of_an_agent_has_a_command() {
    let document = include_str!("../../../../docs/openapi.json");
    let document: Value = serde_json::from_str(document).unwrap();
    let asked = Arc::<Mutex<Vec<_>>>::default();
    let cli = Cli::new(&listen(asked.clone()), "topos_x");
    for line in COMMANDS.lines().filter(|line| !line.is_empty()) {
        let before = asked.lock().unwrap().len();
        let output = cli.run(line);
        let code = output.status.code();
        assert!(matches!(code, Some(0 | 3)), "{line}: {output:?}");
        assert!(asked.lock().unwrap().len() > before, "{line} asks nothing");
    }
    let asked = asked.lock().unwrap();
    let reached: BTreeSet<_> = asked
        .iter()
        .map(|(method, path)| operation(&document, method, path))
        .collect();
    let paths = document["paths"].as_object().unwrap().values();
    let operations = paths.flat_map(|item| item.as_object().unwrap().values());
    let of_an_agent = operations.filter(|operation| {
        let mut ways = operation["security"].as_array().unwrap().iter();
        ways.any(|way| way["token"] == json!([]) || way["token"] == json!(["agent"]))
    });
    let of_an_agent: BTreeSet<_> = of_an_agent
        .map(|operation| operation["operationId"].as_str().unwrap().to_owned())
        .collect();
    assert!(of_an_agent.len() > 70, "{}", of_an_agent.len());
    let missing: Vec<_> = of_an_agent.difference(&reached).collect();
    assert!(
        missing.is_empty(),
        "no command reaches {missing:?}: add one, and its line to COMMANDS"
    );
}
