//! Handlers for the MCP channels and `registry:search`. Ports of the `mcp:*` handlers in main.cjs. The server
//! table is `crate::mcp::Host`; the stored config and enabled list live in the storage key-value store.

mod saved;

use std::sync::Arc;
use std::time::Duration;

use draggy_mcp::catalogue;
use draggy_mcp::definition::{ServerConfig, is_remote};
use draggy_mcp::server::CallOptions;
use draggy_storage::{Storage, StorageError};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};

use self::saved::Failure;
use super::aside::{List, MCP_ENABLED, MCP_SERVERS};
use super::storage::blocking;
use super::web::keys;
use super::{IpcError, Registry, emit};
use crate::AppState;
use crate::mcp::{self, Host, config};

/// How long a list that could not be read at the start is left alone before the second try.
const SECOND_TRY_AFTER: Duration = Duration::from_secs(5);
const SCOPE: &str = "mcp";

pub fn register_all(registry: &mut Registry) {
    register!(registry, "mcp:catalogue" => catalogue_list);
    register!(registry, "mcp:config" => config_list);
    register!(registry, "mcp:save" => save);
    register!(registry, "mcp:forget" => forget);
    register!(registry, "mcp:start" => start);
    register!(registry, "mcp:reach" => reach);
    register!(registry, "mcp:stop" => stop);
    register!(registry, "mcp:running" => running);
    register!(registry, "mcp:start-enabled" => start_enabled);
    register!(registry, "mcp:enabled" => enabled);
    register!(registry, "mcp:set-enabled" => set_enabled);
    register!(registry, "mcp:sign-in" => sign_in);
    register!(registry, "mcp:sign-out" => sign_out);
    register!(registry, "mcp:call" => call);
    register!(registry, "registry:search" => search);
}

fn host(app: &AppHandle) -> Arc<Host> {
    Arc::clone(&app.state::<AppState>().mcp)
}

fn arg(args: &[Value], index: usize) -> Option<&Value> {
    args.get(index)
}

/// Runs work on the stored lists off the async runtime. A failure is logged and answered with its sentence.
async fn with_lists<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(&Storage) -> Result<T, Failure> + Send + 'static,
) -> Result<T, &'static str> {
    let (storage, diag) = {
        let state = app.state::<AppState>();
        (state.storage.handle(), Arc::clone(&state.diag))
    };
    let done = blocking(move || match storage {
        Some(storage) => work(&storage),
        None => Err(Failure::Unread(StorageError::Closed)),
    });
    match done.await {
        Ok(Ok(done)) => Ok(done),
        Ok(Err(failure)) => {
            diag.error(SCOPE, &failure.to_string(), None);
            Err(failure.said())
        }
        Err(_) => Err(saved::UNREAD),
    }
}

/// A stored list, and an error when there may be one that could not be read.
async fn read_object(
    app: &AppHandle,
    list: &'static List,
) -> Result<Map<String, Value>, &'static str> {
    with_lists(app, move |db| saved::read(db, list)).await
}

/// Changes a stored list as it is at that moment. One that could not be read is left alone.
async fn change_object<T: Send + 'static>(
    app: &AppHandle,
    list: &'static List,
    change: impl FnOnce(&mut Map<String, Value>) -> T + Send + 'static,
) -> Result<T, &'static str> {
    with_lists(app, move |db| saved::change(db, list, change)).await
}

fn refused(error: &str) -> Value {
    json!({ "success": false, "error": error })
}

/// The stored server config, for the import to read.
pub(super) async fn read_mcp_config(app: &AppHandle) -> Result<Map<String, Value>, &'static str> {
    read_object(app, &MCP_SERVERS).await
}

/// Adds servers to the stored config. One whose id was taken in the meantime is left as it is, with its keys.
pub(super) async fn add_to_mcp_config(
    app: &AppHandle,
    servers: Map<String, Value>,
) -> Result<(), &'static str> {
    let clearing = app.clone();
    let added = with_lists(app, move |db| {
        saved::add_new(db, servers, |id| clear_old_keys(&clearing, id))
    });
    if added.await? {
        Ok(())
    } else {
        Err(keys::not_removed(app))
    }
}

/// Gives servers back what an older version lost of them. A running one is started again, as it runs without it.
pub(super) async fn restore_in_mcp_config(
    app: &AppHandle,
    found: Vec<(String, Value)>,
) -> Result<(), &'static str> {
    let restored = change_object(app, &MCP_SERVERS, |stored| {
        let mut restored = Vec::new();
        for (id, found) in found {
            if let Some(server) = stored.get_mut(&id)
                && config::restore(server, &found)
            {
                restored.push((id, server.clone()));
            }
        }
        restored
    });
    let restored = restored.await?;
    let live = host(app).list().await;
    for (id, entry) in &restored {
        if live.iter().any(|server| server.id == *id) {
            host(app).restart(id, &server_config(app, id, entry)).await;
        }
    }
    broadcast(app).await;
    Ok(())
}

