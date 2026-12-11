//! The MCP servers an editor hands over in `session/new` and `session/load`: started with the session, offered to the
//! model beside the built-in tools, and stopped when the session ends. Nothing about them is saved.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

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

use crate::host::STOP_POLL;
use crate::session::Notices;
use crate::tools::{Tool, Workspace};

/// OpenAI and Gemini refuse a whole request when one tool name is over 64 characters or starts with a digit.
const MAX_TOOL_NAME: usize = 64;

type EditorServers = Servers<ReqwestHttp, StdioLauncher>;

/// One server from `mcpServers`, under a name no other server of the session has.
#[derive(Debug)]
pub struct Requested {
    pub id: String,
    pub config: ServerConfig,
}

/// What `mcpServers` asked for: the servers to start, and why each of the others was left out.
#[derive(Debug, Default)]
pub struct Asked {
    pub servers: Vec<Requested>,
    pub skipped: Vec<String>,
}

/// Reads `mcpServers`. Missing or null is none; anything but a list is the editor's mistake.
pub fn parse(value: &Value) -> Result<Asked, String> {
    let entries = match value {
        Value::Null => return Ok(Asked::default()),
        Value::Array(entries) => entries,
        _ => return Err("mcpServers must be a list.".to_owned()),
    };
    let mut asked = Asked::default();
    let mut taken = HashSet::new();
    for entry in entries {
        match server(entry) {
            Ok((name, config)) => {
                let id = unique(&name, &taken, usize::MAX);
                taken.insert(id.clone());
                asked.servers.push(Requested { id, config });
            }
            Err(reason) => asked.skipped.push(reason),
        }
    }
    Ok(asked)
}

