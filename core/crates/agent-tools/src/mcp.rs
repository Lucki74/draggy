//! MCP servers a host hands over for one session, such as the ones an editor names: started together, offered to the
//! model beside the built-in tools under names no other tool has, and stopped when the session ends.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::permissions::ToolAnnotations;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent::tool_channel::{FunctionDefinition, ToolDefinition};
use draggy_mcp::child_process::StdioLauncher;
use draggy_mcp::definition::ServerConfig;
use draggy_mcp::log::TracingLog;
use draggy_mcp::ports::{BoxFuture, MemoryVault, Ports, Provisioner, SystemClock};
use draggy_mcp::provision::InstallCommand;
use draggy_mcp::reqwest_net::ReqwestHttp;
use draggy_mcp::server::{CallOptions, Servers, ToolState};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;

use crate::registry::{ConcurrentGroup, TextLookup, ToolGroup, ToolOutcome};
use crate::spec::ToolSpec;
use crate::web::block_on;
use crate::workspace::CANCEL_POLL;

/// OpenAI and Gemini refuse a whole request when one tool name is over 64 characters or starts with a digit.
const MAX_TOOL_NAME: usize = 64;

type HostServers = Servers<ReqwestHttp, StdioLauncher>;

/// One server to start, under an id no other server of the session has.
#[derive(Debug)]
pub struct Requested {
    pub id: String,
    pub config: ServerConfig,
}

/// One server tool as the model calls it, and where it goes.
struct ServerTool {
    server: String,
    raw: String,
}

/// The servers of one session. Calls take a handle out of the lock, so one slow tool never holds the others up.
pub struct McpSession {
    runtime: Handle,
    servers: Mutex<HostServers>,
    specs: Vec<ToolSpec>,
    tools: Vec<ServerTool>,
}

impl McpSession {
    /// Starts each server in turn in `cwd` and names its tools apart from `builtin`. Stdio servers never inherit
    /// `scrub_keys`, whatever their own `env` sets on top. A server that will not start is a `notice`, and the session
    /// goes on with the rest. `None` when no server was asked for or none could be started.
    pub fn start(
        runtime: &Handle,
        cwd: &Path,
        servers: Vec<Requested>,
        builtin: &[String],
        scrub_keys: &[String],
        notice: &dyn Fn(&str),
    ) -> Option<Self> {
        if servers.is_empty() {
            return None;
        }
        let http = match ReqwestHttp::new_same_origin() {
            Ok(http) => http,
            Err(error) => {
                notice(&format!(
                    "the editor's MCP servers were not started: {error}"
                ));
                return None;
            }
        };
        let ports = Ports {
            vault: Arc::new(MemoryVault::default()),
            provisioner: Arc::new(NoPackages),
            clock: Arc::new(SystemClock),
        };
        // Host servers name their own program, so the package launcher's program is never used.
        let mut started = Servers::new(
            http,
            StdioLauncher::new(PathBuf::new()).without_env(scrub_keys.to_vec()),
            Arc::new(TracingLog),
            ports,
        );
        let folder = cwd.display().to_string();
        let mut ready = Vec::new();
        for Requested { id, mut config } in servers {
            if config.command.is_some() {
                config.cwd = Some(folder.clone());
            }
            let state = block_on(runtime, started.start_direct(&id, &config));
            if state.status == "ready" {
                ready.push(state);
            } else {
                let error = redact(state.error.as_deref().unwrap_or("no reason given"), &config);
                notice(&format!(
                    "the editor's MCP server {id} did not start: {error}"
                ));
            }
        }
        let mut session = Self {
            runtime: runtime.clone(),
            servers: Mutex::new(started),
            specs: Vec::new(),
            tools: Vec::new(),
        };
        let mut taken: HashSet<String> = builtin.iter().cloned().collect();
        for state in &ready {
            for tool in &state.tools {
                session.add(&state.id, tool, &mut taken);
            }
        }
        Some(session)
    }

