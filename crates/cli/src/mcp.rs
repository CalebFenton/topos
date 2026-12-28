mod operation;
mod tools;

use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer, ServerInitializeError};
use rmcp::{ErrorData, ServiceExt as _};
use serde_json::{Map, Value};
use topos_api::{Client, ClientSurface, Me, Role, TokenKind};

use self::operation::{Answered, Operation, compact};
use self::tools::{CALL, DESCRIBE};
use crate::failure::{Exit, Failure};
use crate::session::{ApiSession, CommandResult};

/// How long a client may keep the list of tools. The role of the person behind a token can change.
const FRESH_MS: u64 = 10 * 60 * 1000;

const INSTRUCTIONS: &str = include_str!("mcp/instructions.md");

struct Tools {
    client: Client,
}

pub async fn serve(session: &ApiSession) -> CommandResult {
    let tools = Tools {
        client: session.client().clone().surface(ClientSurface::Mcp),
    };
    let running = match tools.serve(rmcp::transport::stdio()).await {
        Ok(running) => running,
        // Treat clean disconnect before initialization (such as a discovery-only probe) as success.
        Err(ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(error) => return Err(Failure::io("MCP", &error)),
    };
    let ended = running.waiting().await;
    ended.map_err(|error| Failure::io("MCP", &error))?;
    Ok(())
}

/// What the `security` of an operation can ask of the token.
async fn caller(client: &Client) -> Vec<&'static str> {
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
    /// Returns response text blocks: block 0 is API JSON or file text; optional
    /// block 1 carries notices (such as replay warnings) so block 0 stays valid
    /// JSON.
    async fn call(
        &self,
        tool: &str,
        mut arguments: Map<String, Value>,
    ) -> Result<Vec<String>, String> {
        if let Some(operation) = tools::direct(tool) {
            let answered = self
                .run(operation, arguments, &format!("tool:{tool}"))
                .await;
            return answered.map_err(|failure| failure.to_string());
        }
        if !matches!(tool, DESCRIBE | CALL) {
            return Err(format!(
                "No tool \"{tool}\". Call an operation that is not a tool with `{CALL}`: \
                 {{\"operation\": \"{tool}\", \"arguments\": {{}}}}."
            ));
        }
        let Some(Value::String(name)) = arguments.remove("operation") else {
            return Err("`operation` is missing.".to_owned());
        };
        let arguments = match arguments.remove("arguments") {
            Some(Value::Object(arguments)) => arguments,
            None | Some(Value::Null) => Map::new(),
            Some(_) => return Err("`arguments` is an object.".to_owned()),
        };
        // Handle models that route `topos_describe_operation` through `topos_call_operation`, where
        // no other name has the prefix.
        if tool == CALL && matches!(name.as_str(), DESCRIBE | "describe_operation") {
            return Box::pin(self.call(DESCRIBE, arguments)).await;
        }
        let Some(operation) = Operation::find(&name) else {
            let caller = caller(&self.client).await;
            let names = operation::names(|operation| operation.allows(&caller));
            return Err(format!("No operation \"{name}\". There are: {names}."));
        };
        if tool == DESCRIBE {
            return Ok(vec![operation.describe()]);
        }
        let command = format!("op:{}", operation.name);
        let answered = self.run(operation, arguments, &command).await;
        answered.map_err(|failure| {
            if failure.is(Exit::Usage) {
                format!("{failure}\n\n{}", operation.describe())
            } else {
                failure.to_string()
            }
        })
    }

    /// `command` is what the model called, for the server's telemetry.
    async fn run(
        &self,
        operation: &Operation,
        mut arguments: Map<String, Value>,
        command: &str,
    ) -> Result<Vec<String>, Failure> {
        if operation.lists_similar() {
            arguments.entry("similar").or_insert(true.into());
        }
        let answered = operation
            .run(&self.client.clone().command(command), arguments)
            .await;
        let answer = match answered.map_err(|failure| {
            let hint = match operation {
                _ if !failure.is(Exit::Error) || operation.reads() => return failure,
                operation if operation.writes_once() => {
                    "The write may be saved. Send the same arguments again: they do not write twice."
                }
                _ => "The write may be saved: read before you send it again.",
            };
            failure.with_hint(Some(hint.to_owned()))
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
        let tools = tools::list(&caller(&self.client).await);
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