/// One entry as a config, or the notice that says why it is left out. No value from `env` or `headers` is ever in it.
fn server(entry: &Value) -> Result<(String, ServerConfig), String> {
    let name = entry["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or("an MCP server from the editor has no name, so it was left out.")?;
    match entry["type"].as_str() {
        None | Some("stdio") => {
            let command = entry["command"]
                .as_str()
                .filter(|command| !command.trim().is_empty())
                .ok_or_else(|| {
                    format!("the editor's MCP server {name} names no command, so it was left out.")
                })?;
            let args = entry["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|arg| arg.as_str().map(str::to_owned))
                .collect();
            let env: Map<String, Value> = pairs(&entry["env"])
                .into_iter()
                .map(|(key, value)| (key, Value::String(value)))
                .collect();
            Ok((
                name.to_owned(),
                ServerConfig {
                    name: Some(name.to_owned()),
                    command: Some(command.to_owned()),
                    args: Some(args),
                    env,
                    ..ServerConfig::default()
                },
            ))
        }
        Some("http") => {
            let url = entry["url"]
                .as_str()
                .and_then(|url| url::Url::parse(url).ok())
                .filter(|url| matches!(url.scheme(), "http" | "https"))
                .ok_or_else(|| {
                    format!("the editor's MCP server {name} has no http or https URL, so it was left out.")
                })?;
            Ok((
                name.to_owned(),
                ServerConfig {
                    name: Some(name.to_owned()),
                    url: Some(url.to_string()),
                    headers: pairs(&entry["headers"]),
                    ..ServerConfig::default()
                },
            ))
        }
        Some("sse") => Err(format!(
            "the editor's MCP server {name} uses SSE, which draggy acp does not support, so it was left out. Give its streamable HTTP address instead."
        )),
        Some(_) => Err(format!(
            "the editor's MCP server {name} uses a transport draggy acp does not know, so it was left out."
        )),
    }
}

/// `[{name, value}]`, as ACP sends variables and headers. Entries without both strings are dropped.
fn pairs(value: &Value) -> Vec<(String, String)> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|pair| {
            Some((
                pair["name"].as_str()?.to_owned(),
                pair["value"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// `name`, or `name_2`, `name_3` and so on, the first one not `taken`. Only tool names, which are ASCII, are cut to `limit`.
fn unique(name: &str, taken: &HashSet<String>, limit: usize) -> String {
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

/// The servers of one session. Calls take a handle out of the lock, so one slow tool never holds the others up.
pub struct McpSession {
    runtime: Handle,
    servers: Mutex<EditorServers>,
}

impl McpSession {
    /// Starts each server in turn and returns its tools, named apart from `builtin`. A server that will not start is a
    /// notice, and the session goes on with the rest.
    pub fn start(
        runtime: &Handle,
        cwd: &Path,
        asked: Asked,
        builtin: &[Tool],
        keys: &[String],
        notices: &Notices,
    ) -> Vec<Tool> {
        for reason in &asked.skipped {
            notices.line(reason);
        }
        if asked.servers.is_empty() {
            return Vec::new();
        }
        let http = match ReqwestHttp::new_same_origin() {
            Ok(http) => http,
            Err(error) => {
                notices.line(&format!(
                    "the editor's MCP servers were not started: {error}"
                ));
                return Vec::new();
            }
        };
        let ports = Ports {
            vault: Arc::new(MemoryVault::default()),
            provisioner: Arc::new(NoPackages),
            clock: Arc::new(SystemClock),
        };
        // Editor servers name their own program, so the package launcher's program is never used.
        let mut servers = Servers::new(
            http,
            StdioLauncher::new(PathBuf::new()).without_env(keys.to_vec()),
            Arc::new(TracingLog),
            ports,
        );
        let folder = cwd.display().to_string();
        let mut ready = Vec::new();
        for Requested { id, mut config } in asked.servers {
            if config.command.is_some() {
                config.cwd = Some(folder.clone());
            }
            let state = runtime.block_on(servers.start_direct(&id, &config));
            if state.status == "ready" {
                ready.push(state);
            } else {
                let error = redact(state.error.as_deref().unwrap_or("no reason given"), &config);
                notices.line(&format!(
                    "the editor's MCP server {id} did not start: {error}"
                ));
            }
        }
        let session = Arc::new(Self {
            runtime: runtime.clone(),
            servers: Mutex::new(servers),
        });
        let mut taken: HashSet<String> =
            builtin.iter().map(|tool| tool.name().to_owned()).collect();
        ready
            .iter()
            .flat_map(|state| state.tools.iter().map(move |tool| (&state.id, tool)))
            .filter_map(|(server, tool)| session.tool(server, tool, &mut taken))
            .collect()
    }

    /// One server tool as the model sees it. A tool without a name could never be called, so it is left out.
    fn tool(
        self: &Arc<Self>,
        server: &str,
        tool: &ToolState,
        taken: &mut HashSet<String>,
    ) -> Option<Tool> {
        let raw = tool.name.as_ref()?.as_str()?.to_owned();
        let name = unique(&provider_name(&tool.qualified_name), taken, MAX_TOOL_NAME);
        taken.insert(name.clone());
        let description = if tool.description.is_empty() {
            format!("The {raw} tool from the {server} server.")
        } else {
            tool.description.clone()
        };
        let definition = ToolDefinition {
            kind: "function".to_owned(),
            function: FunctionDefinition {
                name: name.clone(),
                description,
                parameters: parameters(&tool.input_schema),
            },
        };
        let session = Arc::clone(self);
        let server = server.to_owned();
        Some(Tool::new(
            definition,
            to_annotations(tool.annotations.as_ref()),
            Arc::new(move |_: &Workspace, args: &Value, cancel: &CancelSignal| {
                session.call(&server, &raw, &name, args, cancel)
            }),
        ))
    }

    /// Calls `tool` on `server` until it answers or the turn stops. The text reads as the app's MCP results read.
    fn call(
        &self,
        server: &str,
        tool: &str,
        shown: &str,
        args: &Value,
        cancel: &CancelSignal,
    ) -> Result<String, String> {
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
        let outcome = self.runtime.block_on(async move {
            let options = CallOptions {
                cid: None,
                widgets: false,
            };
            tokio::select! {
                outcome = link.call_tool(tool, args, &options) => Some(outcome),
                () = async {
                    while !stop.is_aborted() {
                        tokio::time::sleep(STOP_POLL).await;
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
        self.runtime.block_on(servers.stop_all());
    }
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

/// Editor servers run the program they name; no package is ever installed for them.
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
    fn stdio_and_http_servers_are_read_and_the_rest_left_out_with_a_reason() {
        let asked = parse(&json!([
            {"name": "files", "command": "mcp-files", "args": ["--root", "."], "env": [{"name": "TOKEN", "value": "t-1"}]},
            {"type": "stdio", "name": "files", "command": "other"},
            {"type": "http", "name": "docs", "url": "https://docs.example/mcp", "headers": [{"name": "X-Auth", "value": "h-1"}]},
            {"type": "http", "name": "local", "url": "file:///etc/passwd", "headers": []},
            {"type": "sse", "name": "old", "url": "https://old.example/sse", "headers": []},
            {"type": "stdio", "name": "empty", "command": " "},
            {"command": "nameless"},
        ]))
        .expect("a list");

        let ids: Vec<&str> = asked
            .servers
            .iter()
            .map(|server| server.id.as_str())
            .collect();
        assert_eq!(ids, ["files", "files_2", "docs"]);
        let files = &asked.servers[0].config;
        assert_eq!(files.command.as_deref(), Some("mcp-files"));
        assert_eq!(files.args, Some(vec!["--root".to_owned(), ".".to_owned()]));
        assert_eq!(files.env["TOKEN"], "t-1");
        let docs = &asked.servers[2].config;
        assert_eq!(docs.url.as_deref(), Some("https://docs.example/mcp"));
        assert_eq!(docs.headers, [("X-Auth".to_owned(), "h-1".to_owned())]);
        assert_eq!(asked.skipped.len(), 4, "{:?}", asked.skipped);
        assert!(asked.skipped[0].contains("local") && asked.skipped[0].contains("http or https"));
        assert!(asked.skipped[1].contains("old") && asked.skipped[1].contains("SSE"));
        assert!(asked.skipped[2].contains("empty"));
        assert!(asked.skipped[3].contains("no name"));
    }

    #[test]
    fn no_servers_is_fine_and_anything_but_a_list_is_refused() {
        assert!(parse(&Value::Null).expect("none").servers.is_empty());
        assert!(parse(&json!([])).expect("none").servers.is_empty());
        assert!(parse(&json!({"name": "files"})).is_err());
        assert!(parse(&json!("files")).is_err());
    }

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
