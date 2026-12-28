use super::*;

fn operations() -> Vec<Operation> {
    all(&topos_server::document(), &["agent"])
}

#[test]
fn a_tool_has_one_meaning_for_each_argument() {
    for operation in operations() {
        let fields = operation.schema["properties"].as_object().unwrap();
        let body = operation.example.iter().filter_map(Value::as_object);
        for name in body.flat_map(Map::keys) {
            let elsewhere = operation.path.contains(&format!("{{{name}}}"))
                || operation.in_query.contains(name);
            assert!(!elsewhere, "{}: {name}", operation.name);
            assert!(fields.contains_key(name), "{}: {name}", operation.name);
        }
        let schema = serde_json::to_string(&operation.schema).unwrap();
        assert!(!schema.contains("$ref"), "{}: {schema}", operation.name);
    }
}

#[test]
fn every_operation_can_be_called_with_its_example() {
    let document = topos_server::document();
    for operation in operations() {
        let path = format!("/api/v1{}", operation.path);
        let method = format!("{:?}", operation.method).to_lowercase();
        let spec = &document["paths"][&path][&method];
        let mut arguments = Map::new();
        let mut expected = path.clone();
        let parameters = spec["parameters"].as_array().unwrap().iter();
        for parameter in parameters.map(|one| resolve(&document, one)) {
            let (name, example) = (parameter["name"].as_str().unwrap(), &parameter["example"]);
            if parameter["in"] == "path" {
                let text = example.as_str().unwrap().replace(' ', "%20");
                expected = expected.replace(&format!("{{{name}}}"), &text.replace('@', "%40"));
            }
            if parameter["in"] != "header" && !example.is_null() {
                arguments.insert(name.to_owned(), example.clone());
            }
        }
        if let Some(Value::Object(body)) = &operation.example {
            arguments.extend(body.clone());
        }
        if operation.body == Body::File {
            arguments.insert("path".to_owned(), "Cargo.toml".into());
        }
        let request = operation.call(arguments).unwrap();
        assert_eq!(request.file.is_some(), operation.body == Body::File);
        let sent = request.path.split('?').next().unwrap();
        assert_eq!(format!("/api/v1{sent}"), expected);
        assert_eq!(request.body, operation.example, "{}", operation.name);
    }
}

#[test]
fn an_operation_that_this_build_does_not_know_is_a_tool() {
    let mut document = topos_server::document();
    let token = json!([{ "token": [] }]);
    let bytes = json!({ "content": { "application/octet-stream": {} } });
    let lines = json!({ "content": { "application/x-ndjson": {} } });
    let done = json!({ "204": { "description": "Done." } });
    let lamp = json!([{ "name": "lamp", "in": "path", "required": true }]);
    document["paths"]["/api/v1/lamps/{lamp}"] = json!({
        "put": { "operationId": "light_lamp", "security": token, "responses": done,
                 "parameters": lamp },
        "post": { "operationId": "send_bytes", "security": token, "responses": done,
                  "parameters": lamp, "requestBody": bytes },
        "get": { "operationId": "read_bytes", "security": token,
                 "responses": { "200": bytes } },
        "patch": { "operationId": "read_lines", "security": token,
                   "responses": { "200": lines } },
        "delete": { "operationId": "in_a_browser", "security": [{ "session": [] }],
                    "responses": done },
    });
    let all = all(&document, &["agent"]);
    let new = all.iter().filter(|o| o.path == "/lamps/{lamp}");
    let [light, read, send] = new.collect::<Vec<_>>()[..] else {
        panic!("three of the five are tools");
    };
    let lamp = Map::from_iter([("lamp".to_owned(), json!("a/b"))]);
    assert_eq!(light.call(lamp.clone()).unwrap().path, "/lamps/a%2Fb");
    assert!(read.schema["properties"]["save_to"].is_object());
    assert_eq!(send.schema["required"], json!(["lamp", "path"]));
    assert_eq!(send.call(lamp.clone()).unwrap_err(), "`path` is missing.");
    let mut with_file = lamp;
    with_file.insert("path".to_owned(), "Cargo.toml".into());
    let call = send.call(with_file).unwrap();
    assert!(call.file.as_ref().unwrap().starts_with(b"[package]"));
}

#[test]
fn a_caller_is_offered_what_the_document_allows_it() {
    let offered = |caller: &[&str]| {
        let all = all(&topos_server::document(), caller).into_iter();
        let allowed = all.filter(|operation| operation.allowed);
        allowed.map(|operation| operation.name).collect::<Vec<_>>()
    };
    let cases: [(&[&str], [bool; 4]); 4] = [
        (&["read_only"], [true, false, false, false]),
        (&["agent"], [true, true, false, false]),
        (&["person"], [true, true, true, false]),
        (&["person", "admin"], [true, true, true, true]),
    ];
    for (caller, expected) in cases {
        let offered = offered(caller);
        let has = |name: &str| offered.iter().any(|known| known == name);
        let found = [
            "get_issue",
            "create_issue",
            "follow_issue",
            "create_invitations",
        ]
        .map(has);
        assert_eq!(found, expected, "{caller:?}");
        assert!(!has("create_token"), "{caller:?}: only a browser can");
    }
}

#[test]
fn a_missing_part_of_the_path_is_named() {
    let all = operations();
    let read = all.iter().find(|o| o.name == "get_issue").unwrap();
    assert_eq!(read.call(Map::new()).unwrap_err(), "`issue` is missing.");
}

#[test]
fn a_command_line_says_what_json_says() {
    let all = operations();
    let arguments = |name: &str, pairs: &[(&str, &str)]| {
        let operation = all.iter().find(|o| o.name == name).unwrap();
        let pairs = pairs
            .iter()
            .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()));
        Value::Object(operation.arguments(pairs.collect()))
    };
    let edit = [
        ("issue", "ENG-1"),
        ("title", "404"),
        ("assignee", "null"),
        ("estimate", "3"),
        ("add_labels", "bug"),
        ("add_labels", "true"),
        ("remove_labels", r#"["a b", "c"]"#),
        ("expect", r#"{"assignee": "ann"}"#),
        ("no_such_field", "x"),
    ];
    assert_eq!(
        arguments("update_issue", &edit),
        json!({ "issue": "ENG-1", "title": "404", "assignee": null, "estimate": 3,
                "add_labels": ["bug", "true"], "remove_labels": ["a b", "c"],
                "expect": { "assignee": "ann" }, "no_such_field": "x" })
    );
    let status = [("team", "ENG"), ("name", "null"), ("review", "true")];
    assert_eq!(
        arguments("create_status", &status),
        json!({ "team": "ENG", "name": "null", "review": true })
    );
}
