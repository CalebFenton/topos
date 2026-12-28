pub mod operation;

use std::sync::Arc;

use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer, ServerInitializeError};
use rmcp::{ErrorData, ServiceExt as _};
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;
use topos_api::{Call, Client, ClientError, Me, Role, TokenKind};

use self::operation::{Answered, Operation, compact};
use crate::topos::Topos;

/// High-frequency operations exposed as dedicated MCP tools (kept small to
/// limit prompt token overhead and avoid client tool-folding); all others use
/// `call_operation`.
const TOOLS: [&str; 9] = [
    "searchIssues",
    "listSimilarIssues",
    "listIssues",
    "getIssueContext",
    "createIssue",
    "updateIssue",
    "createComment",
    "createLink",
    "addRelation",
];

/// Client tool-list cache TTL; bounded so server deploys surface new operations.
const FRESH_MS: u64 = 10 * 60 * 1000;

const INSTRUCTIONS: &str = include_str!("mcp/instructions.md");

struct Tools {
    client: Client,
    operations: Mutex<Option<Arc<Vec<Operation>>>>,
}

pub async fn serve(topos: &Topos) -> Result<(), ClientError> {
    let tools = Tools {
        client: topos.client().clone(),
        operations: Mutex::default(),
    };
    let broken = |reason: String| ClientError::NoAnswer {
        reason,
        key: None,
        problem: None,
    };
    let running = match tools.serve(rmcp::transport::stdio()).await {
        Ok(running) => running,
        // Treat clean disconnect before initialization (such as a discovery-only probe) as success.
        Err(ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(error) => return Err(broken(error.to_string())),
    };
    let ended = running.waiting().await;
    ended.map_err(|error| broken(error.to_string()))?;
    Ok(())
}

async fn operations(client: &Client) -> Result<Vec<Operation>, ClientError> {
    Ok(operation::all(
        &document(client).await?,
        &caller(client).await,
    ))
}

pub async fn document(client: &Client) -> Result<Value, ClientError> {
    client.send(&Call::get(["openapi.json"])).await
}

pub async fn caller(client: &Client) -> Vec<&'static str> {
    // If `/me` fails (bad token), fall back to `agent`; individual calls return the auth error.
    let me = client.send(&Me::get()).await.ok();
    let token = me.as_ref().and_then(|me| me.token.as_ref());
    let kind = match token.map(|token| token.kind) {
        Some(TokenKind::ReadOnly) => "read_only",
        Some(TokenKind::Person) => "person",
        Some(TokenKind::Agent) | None => "agent",
    };
    let admin = me.is_some_and(|me| me.role == Role::Admin);
    let admin = admin.then_some("admin");
    std::iter::once(kind).chain(admin).collect()
}

impl Tools {
    async fn read_operations(&self) -> Result<Arc<Vec<Operation>>, ClientError> {
        let operations = Arc::new(operations(&self.client).await?);
        *self.operations.lock().await = Some(operations.clone());
        Ok(operations)
    }

    /// Looks up an operation by name, refreshing the cached OpenAPI list on
    /// miss in case the server added it.
    async fn find(&self, name: &str) -> Result<(Arc<Vec<Operation>>, usize), String> {
        let place = |all: &[Operation]| all.iter().position(|operation| operation.name == name);
        let known = self.operations.lock().await.clone();
        if let Some(all) = known
            && let Some(place) = place(&all)
        {
            return Ok((all, place));
        }
        let all = self.read_operations().await;
        let all = all.map_err(|error| error.to_string())?;
        match place(&all) {
            Some(place) => Ok((all, place)),
            None => Err(format!(
                "No operation \"{name}\". There are: {}.",
                names(&all, |operation| operation.allowed)
            )),
        }
    }

