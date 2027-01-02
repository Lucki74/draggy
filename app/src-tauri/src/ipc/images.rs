//! Handlers for the cloud image channels. The provider's stored key is read here and never reaches the renderer;
//! the renderer gets the list of connected providers and the picture as a data URL.

use base64::Engine as _;
use serde_json::{Value, json};
use tauri::AppHandle;

use super::terminals::text;
use super::web::keys;
use super::{IpcError, Registry};
use crate::images::cloud::{self, CloudError, Protocol, Request};
use draggy_providers::catalog::Catalog;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "images:cloud-models" => cloud_models);
    register!(registry, "images:cloud-generate" => cloud_generate);
}

fn failure(code: &str) -> Value {
    json!({ "success": false, "code": code })
}

fn stored_key(app: &AppHandle, id: &str) -> String {
    keys::stored(app, &format!("provider:{id}"))
}

async fn cloud_models(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(listed(&Catalog::bundled(), |id| {
        !stored_key(&app, id).is_empty()
    }))
}

/// Providers with an image protocol: those with a stored key and their default image models, then those without a key.
fn listed(catalog: &Catalog, has_key: impl Fn(&str) -> bool) -> Value {
    let (connected, unconnected): (Vec<_>, Vec<_>) = catalog
        .image_entries()
        .partition(|entry| has_key(&entry.id));
    let providers: Vec<Value> = connected
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "name": entry.name,
                "models": entry.image_default_models(),
            })
        })
        .collect();
    let unconnected: Vec<Value> = unconnected
        .iter()
        .map(|entry| json!({ "id": entry.id, "name": entry.name }))
        .collect();
    json!({ "providers": providers, "unconnected": unconnected })
}

/// Why there is no picture, as `imageFailure` in the window reads it: the chat's name for the failure, the provider's
/// own words and its name.
pub(super) fn cloud_failure(provider: &str, error: CloudError) -> Value {
    let (kind, words) = error.told();
    let mut failure = failure("E_CLOUD");
    failure["kind"] = json!(kind);
    failure["error"] = json!(words);
    failure["params"] = json!({ "provider": provider });
    failure
}

/// One picture from a cloud provider with its stored key, or the failure to answer with.
pub(super) async fn render(
    app: &AppHandle,
    provider: &str,
    model: &str,
    prompt: &str,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, Value> {
    let catalog = Catalog::bundled();
    let found = catalog.find(provider).and_then(|entry| {
        let protocol = entry.image_protocol().and_then(Protocol::from_id)?;
        Some((entry, protocol))
    });
    let (entry, protocol) = found.ok_or_else(|| failure("unknown-provider"))?;
    if prompt.trim().is_empty() || model.trim().is_empty() {
        return Err(failure("empty-request"));
    }
    let key = stored_key(app, &entry.id);
    let picture = Request {
        base: &entry.base_url,
        key: &key,
        model,
        prompt,
        width,
        height,
    };
    let privacy =
        super::providers::routing_of(app, &entry.id).and_then(|rules| rules.privacy(model));
    cloud::generate(protocol, &picture, privacy, cloud::LIMITS)
        .await
        .map_err(|error| cloud_failure(&entry.name, error))
}

/// One picture: `{ provider, model, prompt, width?, height? }`. Replies `{ success, dataUrl }` or a code.
async fn cloud_generate(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request = args.first();
    let field = |name: &str| text(request.and_then(|request| request.get(name)));
    let size = |name: &str| {
        request
            .and_then(|request| request.get(name))
            .and_then(Value::as_u64)
            .map_or(1024, |value| value.clamp(64, 2048) as u32)
    };
    let drawn = render(
        &app,
        &field("provider"),
        &field("model"),
        &field("prompt"),
        size("width"),
        size("height"),
    )
    .await;
    Ok(match drawn {
        Ok(bytes) => {
            let (mime, _) = cloud::format_of(&bytes).unwrap_or(("image/png", "png"));
            json!({
                "success": true,
                "dataUrl": format!(
                    "data:{mime};base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&bytes)
                ),
            })
        }
        Err(failure) => failure,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_without_a_key_is_listed_apart_from_one_that_makes_no_pictures() {
        let list = listed(&Catalog::bundled(), |id| id == "openai");
        let ids = |part: &str| -> Vec<String> {
            let part = list[part].as_array().into_iter().flatten();
            part.map(|provider| text(Some(&provider["id"]))).collect()
        };
        assert_eq!(ids("providers"), ["openai"]);
        assert!(ids("unconnected").contains(&"gemini".to_owned()));
        assert!(!ids("unconnected").contains(&"together".to_owned()));
    }
}
