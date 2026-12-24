//! `aux:route`: where the auxiliary model would run beside the main one, so the renderer can show it and send the
//! auxiliary jobs to the user's cloud tier when it fits nowhere. The gateway starts the engine itself.

use std::path::Path;

use draggy_engine::aux_budget::{Footprint, Placement};
use draggy_engine::binary_manager::find_llama_binary;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry};
use crate::AppState;
use crate::engines::aux_server::{Lease, aux_file, placement_for};
use crate::engines::embed_server::{gguf_names, resolve_model_file};
use crate::engines::{EngineSetup, Engines, host_platform, sysinfo};

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const NO_ROOM: &str = "The auxiliary model does not fit beside the main model.";

pub fn register_all(registry: &mut Registry) {
    register!(registry, "aux:route" => route);
}

/// The size of a model file in the models folder, when it is there.
fn file_bytes(models_dir: &Path, model: &str) -> Option<u64> {
    let names = gguf_names(models_dir);
    let file = resolve_model_file(&names, aux_file(model))?;
    std::fs::metadata(models_dir.join(file))
        .ok()
        .map(|m| m.len())
}

/// Where `model` would run now: the running main model's file and window against the machine's memory.
async fn placement(
    engines: &Engines,
    model: &str,
) -> Option<(Placement, Option<Footprint>, Footprint)> {
    let aux_bytes = file_bytes(&engines.models_dir(), model)?;
    let status = engines.llama().await.status();
    let main = status
        .model
        .filter(|_| status.running)
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|meta| (meta.len(), status.context_size));
    let ram_gb = sysinfo::memory().total_bytes as f64 / GB;
    let vram_gb = engines.specs().await.1;
    Some(placement_for(main, aux_bytes, ram_gb, vram_gb))
}

/// A hold on the auxiliary engine serving `model`, started where the memory left allows.
pub async fn lease(engines: &Engines, model: &str) -> Result<Lease, String> {
    let shown = aux_file(model);
    let (placement, _, _) = placement(engines, model)
        .await
        .ok_or_else(|| format!("The auxiliary model {shown} is not downloaded."))?;
    if placement == Placement::Cloud {
        return Err(NO_ROOM.to_owned());
    }
    let binary = find_llama_binary(&host_platform(), &engines.user_data);
    let cores = engines.topology().await;
    let setup = EngineSetup::new(engines).await;
    engines
        .aux
        .lease(
            binary,
            &engines.models_dir(),
            cores,
            model,
            placement,
            &setup,
        )
        .await
}

/// `aux:route(model)`: `{ placement, mainGb, auxGb, ramGb, vramGb }`, or `{ placement: null }` when the file is missing.
async fn route(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let model = args.first().and_then(Value::as_str).unwrap_or_default();
    let state = app.state::<AppState>();
    let engines = &state.engines;
    let Some((placement, main, aux)) = placement(engines, model).await else {
        return Ok(json!({ "placement": null }));
    };
    let round = |gb: f64| (gb * 10.0).round() / 10.0;
    Ok(json!({
        "placement": placement,
        "mainGb": main.map(|m| round(m.total_gb())),
        "auxGb": round(aux.total_gb()),
        "ramGb": round(sysinfo::memory().total_bytes as f64 / GB),
        "vramGb": round(engines.specs().await.1),
        "running": engines.aux.running(),
    }))
}
