//! What `docs/openapi.json` promises, without a server and without a database. That the server does
//! what it says is for `it/contract.rs`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use topos_api::{CommentVersion, DescriptionVersion, Issue, Project, Team};

const COMMITTED: &str = include_str!("../../../docs/openapi.json");

/// <https://spec.openapis.org/oas/3.2/schema/2026-11-12>, as it is there.
const OPENAPI: &str = include_str!("openapi-3.2-schema.json");

/// Schemas of what GitHub sends.
const GITHUB: [&str; 4] = ["Branch", "GitHubEvent", "PullRequest", "Repository"];

struct Operation<'a> {
    name: String,
    spec: &'a Value,
}

fn operations(document: &Value) -> Vec<Operation<'_>> {
    let paths = document["paths"].as_object().unwrap().iter();
    let all = paths.flat_map(|(path, item)| {
        let methods = item.as_object().unwrap().iter();
        methods.map(move |(method, spec)| Operation {
            name: format!("{} {path}", method.to_uppercase()),
            spec,
        })
    });
    all.collect()
}

/// Every value in the document, with the place where it is.
fn walk<'a>(value: &'a Value, place: &str, visit: &mut impl FnMut(&str, &'a Value)) {
    visit(place, value);
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                // An example is data, and may have a member of any name.
                if name != "example" {
                    walk(member, &format!("{place}/{name}"), visit);
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                walk(item, &format!("{place}/{index}"), visit);
            }
        }
        _ => {}
    }
}

fn references(value: &Value) -> Vec<(String, &str)> {
    let mut found = Vec::new();
    walk(value, "", &mut |place, value| {
        let name = value.get("$ref").and_then(Value::as_str);
        found.extend(name.map(|name| (place.to_owned(), name)));
    });
    found
}

#[test]
fn the_committed_document_is_the_one_that_the_server_serves() {
    let now = format!("{:#}\n", topos_server::document());
    let old = COMMITTED.lines().chain(std::iter::repeat("nothing"));
    let mut lines = now.lines().zip(old).enumerate();
    if let Some((line, (new, old))) = lines.find(|(_, (new, old))| new != old) {
        panic!(
            "docs/openapi.json is stale from line {}: it has {old:?}, and the server {new:?}. \
             Run: mise run openapi",
            line + 1
        );
    }
    assert!(
        now == COMMITTED,
        "docs/openapi.json is stale. Run: mise run openapi"
    );
}