    /// The names the model calls this session's tools by.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.specs.iter().map(ToolSpec::name)
    }

    /// One server tool as the model sees it. A tool without a name could never be called, so it is left out.
    fn add(&mut self, server: &str, tool: &ToolState, taken: &mut HashSet<String>) {
        let Some(raw) = tool.name.as_ref().and_then(Value::as_str) else {
            return;
        };
        let name = unique(&provider_name(&tool.qualified_name), taken, MAX_TOOL_NAME);
        taken.insert(name.clone());
        let description = if tool.description.is_empty() {
            format!("The {raw} tool from the {server} server.")
        } else {
            tool.description.clone()
        };
        self.specs.push(ToolSpec {
            definition: ToolDefinition {
                kind: "function".to_owned(),
                function: FunctionDefinition {
                    name,
                    description,
                    parameters: parameters(&tool.input_schema),
                },
            },
            annotations: to_annotations(tool.annotations.as_ref()),
        });
        self.tools.push(ServerTool {
            server: server.to_owned(),
            raw: raw.to_owned(),
        });
    }

    /// Calls `shown` until its server answers or the turn stops. The text reads as the app's MCP results read.
    fn call(&self, shown: &str, args: &Value, cancel: &CancelSignal) -> Result<String, String> {
        let Some(at) = self.names().position(|name| name == shown) else {
            return Err(format!("TOOL ERROR: There is no tool called \"{shown}\"."));
        };
        let ServerTool { server, raw } = &self.tools[at];
        let link = self
            .servers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .link(server);
        let Some(link) = link else {
            return Err(format!(
                "TOOL RESULT ({shown}): The {server} server is unavailable."
            ));
        };
        let args = if args.is_object() {
            args.clone()
        } else {
            json!({})
        };
        let stop = cancel.clone();
        let outcome = block_on(&self.runtime, async move {
            let options = CallOptions {
                cid: None,
                widgets: false,
            };
            tokio::select! {
                outcome = link.call_tool(raw, args, &options) => Some(outcome),
                () = async {
                    while !stop.is_aborted() {
                        tokio::time::sleep(CANCEL_POLL).await;
                    }
                } => None,
            }
        });
        match outcome {
            None => Err("Tool execution cancelled.".to_owned()),
            Some(outcome) if outcome.success => Ok(format!(
                "TOOL RESULT ({shown}):\n{}",
                outcome.text.unwrap_or_default()
            )),
            Some(outcome) => Err(format!(
                "TOOL RESULT ({shown}): Failed - {}",
                outcome.error.as_deref().unwrap_or("unknown error")
            )),
        }
    }
}

/// Every stdio child ends and every HTTP session says goodbye before the session is gone.
impl Drop for McpSession {
    fn drop(&mut self) {
        let servers = self
            .servers
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        block_on(&self.runtime, servers.stop_all());
    }
}

/// The tools of a session's servers for one turn.
pub struct McpGroup {
    session: Arc<McpSession>,
}

impl McpGroup {
    pub fn new(session: Arc<McpSession>) -> Self {
        Self { session }
    }
}

impl ToolGroup for McpGroup {
    fn group(&self) -> &'static str {
        "external"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.session.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.run_outcome(name, args, ctx, text).text
    }

    fn run_outcome(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.run_concurrent(name, args, ctx, text)
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        Some(self)
    }
}

impl ConcurrentGroup for McpGroup {
    fn is_concurrent(&self, _name: &str) -> bool {
        true
    }

    fn run_concurrent(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.session.call(name, args, ctx.cancel).into()
    }
}

/// `name`, or `name_2`, `name_3` and so on, the first one not `taken`. Only tool names, which are ASCII, are cut to `limit`.
pub fn unique(name: &str, taken: &HashSet<String>, limit: usize) -> String {
    let mut candidate = name.to_owned();
    let mut count = 1;
    while taken.contains(&candidate) {
        count += 1;
        let suffix = format!("_{count}");
        let keep = name.len().min(limit.saturating_sub(suffix.len()));
        candidate = format!("{}{suffix}", &name[..keep]);
    }
    candidate
}

/// `providerToolName` in app/src/tools/mcp.ts: a leading digit gets `_`, and a long name keeps its start and a hash.
fn provider_name(qualified: &str) -> String {
    let name = if qualified.starts_with(|first: char| first.is_ascii_digit()) {
        format!("_{qualified}")
    } else {
        qualified.to_owned()
    };
    if name.len() <= MAX_TOOL_NAME {
        return name;
    }
    format!("{}_{}", &name[..MAX_TOOL_NAME - 9], digest(qualified))
}

/// `digest` in app/src/agent/lintLoop.ts: FNV-1a over UTF-16 units, as eight hex digits, so both sides name a tool alike.
fn digest(text: &str) -> String {
    let hash = text.encode_utf16().fold(0x811c_9dc5_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:08x}")
}

