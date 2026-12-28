//! The tools that a model sees. It pays for every word of them in each of its requests.

use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{Map, Value, json};

use super::operation::{self, Operation};

pub const DESCRIBE: &str = "topos_describe_operation";
pub const CALL: &str = "topos_call_operation";

/// An operation that is a tool of its own, because agents use it often. `CALL` has the others:
/// clients fold a long list of tools, and models choose worse from one.
struct Direct {
    operation: &'static str,
    /// What it is for and when to use it. The document says more, to who asks with `DESCRIBE`.
    about: &'static str,
    /// Arguments that the tool takes and does not show. `DESCRIBE` shows them.
    hidden: &'static [&'static str],
}

const DIRECT: [Direct; 10] = [
    Direct {
        operation: "searchIssues",
        about: "Search issues by words and by meaning, with their comments and closed ones too, \
                best match first. Before you create an issue, search once with the whole draft.",
        hidden: &[],
    },
    Direct {
        operation: "listSimilarIssues",
        about: "List the issues that are most like an issue: likely duplicates.",
        hidden: &[],
    },
    Direct {
        operation: "listIssues",
        about: "List the issues that match a filter, last updated first.",
        hidden: &[],
    },
    Direct {
        operation: "getIssueContext",
        about: "Read an issue whole: description, every comment, links, relations, and files.",
        hidden: &[],
    },
    Direct {
        operation: "createIssue",
        about: "Create an issue. The answer has the nearest issues as `similar`.",
        hidden: &["number", "ref"],
    },
    Direct {
        operation: "updateIssue",
        about: "Change fields of an issue. A field that you leave out stays, and null clears one. \
                To start work use `topos_claim_issue`.",
        hidden: &["labels", "rankAfter", "rankBefore", "team"],
    },
    Direct {
        operation: "claimIssue",
        about: "Take an issue to work on: it moves to the team's first started status. A 409 says \
                that somebody has it: leave it alone.",
        hidden: &[],
    },
    Direct {
        operation: "createComment",
        about: "Comment on an issue. `@username` tells that person.",
        hidden: &[],
    },
    Direct {
        operation: "createLink",
        about: "Link a URL, such as a pull request, to an issue.",
        hidden: &[],
    },
    Direct {
        operation: "addRelation",
        about: "Say how `issue` stands to `relatedIssue`. `duplicate_of` also closes `issue`.",
        hidden: &[],
    },
];

/// The operation that a tool of its own calls.
pub fn direct(tool: &str) -> Option<&'static Operation> {
    let operation = Operation::find(tool).filter(|operation| operation.tool == tool)?;
    let mut all = DIRECT.iter();
    all.any(|direct| direct.operation == operation.name)
        .then_some(operation)
}

pub fn list(caller: &[&str]) -> Vec<Tool> {
    let own = DIRECT.iter().filter_map(|direct| {
        let operation = Operation::find(direct.operation).expect("a test lists every tool");
        operation.allows(caller).then(|| tool(direct, operation))
    });
    own.chain(general(caller)).collect()
}

fn tool(direct: &Direct, operation: &Operation) -> Tool {
    let mut schema = operation.schema.clone();
    let properties = schema["properties"].as_object_mut();
    let properties = properties.expect("`Operation::new` made it");
    // The way to try a write is worth no tokens in every tool, and `call` sets `similar`.
    properties.retain(|name, _| {
        !matches!(name.as_str(), "dryRun" | "similar") && !direct.hidden.contains(&name.as_str())
    });
    for (name, property) in properties {
        *property = match name.as_str() {
            // The instructions say what these are, once for all tools.
            "fields" | "issue" | "team" => json!({ "type": "string" }),
            // Its text is the whole language of filters.
            "filter" => json!({ "type": "string", "description": property["description"] }),
            _ => brief(property),
        };
    }
    Tool::new(operation.tool.clone(), direct.about, schema).with_annotations(
        ToolAnnotations::new()
            .read_only(operation.reads())
            // None of them deletes or merges.
            .destructive(false)
            .open_world(false),
    )
}