#[test]
fn the_document_is_valid_openapi_3_2() {
    let document = topos_server::document();
    let schema = serde_json::from_str(OPENAPI).unwrap();
    let validator = jsonschema::options()
        .should_validate_formats(true)
        .build(&schema)
        .unwrap();
    let errors = validator.iter_errors(&document);
    let errors: Vec<_> = errors
        .map(|error| format!("{}: {}", error.instance_path(), error.masked()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    // That schema leaves the JSON Schemas inside to JSON Schema itself.
    for (name, schema) in document["components"]["schemas"].as_object().unwrap() {
        if let Err(error) = jsonschema::draft202012::meta::validate(schema) {
            panic!("{name}: {error}");
        }
    }
}

#[test]
fn every_reference_leads_somewhere_and_every_component_is_used() {
    let document = topos_server::document();
    let mut used = BTreeSet::new();
    for (place, name) in references(&document) {
        let pointer = name.strip_prefix('#').unwrap();
        assert!(document.pointer(pointer).is_some(), "{place}: {name}");
        used.insert(name.to_owned());
    }
    for (kind, all) in document["components"].as_object().unwrap() {
        // `security` names its schemes without `$ref`.
        for name in all
            .as_object()
            .unwrap()
            .keys()
            .filter(|_| kind != "securitySchemes")
        {
            let name = format!("#/components/{kind}/{name}");
            assert!(used.contains(&name), "nothing refers to {name}");
        }
    }
}

#[test]
fn every_operation_says_what_it_is() {
    let document = topos_server::document();
    let tags = document["tags"].as_array().unwrap();
    let tags: Vec<_> = tags
        .iter()
        .map(|tag| tag["name"].as_str().unwrap())
        .collect();
    let mut names = BTreeMap::new();
    let mut used = BTreeSet::new();
    for Operation { name, spec } in operations(&document) {
        let summary = spec["summary"].as_str().unwrap_or_default();
        assert!(!summary.is_empty(), "{name} has no summary");
        let id = spec["operationId"].as_str().unwrap_or_default();
        assert!(!id.is_empty(), "{name} has no operationId");
        if let Some(other) = names.insert(id.to_owned(), name.clone()) {
            panic!("{name} and {other} are both {id}");
        }
        match spec["tags"].as_array().unwrap().as_slice() {
            [tag] if tags.contains(&tag.as_str().unwrap()) => used.insert(tag.as_str().unwrap()),
            other => panic!("{name} needs one tag that the document declares: {other:?}"),
        };
    }
    let mut grouped = Vec::new();
    for group in document["x-tagGroups"].as_array().unwrap() {
        let tags = group["tags"].as_array().unwrap().iter();
        grouped.extend(tags.map(|tag| tag.as_str().unwrap()));
    }
    assert_eq!(grouped, tags, "each tag is in one group, in the same order");
    let tags: BTreeSet<_> = tags.into_iter().collect();
    assert_eq!(used, tags, "each tag has an operation");
}

#[test]
fn every_operation_documents_its_errors() {
    let document = topos_server::document();
    for Operation { name, spec } in operations(&document) {
        let responses = spec["responses"].as_object().unwrap();
        let has = |status: &str| responses.contains_key(status);
        assert!(
            responses.keys().any(|status| status.starts_with('4')),
            "{name}"
        );
        assert!(!has("default"), "{name} says nothing about `default`");
        let is_open = spec["security"] == json!([{}]);
        assert_eq!(has("401"), !is_open, "{name}: 401");
        for (status, response) in responses {
            let response = match response["$ref"].as_str() {
                Some(name) => document.pointer(&name[1..]).unwrap(),
                None => response,
            };
            let about = response["description"].as_str().unwrap_or_default();
            assert!(!about.is_empty(), "{name}: {status} has no description");
            if status.starts_with(['4', '5']) {
                let content = response["content"].as_object().unwrap();
                let content: Vec<_> = content.iter().collect();
                let problem = json!({ "schema": { "$ref": "#/components/schemas/Problem" } });
                assert_eq!(
                    content,
                    [(&"application/problem+json".to_owned(), &problem)],
                    "{name}: {status}"
                );
            }
        }
    }
}

/// The names that GitHub gives the fields of a delivery are GitHub's.
#[test]
fn every_field_and_parameter_of_topos_is_in_camel_case() {
    let document = topos_server::document();
    let mut wrong = Vec::new();
    let is_ours = |schema: &str| !GITHUB.contains(&schema);
    let schemas = document["components"]["schemas"].as_object().unwrap();
    let schemas = schemas.iter().filter(|(name, _)| is_ours(name));
    for (name, schema) in schemas {
        walk(schema, name, &mut |place, schema| {
            let fields = schema.get("properties").and_then(Value::as_object);
            let fields = fields.into_iter().flat_map(serde_json::Map::keys);
            let fields = fields.filter(|field| field.contains('_'));
            wrong.extend(fields.map(|field| format!("{place}/{field}")));
        });
    }
    let shared = document["components"]["parameters"].as_object().unwrap();
    let own = operations(&document).into_iter();
    let own = own.flat_map(|operation| operation.spec["parameters"].as_array().unwrap());
    for parameter in shared.values().chain(own) {
        let name = parameter["name"].as_str().unwrap_or_default();
        wrong.extend(name.contains('_').then(|| name.to_owned()));
    }
    for Operation { name, spec } in operations(&document) {
        let id = spec["operationId"].as_str().unwrap();
        let is_verb_noun = !id.contains('_') && id.contains(char::is_uppercase);
        assert!(is_verb_noun, "{name}: {id}");
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A field that may be missing and may be `null` has two ways to say one thing. What a request
/// takes is another matter: there `null` empties a field, and leaving it out keeps it.
#[test]
fn a_response_sends_every_field_but_those_that_a_list_leaves_out() {
    let document = topos_server::document();
    let left_out: BTreeMap<_, _> = [
        ("CommentVersion", CommentVersion::ONLY_ALONE),
        ("DescriptionVersion", DescriptionVersion::ONLY_ALONE),
        ("Issue", Issue::ONLY_ALONE),
        ("Project", Project::ONLY_ALONE),
        ("Team", Team::ONLY_ALONE),
    ]
    .into();
    let mut names = BTreeSet::new();
    let mut next: Vec<_> = operations(&document)
        .iter()
        .flat_map(|operation| references(&operation.spec["responses"]))
        .map(|(_, name)| name.to_owned())
        .collect();
    while let Some(name) = next.pop() {
        if names.insert(name.clone()) {
            let within = references(document.pointer(&name[1..]).unwrap());
            next.extend(within.into_iter().map(|(_, name)| name.to_owned()));
        }
    }
    let schemas = names
        .iter()
        .filter_map(|name| name.strip_prefix("#/components/schemas/"));
    for name in schemas {
        let left_out = left_out.get(name).copied().unwrap_or_default();
        let schema = &document["components"]["schemas"][name];
        walk(schema, name, &mut |place, schema| {
            let properties = schema.get("properties").and_then(Value::as_object);
            for (field, property) in properties.into_iter().flatten() {
                let required = schema["required"].as_array();
                let required = required.is_some_and(|all| all.contains(&json!(field)));
                let is_nullable = property.to_string().contains("\"null\"");
                let is_left_out = left_out.contains(&field.as_str());
                assert!(
                    required || !is_nullable || is_left_out,
                    "{place}/{field} is optional and nullable"
                );
                assert!(
                    !required || !is_left_out,
                    "{place}/{field} is not in a list"
                );
            }
        });
    }
}
