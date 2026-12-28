use super::*;

#[test]
fn a_tool_has_one_meaning_for_each_argument() {
    for operation in OPERATIONS.iter() {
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
    let document: Value = serde_json::from_str(DOCUMENT).unwrap();
    for operation in OPERATIONS.iter() {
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
fn a_caller_is_offered_what_the_document_allows_it() {
    let cases: [(&[&str], [bool; 4]); 4] = [
        (&["read_only"], [true, false, false, false]),
        (&["agent"], [true, true, false, false]),
        (&["person"], [true, true, true, false]),
        (&["person", "admin"], [true, true, true, true]),
    ];
    for (caller, expected) in cases {
        let found = [
            "getIssue",
            "createIssue",
            "followIssue",
            "createInvitations",
        ]
        .map(|name| Operation::find(name).unwrap().allows(caller));
        assert_eq!(found, expected, "{caller:?}");
    }
}

#[test]
fn a_missing_part_of_the_path_is_named() {
    let read = Operation::find("getIssue").unwrap();
    assert_eq!(read.call(Map::new()).unwrap_err(), "`issue` is missing.");
}

#[test]
fn a_file_goes_by_its_path() {
    let send = Operation::find("uploadFile").unwrap();
    assert_eq!(send.schema["required"], json!(["path"]));
    assert_eq!(send.call(Map::new()).unwrap_err(), "`path` is missing.");
    let read = Operation::find("getFileContent").unwrap();
    assert!(read.schema["properties"]["saveTo"].is_object());
}

#[test]
fn an_operation_has_the_names_that_models_write() {
    for name in ["createLabel", "create_label", "topos_create_label"] {
        assert_eq!(Operation::find(name).unwrap().name, "createLabel", "{name}");
    }
    assert!(
        Operation::find("createToken").is_none(),
        "only a browser can"
    );
}