/// `toAnnotations` in app/src/tools/mcp.ts: a server's hints as MCP defines them, so a tool that says nothing may
/// change and lose things. They stay claims: `server_hints` keeps a read-only hint from allowing a call.
pub fn to_annotations(hints: Option<&Value>) -> ToolAnnotations {
    let hint = |key: &str| hints.and_then(|hints| hints[key].as_bool());
    let read_only = hint("readOnlyHint") == Some(true);
    ToolAnnotations {
        read_only,
        destructive: !read_only && hint("destructiveHint") != Some(false),
        idempotent: hint("idempotentHint") == Some(true),
        open_world: hint("openWorldHint") != Some(false),
        server_hints: true,
        ..ToolAnnotations::default()
    }
}

/// The server's input schema, as an object schema with properties, which every provider takes.
fn parameters(schema: &Value) -> Value {
    let mut schema = match schema {
        Value::Object(schema) => schema.clone(),
        _ => Map::new(),
    };
    schema.insert("type".to_owned(), json!("object"));
    schema.entry("properties").or_insert_with(|| json!({}));
    Value::Object(schema)
}

/// Every env and header value of `config` blanked out of `text`, since a server's own error can repeat one.
fn redact(text: &str, config: &ServerConfig) -> String {
    let values = config
        .env
        .values()
        .filter_map(Value::as_str)
        .chain(config.headers.iter().map(|(_, value)| value.as_str()))
        .filter(|value| !value.is_empty());
    values.fold(text.to_owned(), |text, value| {
        text.replace(value, "[hidden]")
    })
}

/// Host servers run the program they name; no package is ever installed for them.
struct NoPackages;

impl Provisioner for NoPackages {
    fn ready(&self) -> bool {
        false
    }

    fn install_command(&self, _package: &str) -> Option<InstallCommand> {
        None
    }

    fn entry_point(&self, _package: &str) -> Option<String> {
        None
    }

    fn install(&self, _command: &InstallCommand) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(std::future::ready(Err(
            "draggy acp installs no packages.".to_owned()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_are_safe_for_every_provider_and_never_collide() {
        assert_eq!(provider_name("docs__search"), "docs__search");
        assert_eq!(provider_name("7up__pour"), "_7up__pour");
        let long = format!("server__{}", "t".repeat(80));
        let named = provider_name(&long);
        assert_eq!(named.len(), MAX_TOOL_NAME);
        assert_eq!(named, format!("{}_{}", &long[..55], digest(&long)));
        assert_ne!(named, provider_name(&format!("{long}x")));

        let mut taken: HashSet<String> = ["read_file".to_owned()].into();
        assert_eq!(unique("read_file", &taken, MAX_TOOL_NAME), "read_file_2");
        taken.insert(named.clone());
        let apart = unique(&named, &taken, MAX_TOOL_NAME);
        assert_eq!(apart.len(), MAX_TOOL_NAME);
        assert!(apart.ends_with("_2"), "{apart}");
    }

    #[test]
    fn the_hash_is_the_apps() {
        // `digest("abc")` in app/src/agent/lintLoop.ts.
        assert_eq!(digest("abc"), "1a47e90b");
    }

    #[test]
    fn hints_read_as_mcp_defines_them_and_stay_claims() {
        let silent = to_annotations(None);
        assert!(silent.destructive && silent.open_world && !silent.read_only);
        assert!(silent.server_hints);
        let reads = to_annotations(Some(
            &json!({"readOnlyHint": true, "destructiveHint": true}),
        ));
        assert!(reads.read_only && !reads.destructive && reads.server_hints);
        let gentle = to_annotations(Some(
            &json!({"destructiveHint": false, "idempotentHint": true, "openWorldHint": false}),
        ));
        assert!(!gentle.destructive && gentle.idempotent && !gentle.open_world);
        assert!(!gentle.executes && !gentle.sandboxed);
    }

    #[test]
    fn a_failure_never_repeats_a_secret() {
        let config = ServerConfig {
            env: [("TOKEN".to_owned(), json!("env-secret"))]
                .into_iter()
                .collect(),
            headers: vec![("X-Auth".to_owned(), "header-secret".to_owned())],
            ..ServerConfig::default()
        };
        assert_eq!(
            redact("bad env-secret and header-secret", &config),
            "bad [hidden] and [hidden]"
        );
    }

    #[test]
    fn a_schema_is_always_an_object_with_properties() {
        assert_eq!(
            parameters(&json!({"type": "object", "required": ["q"]})),
            json!({"type": "object", "required": ["q"], "properties": {}})
        );
        assert_eq!(
            parameters(&Value::Null),
            json!({"type": "object", "properties": {}})
        );
    }
}
