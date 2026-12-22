//! The MCP servers an editor hands over in `session/new` and `session/load`, read off the wire. They start, run and
//! stop in `draggy_agent_tools::mcp`, with the session. Nothing about them is saved.

use std::collections::HashSet;

use draggy_agent_tools::mcp::{Requested, unique};
use draggy_mcp::definition::ServerConfig;
use serde_json::{Map, Value};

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

/// Adds the servers a `--recipe` names after the editor's, renamed where a name is taken. A package runs through npx,
/// and each variable the recipe names takes its value from this process's environment, when it has one.
pub fn add_recipe(asked: &mut Asked, servers: &[(String, draggy_recipe::Server)]) {
    let mut taken: HashSet<String> = asked
        .servers
        .iter()
        .map(|server| server.id.clone())
        .collect();
    for (name, server) in servers {
        let env: Map<String, Value> = server
            .env
            .iter()
            .filter_map(|key| Some((key.clone(), Value::String(std::env::var(key).ok()?))))
            .collect();
        let (command, args) = match (&server.package, &server.command) {
            (Some(package), _) => {
                let mut args = vec!["-y".to_owned(), package.clone()];
                args.extend(server.args.iter().cloned());
                (Some("npx".to_owned()), Some(args))
            }
            (None, Some(command)) => (Some(command.clone()), Some(server.args.clone())),
            (None, None) => (None, None),
        };
        let id = unique(name, &taken, usize::MAX);
        taken.insert(id.clone());
        asked.servers.push(Requested {
            id,
            config: ServerConfig {
                name: Some(server.name.clone().unwrap_or_else(|| name.clone())),
                command,
                args,
                url: if server.command.is_none() && server.package.is_none() {
                    server.url.clone()
                } else {
                    None
                },
                env,
                ..ServerConfig::default()
            },
        });
    }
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn recipe_servers_follow_the_editor_s_and_carry_no_value_of_their_own() {
        let mut asked = parse(&json!([{"name": "files", "command": "mcp-files"}])).unwrap();
        let servers = vec![
            (
                "files".to_owned(),
                draggy_recipe::Server {
                    command: Some("other".into()),
                    ..Default::default()
                },
            ),
            (
                "gh".to_owned(),
                draggy_recipe::Server {
                    package: Some("@scope/server-gh".into()),
                    env: vec!["DRAGGY_RECIPE_TEST_UNSET".into()],
                    ..Default::default()
                },
            ),
        ];
        add_recipe(&mut asked, &servers);
        let ids: Vec<&str> = asked
            .servers
            .iter()
            .map(|server| server.id.as_str())
            .collect();
        assert_eq!(ids, ["files", "files_2", "gh"]);
        let gh = &asked.servers[2].config;
        assert_eq!(gh.command.as_deref(), Some("npx"));
        assert_eq!(
            gh.args.as_deref(),
            Some(&["-y".to_owned(), "@scope/server-gh".to_owned()][..])
        );
        assert!(gh.env.is_empty());
    }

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
}