/// What a model needs to write the argument. The server checks the rest, and says what is wrong.
fn brief(schema: &Value) -> Value {
    let mut brief = Map::new();
    for name in ["type", "enum", "required"] {
        brief.extend(
            schema
                .get(name)
                .map(|value| (name.to_owned(), value.clone())),
        );
    }
    if schema["format"] == "date" {
        brief.insert("format".to_owned(), "date".into());
    }
    if let Some(Value::Object(properties)) = schema.get("properties") {
        let properties = properties.iter();
        let properties = properties.map(|(name, one)| (name.clone(), self::brief(one)));
        brief.insert("properties".to_owned(), properties.collect());
    }
    if let Some(items) = schema.get("items") {
        let mut items = self::brief(items);
        // The list says what is in it.
        items
            .as_object_mut()
            .map(|items| items.remove("description"));
        brief.insert("items".to_owned(), items);
    }
    // The values of an enum describe themselves.
    if let Some(Value::String(about)) = schema.get("description")
        && !brief.contains_key("enum")
    {
        let about = about.replace('\n', " ");
        let first = about
            .split_once(". ")
            .map_or(about.as_str(), |(first, _)| first);
        let first = first.trim_end_matches('.');
        brief.insert("description".to_owned(), format!("{first}.").into());
    }
    brief.into()
}

fn general(caller: &[&str]) -> [Tool; 2] {
    let others =
        operation::names(|operation| operation.allows(caller) && direct(&operation.tool).is_none());
    let schema = |properties: Value| {
        let schema =
            json!({ "type": "object", "properties": properties, "required": ["operation"] });
        schema.as_object().cloned().unwrap_or_default()
    };
    let operation = json!({ "type": "string" });
    [
        Tool::new(
            DESCRIBE,
            "Show everything that an operation does and takes, with an example.",
            schema(json!({ "operation": operation })),
        )
        .with_annotations(ToolAnnotations::new().read_only(true).open_world(false)),
        Tool::new(
            CALL,
            format!(
                "Call any other operation of Topos. Look at it with `{DESCRIBE}` first when it \
                 takes more than the names in the path. The operations: {others}."
            ),
            schema(json!({
                "operation": operation,
                "arguments": { "type": "object",
                               "description": "What the operation takes, in one flat object." }
            })),
        )
        .with_annotations(ToolAnnotations::new().read_only(false).open_world(false)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes that a tool may take; about 4 are a token.
    const MOST: usize = 1300;
    /// The two that take every field of an issue, and the one that names every other operation.
    const WIDE: usize = 2250;
    const ALL: usize = 9400;

    /// Every word of the tools of an agent is in `tools.snapshot`, so that a diff shows what a
    /// change of the API costs each request of a model. `UPDATE_SNAPSHOT=1` writes it again.
    #[test]
    fn the_tools_are_as_in_the_snapshot_and_cost_little() {
        let mut lines = Vec::new();
        let mut all = 0;
        for tool in list(&["agent"]) {
            let shown = json!({ "name": tool.name, "description": tool.description,
                                "inputSchema": tool.input_schema });
            let size = shown.to_string().len();
            let is_wide = matches!(
                &*tool.name,
                "topos_create_issue" | "topos_update_issue" | CALL
            );
            let most = if is_wide { WIDE } else { MOST };
            assert!(size <= most, "{}: {size} bytes, over {most}", tool.name);
            all += size;
            lines.push(format!("{}  {size} bytes", tool.name));
            lines.push(format!("  {}", tool.description.unwrap_or_default()));
            let required = &tool.input_schema["required"];
            for (name, schema) in tool.input_schema["properties"].as_object().unwrap() {
                let is_required = required.as_array().unwrap().contains(&json!(name));
                let mark = if is_required { "*" } else { "" };
                lines.push(format!("  {name}{mark}: {schema}"));
            }
        }
        assert!(all <= ALL, "{all} bytes in all, over {ALL}");
        let found = format!("{}\nall: {all} bytes\n", lines.join("\n"));
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/mcp/tools.snapshot");
        if std::env::var_os("UPDATE_SNAPSHOT").is_some() {
            std::fs::write(file, &found).unwrap();
        }
        let kept = std::fs::read_to_string(file).unwrap_or_default();
        assert!(
            found == kept,
            "The tools are not as in {file}. Read what changed: UPDATE_SNAPSHOT=1 mise run test \
             --bin toposctl tools, then git diff.\n{found}"
        );
    }

    #[test]
    fn a_tool_is_named_after_its_operation() {
        assert_eq!(direct("topos_claim_issue").unwrap().name, "claimIssue");
        assert!(direct("topos_create_label").is_none(), "it is no tool");
        assert!(direct("claimIssue").is_none(), "it is no name of a tool");
    }

    #[test]
    fn a_token_that_reads_gets_no_tool_that_writes() {
        let tools = list(&["read_only"]);
        let names: Vec<_> = tools.iter().map(|tool| &*tool.name).collect();
        let reads = [
            "topos_search_issues",
            "topos_list_similar_issues",
            "topos_list_issues",
            "topos_get_issue_context",
            DESCRIBE,
            CALL,
        ];
        assert_eq!(names, reads);
        let others = tools.last().unwrap().description.as_ref().unwrap();
        assert!(others.contains("listLabels") && !others.contains("createLabel"));
    }
}
