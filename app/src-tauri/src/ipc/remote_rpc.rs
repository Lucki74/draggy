//! Phone-safe projections for RPC answers. The desktop handlers keep their existing shapes; this module
//! removes local paths, settings, credentials and other fields a paired phone does not need.

use serde_json::{Map, Value, json};
use std::path::{Component, Path};
use tauri::AppHandle;

const GENERIC_ERROR: &str = "requestFailed";

pub async fn project(
    app: &AppHandle,
    channel: &str,
    args: &[Value],
    value: Value,
) -> Result<Value, String> {
    if value.get("success") == Some(&Value::Bool(false)) {
        return Ok(json!({ "success": false, "error": GENERIC_ERROR }));
    }
    let root = if needs_root(channel) {
        let workspace = args.first().and_then(Value::as_str).unwrap_or_default();
        Some(
            super::storage::workspace_root(app, workspace)
                .await
                .ok_or_else(|| "The project folder is unavailable.".to_owned())?,
        )
    } else {
        None
    };
    project_value(channel, value, root.as_deref()).map_err(|_| GENERIC_ERROR.to_owned())
}

fn needs_root(channel: &str) -> bool {
    channel.starts_with("fs:") || channel.starts_with("git:") || channel == "shell:open"
}

fn as_object(value: &Value) -> Result<&Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| "Expected an object".to_owned())
}

fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Missing {key}"))
}

fn text<'a>(value: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing {key}"))
}

fn pick(value: &Map<String, Value>, keys: &[&str]) -> Value {
    let mut out = Map::new();
    for key in keys {
        if let Some(value) = value.get(*key) {
            out.insert((*key).to_owned(), value.clone());
        }
    }
    Value::Object(out)
}

fn relative(root: Option<&Path>, raw: &str) -> Result<String, String> {
    let root = root.ok_or_else(|| "No project root".to_owned())?;
    let path = Path::new(raw);
    if path.is_absolute() {
        let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        for candidate in [root.to_path_buf(), canonical] {
            if let Ok(relative) = path.strip_prefix(&candidate) {
                return Ok(display_relative(relative));
            }
            let candidate_text = candidate.to_string_lossy();
            if let Some(plain) = candidate_text.strip_prefix(r"\\?\")
                && let Ok(relative) = path.strip_prefix(Path::new(plain))
            {
                return Ok(display_relative(relative));
            }
        }
        return Err("Path is outside the project".to_owned());
    }
    if raw.contains(['\0', ':'])
        || Path::new(raw)
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("Unsafe relative path".to_owned());
    }
    Ok(raw.replace('\\', "/"))
}

fn display_relative(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        path.to_string_lossy().replace('\\', "/")
    }
}

fn project_value(channel: &str, value: Value, root: Option<&Path>) -> Result<Value, String> {
    match channel {
        "workspace:list" => project_workspaces(&value),
        "gguf:status" => Ok(pick(
            as_object(&value)?,
            &[
                "success",
                "running",
                "hasBinary",
                "ready",
                "runnerType",
                "contextSize",
                "engineBuild",
            ],
        )),
        "gguf:models" => project_models(&value),
        "gguf:start" => Ok(pick(
            as_object(&value)?,
            &[
                "success",
                "port",
                "contextSize",
                "alreadyRunning",
                "projectorRefused",
            ],
        )),
        "gguf:stop" | "gguf:delete" => Ok(pick(as_object(&value)?, &["success"])),
        "gguf:download" => Ok(pick(
            as_object(&value)?,
            &["success", "filename", "cancelled"],
        )),
        "fs:list" => project_fs_list(&value, root),
        "fs:read" => project_fs_read(&value, root),
        "fs:write" | "fs:edit" | "fs:move" | "fs:delete" => project_fs_write(value, root),
        "fs:search" => project_fs_search(&value, root),
        "git:status" => project_git_status(&value, root),
        "git:diff" | "git:show" => Ok(pick(
            as_object(&value)?,
            &["success", "diff", "truncated", "files", "skipped", "staged"],
        )),
        // The desktop response uses `files` as a count, not a list of paths.
        "git:log" => project_git_log(&value),
        "git:branches" => project_git_branches(&value),
        "git:stage" | "git:unstage" | "git:commit" | "git:checkout" => Ok(pick(
            as_object(&value)?,
            &["success", "files", "hash", "branch"],
        )),
        "shell:list" => Ok(pick(as_object(&value)?, &["success", "shells"])),
        "shell:open" => Ok(pick(
            as_object(&value)?,
            &["success", "id", "shell", "notice"],
        )),
        "shell:write" | "shell:resize" | "shell:close" => {
            Ok(pick(as_object(&value)?, &["success"]))
        }
        "mcp:remote" => project_mcp_remote(&value),
        "mcp:start" | "mcp:stop" => Ok(pick(as_object(&value)?, &["success"])),
        "skills:list" => project_skills_list(&value),
        "skills:read" => project_skill_read(&value),
        _ => Err("Command is not available on a phone".to_owned()),
    }
}

