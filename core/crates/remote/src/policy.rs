//! The phone's command and event boundaries. The desktop remains the only writer of chats and agents.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Deny,
}

/// Commands a paired phone may call. Everything not named here is denied.
pub fn command_access(channel: &str) -> Access {
    match channel {
        "fs:list" | "fs:read" | "fs:search" | "git:status" | "git:diff" | "git:log"
        | "git:show" | "git:branches" | "shell:list" | "gguf:status" | "gguf:models"
        | "mcp:remote" | "skills:list" | "skills:read" | "workspace:list" => Access::Read,
        "shell:write" | "shell:resize" | "shell:close" | "fs:write" | "fs:edit" | "fs:move"
        | "fs:delete" | "git:stage" | "git:unstage" | "git:commit" | "git:checkout"
        | "shell:open" | "gguf:start" | "gguf:stop" | "gguf:delete" | "mcp:start" | "mcp:stop" => {
            Access::Write
        }
        _ => Access::Deny,
    }
}

/// Events a phone may subscribe to. Terminal events additionally require ownership of the session.
pub fn event_allowed(channel: &str) -> bool {
    matches!(
        channel,
        "shell:data" | "shell:exit" | "gguf:progress" | "gguf:stage"
    )
}

/// Validates the complete argument shape, not just the command name. In particular, phone calls cannot
/// supply chat writer ids, provider configuration, alternate destinations, or terminal option objects.
pub fn arguments_allowed(channel: &str, args: &[Value]) -> bool {
    if command_access(channel) == Access::Deny {
        return false;
    }
    if matches!(
        channel,
        "workspace:list"
            | "gguf:status"
            | "gguf:models"
            | "gguf:stop"
            | "shell:list"
            | "mcp:remote"
    ) {
        return args.is_empty();
    }
    if matches!(
        channel,
        "fs:list"
            | "fs:read"
            | "fs:search"
            | "fs:write"
            | "fs:edit"
            | "fs:move"
            | "fs:delete"
            | "git:status"
            | "git:diff"
            | "git:log"
            | "git:show"
            | "git:branches"
            | "git:stage"
            | "git:unstage"
            | "git:commit"
            | "git:checkout"
            | "shell:open"
            | "skills:list"
            | "skills:read"
    ) {
        return args.first().and_then(Value::as_str).is_some_and(safe_id)
            && match channel {
                "fs:list" => {
                    args.len() <= 2
                        && args.get(1).is_none_or(|path| {
                            path.as_str()
                                .is_some_and(|path| path.is_empty() || safe_relative_path(path))
                        })
                }
                "fs:read" => {
                    args.len() == 2
                        && args
                            .get(1)
                            .and_then(Value::as_str)
                            .is_some_and(safe_relative_path)
                }
                "fs:search" => args.len() == 2 && search_args(args.get(1)),
                "fs:write" => {
                    args.len() == 3
                        && args
                            .get(1)
                            .and_then(Value::as_str)
                            .is_some_and(safe_relative_path)
                        && args
                            .get(2)
                            .and_then(Value::as_str)
                            .is_some_and(|text| text.len() <= 16 * 1024 * 1024)
                }
                "fs:edit" => {
                    args.len() == 4
                        && args
                            .get(1)
                            .and_then(Value::as_str)
                            .is_some_and(safe_relative_path)
                        && args
                            .get(2)
                            .and_then(Value::as_str)
                            .is_some_and(|text| text.len() <= 16 * 1024 * 1024)
                        && args
                            .get(3)
                            .and_then(Value::as_str)
                            .is_some_and(|text| text.len() <= 16 * 1024 * 1024)
                }
                "fs:move" => {
                    args.len() == 3
                        && args
                            .get(1)
                            .and_then(Value::as_str)
                            .is_some_and(safe_relative_path)
                        && args
                            .get(2)
                            .and_then(Value::as_str)
                            .is_some_and(safe_relative_path)
                }
                "fs:delete" => {
                    args.len() == 2
                        && args
                            .get(1)
                            .and_then(Value::as_str)
                            .is_some_and(safe_relative_path)
                }
                "git:status" | "git:branches" => args.len() == 1,
                "git:log" => {
                    args.len() <= 3
                        && args.get(1).is_none_or(|value| {
                            value
                                .as_f64()
                                .is_some_and(|n| n.is_finite() && (0.0..=200.0).contains(&n))
                        })
                        && args.get(2).is_none_or(Value::is_boolean)
                }
                "git:diff" => {
                    args.len() <= 5
                        && args.get(1).is_none_or(git_target)
                        && args.get(2).is_none_or(Value::is_boolean)
                        && args.get(3).is_none_or(Value::is_boolean)
                        && args.get(4).is_none_or(Value::is_boolean)
                }
                "git:show" => {
                    args.len() <= 3
                        && args.get(1).and_then(Value::as_str).is_some_and(|hash| {
                            (4..=64).contains(&hash.len())
                                && hash.chars().all(|c| c.is_ascii_hexdigit())
                        })
                        && args.get(2).is_none_or(Value::is_boolean)
                }
                "git:stage" | "git:unstage" => {
                    args.len() == 2 && args.get(1).is_some_and(git_target)
                }
                "git:commit" => {
                    args.len() == 2
                        && args
                            .get(1)
                            .and_then(Value::as_str)
                            .is_some_and(|message| !message.is_empty() && message.len() <= 16_000)
                }
                "git:checkout" => {
                    args.len() == 2
                        && args.get(1).and_then(Value::as_str).is_some_and(|branch| {
                            !branch.is_empty()
                                && !branch.starts_with('-')
                                && branch.len() <= 256
                                && !branch.contains(['\0', ' ', '\t', '\n', '\r'])
                        })
                }
                "shell:open" => args.len() == 2 && terminal_options(args.get(1)),
                "skills:list" => args.len() == 1,
                "skills:read" => {
                    args.len() == 2 && args.get(1).and_then(Value::as_str).is_some_and(safe_id)
                }
                _ => false,
            };
    }
    match channel {
        "gguf:start" => model_start_args(args),
        "gguf:delete" => args.len() == 1 && args[0].as_str().is_some_and(safe_filename),
        "shell:write" => {
            args.len() == 2
                && args[0].as_str().is_some_and(safe_terminal_id)
                && args[1]
                    .as_str()
                    .is_some_and(|text| !text.is_empty() && text.len() <= 65_536)
        }
        "shell:resize" => {
            args.len() == 3
                && args[0].as_str().is_some_and(safe_terminal_id)
                && args[1].as_f64().is_some_and(|n| {
                    n.is_finite() && n.fract() == 0.0 && (2.0..=500.0).contains(&n)
                })
                && args[2].as_f64().is_some_and(|n| {
                    n.is_finite() && n.fract() == 0.0 && (1.0..=200.0).contains(&n)
                })
        }
        "shell:close" => args.len() == 1 && args[0].as_str().is_some_and(safe_terminal_id),
        "mcp:start" | "mcp:stop" => args.len() == 1 && args[0].as_str().is_some_and(safe_id),
        _ => false,
    }
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
        && !id.starts_with("chat:")
}