async fn enabled_ids(app: &AppHandle) -> Result<Vec<String>, &'static str> {
    let record = Value::Object(read_object(app, &MCP_ENABLED).await?);
    let config = read_object(app, &MCP_SERVERS).await?;
    Ok(config::enabled_ids(&record, &config))
}

/// Clears the keys an earlier server of this name may have left, so that a new one is not given them. False when it
/// still could be.
fn clear_old_keys(app: &AppHandle, id: &str) -> bool {
    host(app).forget_keys(id, true)
}

/// The config entry with its secrets merged in, each value under the name its server reads now.
fn full_entry(id: &str, entry: &Value, secrets: &Map<String, Value>) -> Value {
    config::with_secrets(entry, secrets, |env| catalogue::renamed_fields(id, env))
}

fn server_config(app: &AppHandle, id: &str, entry: &Value) -> ServerConfig {
    serde_json::from_value(full_entry(id, entry, &mcp::owner_fields(app, id))).unwrap_or_default()
}

async fn broadcast(app: &AppHandle) {
    let servers = host(app).list().await;
    emit(app, "mcp-state", json!({ "servers": servers }));
}

fn to_value<T: serde::Serialize>(value: &T) -> Result<Value, IpcError> {
    serde_json::to_value(value).map_err(|error| IpcError::Failed(error.to_string()))
}

async fn catalogue_list(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    // The shipped servers are known without it, and `mcp:config` says that it could not be read.
    let config = read_object(&app, &MCP_SERVERS).await.unwrap_or_default();
    let mut shipped = catalogue::list_catalogue();
    shipped.extend(
        catalogue::list_retired()
            .into_iter()
            .filter(|entry| config.contains_key(&entry.id)),
    );
    let ids: Vec<String> = shipped.iter().map(|entry| entry.id.clone()).collect();
    let mut servers = Vec::with_capacity(shipped.len());
    for entry in &shipped {
        servers.push(to_value(entry)?);
    }
    servers.extend(config::custom_entries(&config, &ids));
    Ok(json!({ "success": true, "servers": servers }))
}

async fn config_list(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let stored = match read_object(&app, &MCP_SERVERS).await {
        Ok(stored) => stored,
        Err(error) => return Ok(json!({ "success": false, "error": error, "config": {} })),
    };
    let mut out = Map::new();
    for (id, entry) in &stored {
        let secrets = keys::saved_fields(&app, id);
        let mut shown = full_entry(id, entry, &secrets.clone().unwrap_or_default());
        if secrets.is_err() {
            config::mark(&mut shown, config::KEYS_UNREAD);
        }
        if entry.get("url").is_some() && host(&app).sign_in_is_unsaved(id) {
            config::mark(&mut shown, config::SIGN_IN_UNSAVED);
        }
        out.insert(id.clone(), shown);
    }
    Ok(json!({ "success": true, "config": out }))
}

async fn save(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    let entry = arg(&args, 1).cloned().unwrap_or(Value::Null);
    let handle = app.clone();
    // The keys change under the list's lock too, so two servers added at once cannot take each other's.
    let saved = with_lists(&app, move |db| {
        saved::save_one(db, &MCP_SERVERS, id.clone(), |existing| {
            plan_with_keys(&handle, &id, &entry, existing)
        })
    });
    Ok(match saved.await {
        Ok(Ok(())) => json!({ "success": true }),
        Ok(Err(error)) => refused(&error),
        Err(error) => refused(error),
    })
}

/// Checks a save and puts its keys in the keystore. Gives the entry to keep in the list.
fn plan_with_keys(
    app: &AppHandle,
    id: &str,
    entry: &Value,
    existing: Option<&Value>,
) -> Result<Value, String> {
    let known = catalogue::find_entry(id).is_some();
    let plan = config::plan_save(id, entry, existing, known, |field| {
        catalogue::is_secret_field(id, field)
    })?;
    if existing.is_none() && !known && !clear_old_keys(app, id) {
        return Err(keys::not_removed(app).to_owned());
    }
    // The form was never shown the saved fields, so they stay, or nothing is saved while they are still unread.
    let stay = if config::truthy(entry.get(config::KEYS_UNREAD)) {
        let saved = keys::saved_fields(app, id)?;
        catalogue::renamed_fields(id, &saved).unwrap_or(saved)
    } else {
        Map::new()
    };
    if let Some(fields) = &plan.secrets {
        let present = config::fields_to_store(stay, fields);
        if !mcp::replace_owner(app, id, &present) {
            return Err("Draggy could not save the secret.".to_owned());
        }
    }
    Ok(plan.entry)
}

