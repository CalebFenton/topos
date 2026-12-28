//! Repairs the schemas that `utoipa` derives from the types.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use topos_api::{CommentVersion, DescriptionVersion, Issue, Problem, ProblemType, Project, Team};
use utoipa::{PartialSchema as _, ToSchema as _};

use super::components::{catalog, reference};
use super::operations;

/// The fields that a list leaves out unless `fields` names them.
const LEFT_OUT_OF_LISTS: [(&str, &[&str]); 5] = [
    ("CommentVersion", CommentVersion::ONLY_ALONE),
    ("DescriptionVersion", DescriptionVersion::ONLY_ALONE),
    ("Issue", Issue::ONLY_ALONE),
    ("Project", Project::ONLY_ALONE),
    ("Team", Team::ONLY_ALONE),
];

pub fn add_problem(components: &mut Value) {
    let mut schemas = vec![(Problem::name().into_owned(), Problem::schema())];
    Problem::schemas(&mut schemas);
    for (name, schema) in schemas {
        components[name] = json!(schema);
    }
    let about = components["ProblemType"]["description"].as_str();
    let about = about.unwrap_or_default();
    // `utoipa` does not read the names that the macro of the catalog gives the variants.
    components["ProblemType"] = json!({
        "type": "string",
        "enum": ProblemType::ALL,
        "description": format!("{about}\n\n{}", catalog(|_| true)),
    });
}

/// An open enum reads a word that it does not know as `Unknown`. A server never sends that.
pub fn hide_unknown(components: &mut Value) {
    for schema in components
        .as_object_mut()
        .into_iter()
        .flat_map(Map::values_mut)
    {
        if let Some(words) = schema.get_mut("enum").and_then(Value::as_array_mut) {
            words.retain(|word| word != "unknown");
        }
    }
}

/// `utoipa` names a generic type after its argument (`Page_Issue`, `Field_Option_Ref`), and copies
/// the schema of the argument into it. This puts a `$ref` there, calls `Page_Issue` `IssuePage`,
/// and puts the schema of a `Field` where it is used: `required` says that it may be left out.
pub fn name_type_arguments(document: &mut Value) {
    let Some(schemas) = document["components"]["schemas"].as_object_mut() else {
        return;
    };
    let generic: Vec<_> = schemas
        .keys()
        .filter(|name| name.contains('_'))
        .cloned()
        .collect();
    let mut places = Map::new();
    for name in generic {
        let mut schema = schemas.remove(&name).expect("a key of the map");
        let (outer, inner) = (name.split('_').next(), name.rsplit('_').next());
        let inner = inner.unwrap_or_default();
        let copy = match outer {
            Some("Page") => schema.pointer_mut("/properties/items/items"),
            _ if name.contains("_Vec_") => schema.pointer_mut("/items"),
            _ if name.contains("_Option_") => {
                let either = schema.get_mut("oneOf").and_then(Value::as_array_mut);
                let mut either = either.into_iter().flatten();
                either.find(|one| one["type"] != "null")
            }
            _ => Some(&mut schema),
        };
        let is_type = inner.starts_with(|c: char| c.is_ascii_uppercase()) && inner != "String";
        if let Some(copy) = copy.filter(|_| is_type) {
            let copy = std::mem::replace(copy, reference("schemas", inner));
            schemas.entry(inner).or_insert(copy);
        }
        let used = if outer == Some("Page") {
            let page = format!("{inner}Page");
            schemas.insert(page.clone(), schema);
            reference("schemas", &page)
        } else {
            schema
        };
        places.insert(format!("#/components/schemas/{name}"), used);
    }
    schemas.sort_keys();
    replace_references(document, &places);
}

fn replace_references(value: &mut Value, places: &Map<String, Value>) {
    if let Some(schema) = value["$ref"].as_str().and_then(|name| places.get(name)) {
        let description = value.get("description").cloned();
        *value = schema.clone();
        if let Some(description) = description {
            value["description"] = description;
        }
    }
    match value {
        Value::Object(members) => members
            .values_mut()
            .for_each(|v| replace_references(v, places)),
        Value::Array(items) => items.iter_mut().for_each(|v| replace_references(v, places)),
        _ => {}
    }
}

/// `utoipa` lets every `Option` be missing. A response sends each one, as `null` when it is empty,
/// but for what a list leaves out.
pub fn require_what_is_always_sent(document: &mut Value) {
    let mut sent = BTreeSet::new();
    let mut taken = BTreeSet::new();
    for operation in operations(&document["paths"]) {
        schemas_in(document, &operation["responses"], &mut sent);
        schemas_in(document, &operation["requestBody"], &mut taken);
    }
    for name in sent.difference(&taken) {
        let left_out = LEFT_OUT_OF_LISTS.iter().find(|(schema, _)| schema == name);
        let left_out = left_out.map_or(&[][..], |(_, fields)| fields);
        let schema = &mut document["components"]["schemas"][name];
        let parts = match schema.get_mut("allOf").and_then(Value::as_array_mut) {
            Some(parts) => parts.iter_mut().collect(),
            None => vec![schema],
        };
        for part in parts {
            let Some(properties) = part["properties"].as_object() else {
                continue;
            };
            let mut required: Vec<_> = part["required"].as_array().cloned().unwrap_or_default();
            let nullable = properties
                .iter()
                .filter(|(_, property)| is_nullable(property));
            required.extend(nullable.map(|(name, _)| json!(name)));
            required.retain(|name| !left_out.iter().any(|field| name == field));
            let position = |name: &Value| {
                let mut names = properties.keys();
                names.position(|key| name == key)
            };
            required.sort_by_key(position);
            required.dedup();
            part["required"] = required.into();
        }
    }
}

fn is_nullable(schema: &Value) -> bool {
    let has_null = |list: &Value| {
        let mut list = list.as_array().into_iter().flatten();
        list.any(|one| one == "null" || one["type"] == "null")
    };
    has_null(&schema["type"]) || has_null(&schema["oneOf"])
}

/// Collects the names of the schemas that `value` leads to.
fn schemas_in(document: &Value, value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(members) => {
            let name = members.get("$ref").and_then(Value::as_str);
            let name = name.and_then(|name| name.strip_prefix("#/components/schemas/"));
            if let Some(name) = name
                && found.insert(name.to_owned())
            {
                schemas_in(document, &document["components"]["schemas"][name], found);
            }
            for member in members.values() {
                schemas_in(document, member, found);
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| schemas_in(document, item, found)),
        _ => {}
    }
}