fn project_workspaces(value: &Value) -> Result<Value, String> {
    let object = as_object(value)?;
    let workspaces = array(value, "workspaces")?
        .iter()
        .map(|workspace| Ok(pick(as_object(workspace)?, &["id", "name"])))
        .collect::<Result<Vec<_>, String>>()?;
    let mut out = pick(object, &["success"]);
    out["workspaces"] = json!(workspaces);
    Ok(out)
}

fn project_models(value: &Value) -> Result<Value, String> {
    let models = value
        .as_array()
        .ok_or_else(|| "Expected a model list".to_owned())?
        .iter()
        .map(|model| {
            Ok(pick(
                as_object(model)?,
                &["name", "filename", "size", "architecture"],
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(json!(models))
}

fn project_fs_list(value: &Value, root: Option<&Path>) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success", "truncated"]);
    out["path"] = json!(relative(root, text(object, "path")?)?);
    let entries = array(value, "entries")?
        .iter()
        .map(|entry| {
            let entry = as_object(entry)?;
            let mut item = pick(entry, &["name", "isDirectory", "size", "modified"]);
            item["path"] = json!(relative(root, text(entry, "path")?)?);
            Ok(item)
        })
        .collect::<Result<Vec<_>, String>>()?;
    out["entries"] = json!(entries);
    Ok(out)
}

fn project_fs_read(value: &Value, root: Option<&Path>) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success", "bytes", "isImage", "isMedia", "mime"]);
    out["path"] = json!(relative(root, text(object, "path")?)?);
    if object.get("isImage") == Some(&Value::Bool(true))
        || object.get("isMedia") == Some(&Value::Bool(true))
    {
        out["binary"] = json!(true);
    } else if let Some(text) = object.get("text") {
        out["text"] = text.clone();
    }
    Ok(out)
}

fn project_fs_write(value: Value, root: Option<&Path>) -> Result<Value, String> {
    let object = as_object(&value)?;
    let mut out = pick(
        object,
        &["success", "checkpointId", "created", "bytes", "replaced"],
    );
    out["path"] = json!(relative(root, text(object, "path")?)?);
    if let Some(from) = object.get("from").and_then(Value::as_str) {
        out["from"] = json!(relative(root, from)?);
    }
    Ok(out)
}

fn project_fs_search(value: &Value, root: Option<&Path>) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success", "truncated"]);
    let hits = array(value, "hits")?
        .iter()
        .map(|hit| {
            let hit = as_object(hit)?;
            let mut item = pick(hit, &["name", "line", "text"]);
            item["path"] = json!(relative(root, text(hit, "path")?)?);
            Ok(item)
        })
        .collect::<Result<Vec<_>, String>>()?;
    out["hits"] = json!(hits);
    Ok(out)
}

fn project_git_status(value: &Value, root: Option<&Path>) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(
        object,
        &[
            "success",
            "available",
            "isRepo",
            "branch",
            "detached",
            "upstream",
            "ahead",
            "behind",
            "truncated",
        ],
    );
    if let Some(files) = object.get("files").and_then(Value::as_array) {
        let files = files
            .iter()
            .map(|file| {
                let file = as_object(file)?;
                let mut item = pick(file, &["staged", "unstaged", "kind"]);
                item["path"] = json!(relative(root, text(file, "path")?)?);
                if let Some(from) = file.get("from").and_then(Value::as_str) {
                    item["from"] = json!(relative(root, from)?);
                }
                Ok(item)
            })
            .collect::<Result<Vec<_>, String>>()?;
        out["files"] = json!(files);
    }
    Ok(out)
}

