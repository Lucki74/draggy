//! Recipe files: read one the user picks, render its prompt, and write one through the save dialog. Every recipe goes
//! through draggy_recipe's checks both ways, so a file with a key, an unknown field or a risky mode never gets in or out.

use draggy_recipe::{EXTENSION, MAX_BYTES, Recipe, Server};
use serde_json::{Map, Value, json};
use tauri::AppHandle;

use super::documents::{pick_open_path, pick_save_path, safe_name, with_extension};
use super::storage::blocking;
use super::{IpcError, Registry};

const LABEL: &str = "Draggy recipe";

pub fn register_all(registry: &mut Registry) {
    register!(registry, "recipe:open" => open_recipe);
    register!(registry, "recipe:parse" => parse_recipe);
    register!(registry, "recipe:render" => render_recipe);
    register!(registry, "recipe:export" => export_recipe);
}

fn refused(error: String) -> Value {
    json!({ "success": false, "error": error })
}

fn shown(recipe: &Recipe) -> Value {
    json!({ "success": true, "recipe": recipe, "placeholders": draggy_recipe::placeholders(&recipe.prompt) })
}

/// Reads a recipe file, refusing one over the size limit before it is read whole.
fn read(path: &std::path::Path) -> Result<Recipe, String> {
    let size = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    if size > MAX_BYTES as u64 {
        return Err(format!("A recipe is at most {} KB.", MAX_BYTES / 1024));
    }
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    draggy_recipe::parse(&text)
}

async fn open_recipe(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(picked) = pick_open_path(&app, LABEL, EXTENSION).await else {
        return Ok(json!({ "success": false }));
    };
    let read = blocking(move || read(&picked)).await?;
    Ok(match read {
        Ok(recipe) => shown(&recipe),
        Err(error) => refused(error),
    })
}

async fn parse_recipe(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let text = args.first().and_then(Value::as_str).unwrap_or_default();
    Ok(match draggy_recipe::parse(text) {
        Ok(recipe) => shown(&recipe),
        Err(error) => refused(error),
    })
}

async fn render_recipe(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let recipe = match draggy_recipe::from_value(args.first().cloned().unwrap_or_default()) {
        Ok(recipe) => recipe,
        Err(error) => return Ok(refused(error)),
    };
    let values = args
        .get(1)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    Ok(match recipe.render(&values) {
        Ok(prompt) => json!({ "success": true, "prompt": prompt }),
        Err(error) => refused(error),
    })
}

/// Builds the recipe to write: the one the app sends, with each MCP server the user chose reduced to its public part.
fn build(recipe: Value, servers: &Map<String, Value>) -> Result<Recipe, String> {
    let mut recipe = draggy_recipe::from_value(recipe)?;
    for (id, config) in servers {
        recipe
            .mcp_servers
            .insert(id.clone(), Server::from_config(id, config)?);
    }
    recipe.validate()?;
    Ok(recipe)
}

async fn export_recipe(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request = args.first().cloned().unwrap_or_default();
    let servers = request
        .get("servers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let recipe = match build(request.get("recipe").cloned().unwrap_or_default(), &servers) {
        Ok(recipe) => recipe,
        Err(error) => return Ok(refused(error)),
    };
    let name = safe_name(&recipe.name);
    let name = if name.is_empty() {
        "Recipe".to_owned()
    } else {
        name
    };
    let Some(picked) = pick_save_path(&app, &format!("{name}.{EXTENSION}"), LABEL, EXTENSION).await
    else {
        return Ok(json!({ "success": false }));
    };
    let target = with_extension(picked, EXTENSION);
    let text = recipe.to_text();
    let file = target.to_string_lossy().into_owned();
    blocking(move || std::fs::write(&target, text))
        .await?
        .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(json!({ "success": true, "saved": true, "file": file }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exported_server_keeps_no_value_and_a_keyed_one_stops_the_export() {
        let recipe =
            json!({ "draggyRecipe": 1, "name": "Triage", "prompt": "Triage the open issues." });
        let servers = json!({
            "github": {
                "package": "@modelcontextprotocol/server-github",
                "env": { "GITHUB_TOKEN": "ghp_abcdefghijklmnopqrstuvwxyz0123456789" },
                "headers": { "Authorization": "Bearer abc" }
            }
        });
        let built = build(recipe.clone(), servers.as_object().unwrap()).unwrap();
        let text = built.to_text();
        assert!(text.contains("GITHUB_TOKEN"));
        assert!(!text.contains("ghp_"));
        assert!(!text.contains("Bearer"));
        assert_eq!(draggy_recipe::parse(&text).unwrap(), built);

        let keyed = json!({ "s": { "command": "srv", "args": ["--api-key", "abc123def456"] } });
        assert!(build(recipe, keyed.as_object().unwrap()).is_err());
    }

    #[test]
    fn an_oversized_file_is_refused_before_it_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("big.draggy-recipe");
        std::fs::write(&path, vec![b' '; MAX_BYTES + 1]).unwrap();
        assert!(read(&path).unwrap_err().contains("KB"));
    }
}