async fn forget(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    let anyway = config::truthy(arg(&args, 1));
    // Without the list the server could not be taken off it, so it keeps its keys too.
    if let Err(error) = read_object(&app, &MCP_SERVERS).await {
        return Ok(refused(error));
    }
    // The stored entry does not tell whether the server has a key, so the keyring may be needed for any of them.
    if !anyway {
        keys::open_for_removal(&app);
    }
    // The keys go first, so a server whose keys are still stored stays listed and can be deleted again.
    if !host(&app).forget_keys(&id, anyway) {
        return Ok(json!({ "success": false, "error": keys::not_removed(&app), "keyStays": true }));
    }
    let gone = id.clone();
    let removed = change_object(&app, &MCP_SERVERS, move |stored| {
        stored.remove(&gone);
    });
    if let Err(error) = removed.await {
        return Ok(refused(error));
    }
    host(&app).sign_out(&id).await;
    // Left in the list, a deleted server would be started again at the next launch.
    Ok(match switch_off(&app, id).await {
        Ok(()) => json!({ "success": true }),
        Err(error) => refused(error),
    })
}

/// Takes a deleted server off the list of those switched on. Without a list only the server's own entry counted.
async fn switch_off(app: &AppHandle, id: String) -> Result<(), &'static str> {
    if !enabled_ids(app).await?.contains(&id) {
        return Ok(());
    }
    change_object(app, &MCP_ENABLED, move |record| {
        let ids = config::enabled_ids(&Value::Object(record.clone()), &Map::new());
        let ids = config::with_enabled(ids, &id, false);
        *record = Map::from_iter([(config::DEFAULT_WORKSPACE.to_owned(), json!(ids))]);
    })
    .await
}

async fn start(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    let stored = match read_object(&app, &MCP_SERVERS).await {
        Ok(stored) => stored,
        Err(error) => return Ok(refused(error)),
    };
    let entry = stored.get(&id).cloned().unwrap_or_else(|| json!({}));
    let state = host(&app)
        .start(&id, &server_config(&app, &id, &entry))
        .await;
    broadcast(&app).await;
    Ok(json!({ "success": state.status == "ready", "state": to_value(&state)? }))
}

/// Asks a switched-on server whether it answers. One that was switched off in the meantime is left alone.
async fn reach(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    let (stored, on) = match servers_and_enabled(&app).await {
        Ok(lists) => lists,
        Err(error) => return Ok(refused(error)),
    };
    let Some(entry) = stored.get(&id).filter(|_| on.contains(&id)) else {
        return Ok(json!({ "success": true }));
    };
    let state = host(&app)
        .reach(&id, &server_config(&app, &id, entry))
        .await;
    broadcast(&app).await;
    Ok(json!({ "success": true, "state": to_value(&state)? }))
}

async fn stop(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    host(&app).stop(&id).await;
    broadcast(&app).await;
    Ok(json!({ "success": true }))
}

async fn running(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let servers = host(&app).list().await;
    Ok(json!({ "success": true, "servers": to_value(&servers)? }))
}

async fn enabled(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(match enabled_ids(&app).await {
        Ok(ids) => json!({ "success": true, "ids": ids }),
        Err(error) => json!({ "success": false, "error": error, "ids": [] }),
    })
}

async fn set_enabled(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    let on = config::truthy(arg(&args, 1));
    let stored = match read_object(&app, &MCP_SERVERS).await {
        Ok(stored) => stored,
        Err(error) => return Ok(refused(error)),
    };
    let (server, servers) = (id.clone(), stored.clone());
    let saved = change_object(&app, &MCP_ENABLED, move |record| {
        let before = config::enabled_ids(&Value::Object(record.clone()), &servers);
        let ids = config::with_enabled(before, &server, on);
        *record = Map::from_iter([(config::DEFAULT_WORKSPACE.to_owned(), json!(ids))]);
        ids
    });
    let ids = match saved.await {
        Ok(ids) => ids,
        Err(error) => return Ok(refused(error)),
    };
    let mut answer = json!({ "success": true, "ids": ids });
    if on {
        // Switching a server on is the user asking for it, remote ones included.
        let entry = stored.get(&id).cloned().unwrap_or_else(|| json!({}));
        let config = server_config(&app, &id, &entry);
        answer["state"] = to_value(&host(&app).start(&id, &config).await)?;
    } else {
        host(&app).stop(&id).await;
    }
    broadcast(&app).await;
    Ok(answer)
}

/// Reads once more a little later when that failed. Another program may hold the database while the computer starts.
async fn with_second_try<T, E, Read: Future<Output = Result<T, E>>>(
    read: impl Fn() -> Read,
) -> Result<T, E> {
    if let Ok(done) = read().await {
        return Ok(done);
    }
    tokio::time::sleep(SECOND_TRY_AFTER).await;
    read().await
}