fn project_git_log(value: &Value) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success"]);
    let commits = array(value, "commits")?
        .iter()
        .map(|commit| {
            Ok(pick(
                as_object(commit)?,
                &["short", "author", "date", "subject"],
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    out["commits"] = json!(commits);
    Ok(out)
}

fn project_git_branches(value: &Value) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success"]);
    let branches = array(value, "branches")?
        .iter()
        .map(|branch| Ok(pick(as_object(branch)?, &["name", "current", "upstream"])))
        .collect::<Result<Vec<_>, String>>()?;
    out["branches"] = json!(branches);
    Ok(out)
}

fn project_mcp_remote(value: &Value) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success"]);
    let servers = array(value, "servers")?
        .iter()
        .map(|server| {
            Ok(pick(
                as_object(server)?,
                &["id", "name", "enabled", "configured", "status", "tools"],
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    out["servers"] = json!(servers);
    Ok(out)
}

fn project_skills_list(value: &Value) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success"]);
    let skills = array(value, "skills")?
        .iter()
        .map(|skill| Ok(pick(as_object(skill)?, &["id", "name", "enabled"])))
        .collect::<Result<Vec<_>, String>>()?;
    out["skills"] = json!(skills);
    Ok(out)
}

fn project_skill_read(value: &Value) -> Result<Value, String> {
    let object = as_object(value)?;
    let mut out = pick(object, &["success"]);
    if let Some(skill) = object.get("skill") {
        let skill = as_object(skill)?;
        let mut body = pick(skill, &["name", "body", "files"]);
        if let Some(file) = object.get("file") {
            let file = as_object(file)?;
            body["file"] = pick(file, &["name", "content"]);
        }
        out["skill"] = body;
        if let Some(file) = object.get("file") {
            out["file"] = pick(as_object(file)?, &["name", "content"]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn workspace_projection_omits_settings_and_root_paths() {
        let value = json!({
            "success": true,
            "workspaces": [{
                "id": "p1",
                "name": "Project",
                "rootPath": "C:/private/project",
                "permissionMode": "auto",
                "settings": {"apiKey": "secret"},
                "grants": [{"tool": "run_command"}]
            }]
        });
        let out = project_value("workspace:list", value, None).unwrap();
        assert_eq!(out["workspaces"][0], json!({"id": "p1", "name": "Project"}));
    }

    #[test]
    fn file_projection_uses_workspace_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.txt"), "a").unwrap();
        let value = json!({
            "success": true,
            "path": root.join("src").to_string_lossy(),
            "entries": [{
                "name": "a.txt",
                "path": root.join("src/a.txt").to_string_lossy(),
                "isDirectory": false,
                "size": 1,
                "modified": 1.0
            }]
        });
        let out = project_value("fs:list", value, Some(root)).unwrap();
        assert_eq!(out["path"], json!("src"));
        assert_eq!(out["entries"][0]["path"], json!("src/a.txt"));
    }

    #[test]
    fn model_and_skill_projections_omit_local_paths() {
        let status =
            json!({"running": true, "modelsDir": "C:/models", "model": "C:/models/a.gguf"});
        let out = project_value("gguf:status", status, None).unwrap();
        assert!(out.get("modelsDir").is_none());
        assert!(out.get("model").is_none());

        let skills = json!({"success": true, "skills": [{
            "id": "one", "name": "One", "enabled": true, "path": "C:/private/one"
        }]});
        let out = project_value("skills:list", skills, None).unwrap();
        assert_eq!(
            out["skills"][0],
            json!({"id": "one", "name": "One", "enabled": true})
        );
    }

    #[test]
    fn extension_projection_omits_configuration_and_errors() {
        let value = json!({"success": true, "servers": [{
            "id": "local", "name": "Local", "description": "secret-command",
            "configured": true, "enabled": true, "status": "ready", "tools": 2,
            "error": "secret-error"
        }]});
        let out = project_value("mcp:remote", value, None).unwrap();
        assert_eq!(out["servers"][0]["tools"], json!(2));
        assert!(out["servers"][0].get("description").is_none());
        assert!(out["servers"][0].get("error").is_none());
    }
}