    /// Returns response text blocks: block 0 is API JSON or file text; optional
    /// block 1 carries notices (such as replay warnings) so block 0 stays valid
    /// JSON.
    async fn call(
        &self,
        tool: &str,
        mut arguments: Map<String, Value>,
    ) -> Result<Vec<String>, String> {
        let general = matches!(tool, "describe_operation" | "call_operation");
        if !general && !TOOLS.contains(&tool) {
            return Err(format!(
                "No tool \"{tool}\". Call an operation that is not a tool with \
                 `call_operation`: {{\"operation\": \"{tool}\", \"arguments\": {{}}}}."
            ));
        }
        // Handle models that route `describe_operation` through `call_operation`.
        if tool == "call_operation"
            && arguments
                .get("operation")
                .is_some_and(|name| name == "describe_operation")
            && let Some(Value::Object(inner)) = arguments.remove("arguments")
        {
            return Box::pin(self.call("describe_operation", inner)).await;
        }
        let named = arguments.get("operation").and_then(Value::as_str);
        let name = match named {
            Some(name) if general => name.to_owned(),
            None if general => return Err("`operation` is missing.".to_owned()),
            _ => tool.to_owned(),
        };
        let (all, place) = self.find(&name).await?;
        let operation = &all[place];
        if tool == "describe_operation" {
            return Ok(vec![operation.describe()]);
        }
        if general {
            arguments = match arguments.remove("arguments") {
                Some(Value::Object(arguments)) => arguments,
                None | Some(Value::Null) => Map::new(),
                Some(_) => return Err("`arguments` is an object.".to_owned()),
            };
        }
        if operation.lists_similar() {
            arguments.entry("similar").or_insert(true.into());
        }
        let answered = operation.run(&self.client, arguments, None).await;
        let answer = match answered.map_err(|error| match error {
            // Append operation schema when `call_operation` fails argument validation.
            error if general && Operation::guessed(&error) => {
                format!("{error}\n\n{}", operation.describe())
            }
            ClientError::NoAnswer { reason, .. } if !operation.reads() => {
                format!("{reason} The write may be saved: read before you send it again.")
            }
            error => error.to_string(),
        })? {
            Answered::File(text) => return Ok(vec![text]),
            Answered::Json(answer) => answer,
        };
        let mut texts = vec![if answer.value.is_null() {
            "Done.".to_owned()
        } else {
            compact(answer.value).to_string()
        }];
        if answer.replayed {
            let again = "This was created before, within a day, by the same request. Change \
                         the text to make another.";
            texts.push(again.to_owned());
        }
        Ok(texts)
    }
}

fn names(all: &[Operation], which: impl Fn(&Operation) -> bool) -> String {
    let names = all.iter().filter(|operation| which(operation));
    let names: Vec<_> = names.map(|operation| operation.name.as_str()).collect();
    names.join(", ")
}

fn tool(operation: &Operation) -> Tool {
    let mut schema = operation.schema.clone();
    // The way to try a write is worth no tokens in every tool; `describe_operation` has it.
    // `call` sets `similar`.
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties.remove("dryRun");
        properties.remove("similar");
    }
    // Strip `fields` description from per-tool schemas; instructions document it once.
    if let Some(field) = schema["properties"].get_mut("fields") {
        *field = json!({ "type": "string" });
    }
    let name = operation.name.clone();
    let mut about = operation.about.clone();
    if let Some(example) = &operation.example {
        about = format!("{about}\nExample: {example}");
    }
    Tool::new(name, about, schema).with_annotations(
        ToolAnnotations::new()
            .read_only(operation.reads())
            // None of the dedicated TOOLS delete or merge data.
            .destructive(false)
            .open_world(false),
    )
}

fn general(all: &[Operation]) -> [Tool; 2] {
    let others = names(all, |operation| {
        operation.allowed && !TOOLS.contains(&operation.name.as_str())
    });
    let schema = |properties: Value, required: Value| {
        let schema = json!({ "type": "object", "properties": properties, "required": required });
        schema.as_object().cloned().unwrap_or_default()
    };
    let operation = json!({ "type": "string" });
    [
        Tool::new(
            "describe_operation",
            "What an operation of `call_operation` does and takes, with an example.",
            schema(json!({ "operation": operation }), json!(["operation"])),
        )
        .with_annotations(ToolAnnotations::new().read_only(true).open_world(false)),
        Tool::new(
            "call_operation",
            format!(
                "Call any other operation of Topos. Look at it with `describe_operation` first \
                 when it takes more than the names in the path. The operations: {others}."
            ),
            schema(
                json!({
                    "operation": operation,
                    "arguments": { "type": "object",
                                   "description": "What the operation takes, in one flat object." }
                }),
                json!(["operation"]),
            ),
        )
        .with_annotations(ToolAnnotations::new().read_only(false).open_world(false)),
    ]
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        let tools = ServerCapabilities::builder().enable_tools().build();
        ServerConfig::new(tools)
            .with_server_info(Implementation::new("topos", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let all = self.read_operations().await;
        let all = all.map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
        let own = TOOLS.iter().filter_map(|name| {
            let mut all = all.iter();
            all.find(|operation| operation.allowed && operation.name == *name)
        });
        let tools = own.map(tool).chain(general(&all)).collect();
        Ok(ListToolsResult::with_all_items(tools)
            .with_ttl_ms(FRESH_MS)
            .with_cache_scope(CacheScope::Private))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        let result = match self.call(&request.name, arguments).await {
            Ok(texts) => {
                CallToolResult::success(texts.into_iter().map(ContentBlock::text).collect())
            }
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        };
        Ok(result.into())
    }
}