fn safe_terminal_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':'))
}

fn safe_relative_path(value: &str) -> bool {
    if value.is_empty()
        || value.len() > 4096
        || value.contains(['\0', ':'])
        || value.starts_with(['/', '\\'])
        || value.ends_with(['/', '\\'])
    {
        return false;
    }
    value
        .split(['/', '\\'])
        .all(|part| !part.is_empty() && part != "." && part != ".." && !sensitive_name(part))
}

fn sensitive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || matches!(
            lower.as_str(),
            ".ssh"
                | ".aws"
                | ".kube"
                | ".gnupg"
                | ".netrc"
                | ".npmrc"
                | ".pypirc"
                | "credentials"
                | "id_rsa"
                | "id_ed25519"
        )
        || [".pem", ".key", ".p12", ".pfx", ".keystore"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

fn search_args(value: Option<&Value>) -> bool {
    let Some(query) = value.and_then(Value::as_object) else {
        return false;
    };
    query.len() <= 3
        && query
            .keys()
            .all(|key| matches!(key.as_str(), "name" | "text" | "limit"))
        && query
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .len()
            <= 256
        && query
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .len()
            <= 4096
        && query
            .get("limit")
            .and_then(Value::as_f64)
            .is_none_or(|n| n.is_finite() && (0.0..=1000.0).contains(&n))
}

fn git_target(value: &Value) -> bool {
    match value {
        Value::String(path) => path == "." || safe_relative_path(path),
        Value::Array(items) => {
            !items.is_empty()
                && items.len() <= 100
                && items.iter().all(|item| {
                    item.as_str()
                        .is_some_and(|path| path == "." || safe_relative_path(path))
                })
        }
        _ => false,
    }
}

fn terminal_options(value: Option<&Value>) -> bool {
    let Some(options) = value.and_then(Value::as_object) else {
        return false;
    };
    options
        .keys()
        .all(|key| matches!(key.as_str(), "cols" | "rows"))
        && options
            .get("cols")
            .and_then(Value::as_f64)
            .is_none_or(|n| n.is_finite() && n.fract() == 0.0 && (2.0..=500.0).contains(&n))
        && options
            .get("rows")
            .and_then(Value::as_f64)
            .is_none_or(|n| n.is_finite() && n.fract() == 0.0 && (1.0..=200.0).contains(&n))
}

fn model_start_args(args: &[Value]) -> bool {
    if args.len() != 1 {
        return false;
    }
    let model = if let Some(object) = args[0].as_object() {
        (object.len() == 1)
            .then(|| object.get("modelPath").and_then(Value::as_str))
            .flatten()
    } else {
        args[0].as_str()
    };
    model.is_some_and(safe_relative_path)
}

fn safe_filename(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && !value.contains(['/', '\\', '\0'])
        && value != "."
        && value != ".."
        && !sensitive_name(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_settings_and_credential_commands_are_denied() {
        for channel in [
            "commands:run",
            "db:set",
            "db:get",
            "remote:configure",
            "chats:saveChat",
            "mcp:config",
            "mcp:save",
            "providers:list",
            "providers:set-key",
            "providers:update",
            "mcp:call",
            "skills:save",
            "workspaces:list",
            "largemodel:download",
            "gguf:download",
            "agent:run",
        ] {
            assert_eq!(command_access(channel), Access::Deny, "{channel}");
            assert!(!arguments_allowed(channel, &[]), "{channel}");
        }
    }

    #[test]
    fn only_known_events_are_subscribable() {
        assert!(event_allowed("shell:data"));
        assert!(event_allowed("shell:exit"));
        assert!(event_allowed("gguf:progress"));
        assert!(!event_allowed("largemodel-progress"));
        assert!(!event_allowed("chats:state"));
        assert!(!event_allowed("agent:event"));
        assert!(!event_allowed("file-changed"));
    }

    #[test]
    fn file_and_git_arguments_match_the_handlers() {
        assert!(arguments_allowed(
            "fs:write",
            &[json!("w"), json!("a.txt"), json!("text")]
        ));
        assert!(!arguments_allowed(
            "fs:write",
            &[json!("chat:w"), json!("a.txt"), json!("text")]
        ));
        assert!(!arguments_allowed(
            "fs:write",
            &[json!("w"), json!("a.txt"), json!("text"), json!("chat:w")]
        ));
        assert!(!arguments_allowed("fs:read", &[json!("w"), json!(".env")]));
        assert!(!arguments_allowed(
            "fs:read",
            &[json!("w"), json!("../a.txt")]
        ));
        assert!(!arguments_allowed(
            "fs:read",
            &[json!("w"), json!("C:/a.txt")]
        ));
        assert!(arguments_allowed(
            "fs:read",
            &[json!("w"), json!("src/a.txt")]
        ));
        assert!(arguments_allowed(
            "git:diff",
            &[
                json!("w"),
                json!("."),
                json!(false),
                json!(true),
                json!(false)
            ]
        ));
        assert!(!arguments_allowed(
            "git:diff",
            &[json!("w"), json!(".env"), json!(false)]
        ));
        assert!(arguments_allowed(
            "git:commit",
            &[json!("w"), json!("message")]
        ));
        assert!(!arguments_allowed(
            "git:commit",
            &[json!("w"), json!(""), json!("extra")]
        ));
    }

    #[test]
    fn terminal_and_model_arguments_are_bounded() {
        assert!(arguments_allowed(
            "shell:write",
            &[json!("pty-abc"), json!("pwd\n")]
        ));
        assert!(!arguments_allowed(
            "shell:write",
            &[json!("pty-abc"), json!("")]
        ));
        assert!(!arguments_allowed(
            "shell:open",
            &[json!("w"), json!({"defaultShell": "/tmp/sh"})]
        ));
        assert!(arguments_allowed(
            "shell:open",
            &[json!("w"), json!({"cols": 80, "rows": 24})]
        ));
        assert!(arguments_allowed(
            "gguf:start",
            &[json!({"modelPath": "models/model.gguf"})]
        ));
        assert!(!arguments_allowed(
            "gguf:start",
            &[json!({"modelPath": "../model.gguf"})]
        ));
        assert!(!arguments_allowed(
            "gguf:start",
            &[json!({"modelPath": "model.gguf", "extraArgs": ["--bad"]})]
        ));
        assert!(arguments_allowed("gguf:delete", &[json!("model.gguf")]));
        assert!(!arguments_allowed("gguf:delete", &[json!("../model.gguf")]));
    }
}
