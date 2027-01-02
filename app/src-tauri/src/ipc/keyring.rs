//! Where the key to the saved keys is kept. On Linux it moves into the desktop's keyring after the app has started,
//! and a switch in Settings writes it to a file again. Elsewhere the channels answer null.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use draggy_storage::secrets::keyring::{Ask, HAS_KEYRING};
use draggy_storage::secrets::{KeyError, KeyringError, key_file};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::storage::blocking;
use super::web::keys;
use super::{IpcError, Registry};
use crate::AppState;

const SCOPE: &str = "settings.secrets";
/// "off" keeps the key in a file.
const CHOICE_KEY: &str = "keyInKeyring";

/// Why the last move did not happen.
static LAST_MOVE: Mutex<Option<KeyError>> = Mutex::new(None);

pub fn register_all(registry: &mut Registry) {
    register!(registry, "keyring:status" => status);
    register!(registry, "keyring:unlock" => unlock);
    register!(registry, "keyring:use" => set_wanted);
}

/// Starts what needs the saved keys, away from the app's start: a keyring may take seconds to answer. The key moves
/// last, so it is read from the file until then.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        use_saved_keys(&app);
        if HAS_KEYRING && wanted(&app) {
            let _ = move_key(&app, true, Ask::Never);
        }
    });
}

/// Everything that reads the saved keys at start. Runs again when they were locked then and open later.
fn use_saved_keys(app: &AppHandle) {
    super::api_server::apply_saved(app);
    super::mcp::adopt_stored_credentials(app);
    keys::forget_telegram(app);
    super::remote::start_saved(app);
}

async fn status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    blocking(move || state(&app)).await
}

async fn unlock(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    blocking(move || {
        open_again(&app);
        state(&app)
    })
    .await
}

/// Moves the key as asked. The choice is kept once the key is back in a file, or as soon as the keyring is wanted.
async fn set_wanted(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let on = args.first().and_then(Value::as_bool).unwrap_or(true);
    blocking(move || {
        if !HAS_KEYRING {
            return Value::Null;
        }
        if on {
            keep_choice(&app, true);
        }
        if move_key(&app, on, Ask::User).is_ok() {
            keep_choice(&app, on);
            open_again(&app);
        }
        state(&app)
    })
    .await
}

/// Lets the keyring ask the user, and starts what waited for the saved keys once they are open.
pub fn open_again(app: &AppHandle) {
    if keys::unlock(app) {
        use_saved_keys(app);
        super::emit(app, "keyring:opened", Value::Null);
    }
}

fn move_key(app: &AppHandle, into_keyring: bool, ask: Ask) -> Result<(), KeyError> {
    let moved = data_dir().and_then(|dir| {
        if into_keyring {
            key_file::move_to_keyring(&dir, ask)
        } else {
            key_file::move_to_file(&dir, ask)
        }
    });
    let app_state = app.state::<AppState>();
    let diag = &app_state.diag;
    match &moved {
        Ok(place) => diag.info(
            SCOPE,
            "key place",
            Some(json!({ "place": format!("{place:?}") })),
        ),
        Err(error) => diag.warn(
            SCOPE,
            "key not moved",
            Some(json!({ "intoKeyring": into_keyring, "error": error.to_string() })),
        ),
    }
    let result = moved.map(drop);
    *LAST_MOVE.lock().unwrap_or_else(PoisonError::into_inner) = result.clone().err();
    result
}

fn state(app: &AppHandle) -> Value {
    if !HAS_KEYRING {
        return Value::Null;
    }
    let closed = keys::problem(app);
    let place = data_dir().map(|dir| key_file::place(&dir));
    let not_moved = LAST_MOVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    json!({
        "wanted": wanted(app),
        "inKeyring": place == Ok(key_file::KeyPlace::Keyring),
        // The saved keys cannot be used.
        "locked": closed.as_ref().map(reason),
        // They can, but the key is not where the user wants it.
        "notMoved": not_moved.as_ref().map(reason),
    })
}

/// The page's word for an error. An entry that is gone and a keyring that does not answer are never the same word.
fn reason(error: &KeyError) -> &'static str {
    match error {
        KeyError::Keyring(KeyringError::Locked) => "locked",
        KeyError::Keyring(KeyringError::Unreachable(_)) => "unreachable",
        KeyError::Keyring(KeyringError::NoEntry | KeyringError::WrongKey) => "missing",
        KeyError::File(_) => "file",
    }
}

fn wanted(app: &AppHandle) -> bool {
    let saved = app
        .state::<AppState>()
        .storage
        .handle()
        .and_then(|storage| storage.get_value(CHOICE_KEY).ok().flatten());
    saved.as_deref() != Some("off")
}

fn keep_choice(app: &AppHandle, on: bool) {
    let choice = if on { "on" } else { "off" };
    let kept = app
        .state::<AppState>()
        .storage
        .handle()
        .is_some_and(|storage| storage.set_value(CHOICE_KEY, choice).is_ok());
    if !kept {
        app.state::<AppState>()
            .diag
            .warn(SCOPE, "keyring choice not saved", None);
    }
}

fn data_dir() -> Result<PathBuf, KeyError> {
    crate::paths::data_dir(std::env::var_os("APPDATA"))
        .map_err(|_| KeyError::File("there is no data folder".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_entry_is_not_reported_as_a_locked_or_silent_keyring() {
        let words = [
            KeyringError::NoEntry,
            KeyringError::Locked,
            KeyringError::Unreachable("no answer".to_owned()),
        ]
        .map(|error| reason(&KeyError::Keyring(error)));

        assert_eq!(words, ["missing", "locked", "unreachable"]);
    }
}