async fn servers_and_enabled(
    app: &AppHandle,
) -> Result<(Map<String, Value>, Vec<String>), &'static str> {
    let stored = read_object(app, &MCP_SERVERS).await?;
    Ok((stored, enabled_ids(app).await?))
}

async fn start_enabled(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let (stored, ids) = match with_second_try(|| servers_and_enabled(&app)).await {
        Ok(lists) => lists,
        Err(error) => return Ok(json!({ "success": false, "error": error, "servers": [] })),
    };
    let host = host(&app);
    // A server the user switched on stays on across launches, remote ones included. Local servers start first, so a
    // remote host that is slow to answer does not hold them up.
    let mut servers: Vec<(String, ServerConfig)> = ids
        .into_iter()
        .map(|id| {
            let entry = stored.get(&id).cloned().unwrap_or_else(|| json!({}));
            let config = server_config(&app, &id, &entry);
            (id, config)
        })
        .collect();
    servers.sort_by_key(|(id, config)| is_remote(id, config));
    host.start_all(&servers).await;
    let servers = host.list().await;
    Ok(json!({ "success": true, "servers": to_value(&servers)? }))
}

async fn sign_in(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    let stored = match read_object(&app, &MCP_SERVERS).await {
        Ok(stored) => stored,
        Err(error) => return Ok(refused(error)),
    };
    let url = match stored.get(&id).and_then(|entry| entry.get("url")) {
        Some(Value::String(url)) if !url.is_empty() => url.clone(),
        _ => {
            return Ok(json!({ "success": false, "error": "That server is not a remote one." }));
        }
    };
    if let Err(error) = host(&app).sign_in(&id, &url).await {
        return Ok(json!({ "success": false, "error": error }));
    }
    // A server switched on before its sign-in could not start yet; it starts now with the new token.
    if enabled_ids(&app).await.is_ok_and(|ids| ids.contains(&id)) {
        let entry = stored.get(&id).cloned().unwrap_or_else(|| json!({}));
        let config = server_config(&app, &id, &entry);
        let state = host(&app).restart(&id, &config).await;
        broadcast(&app).await;
        return Ok(json!({ "success": true, "state": to_value(&state)? }));
    }
    Ok(json!({ "success": true }))
}

async fn sign_out(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = config::text(arg(&args, 0));
    keys::open_for_removal(&app);
    let forgotten = host(&app).sign_out(&id).await;
    broadcast(&app).await;
    if !forgotten {
        return Ok(json!({ "success": false, "error": keys::not_removed(&app) }));
    }
    Ok(json!({ "success": true }))
}

async fn call(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let server = config::text(arg(&args, 0));
    let tool = config::text(arg(&args, 1));
    let tool_args = arg(&args, 2)
        .filter(|value| config::truthy(*value))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let options = CallOptions {
        cid: arg(&args, 3).and_then(Value::as_str).map(str::to_owned),
        widgets: true,
    };
    let outcome = host(&app)
        .call_tool(&server, &tool, tool_args, &options)
        .await;
    to_value(&outcome)
}

async fn search(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let query = config::text(arg(&args, 0));
    Ok(host(&app).search(&query).await)
}

/// Moves secrets that older builds kept in the config into the keystore. Runs once at startup.
pub fn adopt_stored_credentials(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Some(db) = state.storage.handle() else {
        return;
    };
    let Ok(Some(text)) = db.get_value(MCP_SERVERS.key) else {
        return;
    };
    let Some(stored) = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value.as_object().cloned())
    else {
        return;
    };
    let (records, moved) = config::adopt(&stored, catalogue::is_secret_field);
    if moved.is_empty() {
        return;
    }
    // A failed keystore write keeps the config as it was, so no secret is lost.
    for (owner, fields) in &moved {
        let stored = keys::saved_fields(app, owner).is_ok_and(|mut all| {
            all.extend(fields.clone());
            mcp::replace_owner(app, owner, &all)
        });
        if !stored {
            state
                .diag
                .warn("mcp", "could not move credentials into the store", None);
            return;
        }
    }
    let _ = db.set_value(MCP_SERVERS.key, &Value::Object(records).to_string());
    state.diag.info(
        "mcp",
        "credentials moved into the store",
        Some(json!({ "servers": moved.len() })),
    );
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    async fn reading(failures: u32) -> (Result<(), ()>, u32) {
        let tries = Cell::new(0);
        let read = with_second_try(|| async {
            tries.set(tries.get() + 1);
            if tries.get() > failures {
                Ok(())
            } else {
                Err(())
            }
        });
        let read = read.await;
        (read, tries.get())
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_that_could_not_be_read_at_the_start_is_read_once_more() {
        assert_eq!(reading(0).await, (Ok(()), 1));
        assert_eq!(reading(1).await, (Ok(()), 2));
        assert_eq!(reading(u32::MAX).await, (Err(()), 2));
    }
}
