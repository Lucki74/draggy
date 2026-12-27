//! Keys for the search sources, kept in the keystore. The renderer only
//! writes a key and reads back whether one is set.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use draggy_diagnostics::Diagnostics;
use draggy_storage::held::without_waiting;
use draggy_storage::secrets::keyring::Ask;
use draggy_storage::secrets::{KeyError, may_hold_keys};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use crate::AppState;
use crate::secrets::Keystore;

/// The field each owner keeps its key under.
const FIELD: &str = "apiKey";

/// One key: the owner it is stored under, and the value kept for this run when no keystore holds it.
pub struct Slot {
    owner: &'static str,
    this_run: Mutex<String>,
}

pub static OPENALEX: Slot = Slot::new("search:openalex");
pub static GITHUB: Slot = Slot::new("search:github");
/// The cloud embedder and the external vector store of a knowledge stack.
pub static KNOWLEDGE_EMBEDDER: Slot = Slot::new("knowledge:embedder");
pub static KNOWLEDGE_STORE: Slot = Slot::new("knowledge:store");
/// The private key remote access answers devices with.
pub static REMOTE: Slot = Slot::new("remote:identity");

/// Said when a key may be saved but could not be read. Nothing may take its place then.
const UNREAD: &str = "Draggy could not read the saved keys. Try again.";
/// How long a key file that could not be read is left alone. Many places ask for keys at once.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(2);

type Opened = Result<Keystore, KeyError>;

/// The keystore as the last try left it.
struct Tried {
    opened: Opened,
    at: Instant,
}

impl Tried {
    fn new(opened: Opened) -> Self {
        Self {
            opened,
            at: Instant::now(),
        }
    }

    fn error(&self) -> Option<KeyError> {
        self.opened.as_ref().err().cloned()
    }

    /// Whether to open it again. A keyring waits for the user, but a key file may be readable by now.
    fn is_due(&self) -> bool {
        matches!(self.opened, Err(KeyError::File(_))) && self.at.elapsed() >= TRY_AGAIN_AFTER
    }
}

/// Opened on first use. While it cannot be opened, keys last for this run only.
static STORE: Mutex<Option<Tried>> = Mutex::new(None);

impl Slot {
    const fn new(owner: &'static str) -> Self {
        Self {
            owner,
            this_run: Mutex::new(String::new()),
        }
    }

    /// The stored key, else the one kept for this run. Empty when neither is set.
    pub fn key(&self, app: &AppHandle) -> String {
        match with_store(app, |store| store.get(self.owner, FIELD)).flatten() {
            Some(key) if !key.is_empty() => key,
            _ => self
                .this_run
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        }
    }

    /// As `key`, with an error when a stored key could not be read, so that no new one takes its place.
    pub fn saved(&self, app: &AppHandle) -> Result<String, String> {
        let this_run = self.this_run.lock().unwrap_or_else(PoisonError::into_inner);
        if this_run.is_empty() {
            drop(this_run);
            return saved(app, self.owner).map(Option::unwrap_or_default);
        }
        Ok(this_run.clone())
    }

    /// Write-only. An empty value removes the key. `kept` says whether it survives a restart.
    pub fn set(&self, app: &AppHandle, value: &str) -> Value {
        let key = value.trim().to_owned();
        let saved =
            with_store(app, |store| store.set(self.owner, FIELD, &key).is_ok()).unwrap_or(false);
        let mut this_run = self.this_run.lock().unwrap_or_else(PoisonError::into_inner);
        let diag = diag(app);
        if saved {
            this_run.clear();
            diag.info(
                "settings.secrets",
                if key.is_empty() {
                    "key removed"
                } else {
                    "key saved"
                },
                Some(json!({ "owner": self.owner, "keystore": true })),
            );
            json!({ "success": true, "kept": true })
        } else {
            *this_run = key;
            diag.warn(
                "settings.secrets",
                "key kept for this run only",
                Some(json!({ "owner": self.owner, "keystore": with_store(app, |_| ()).is_some() })),
            );
            json!({ "success": true, "kept": false })
        }
    }

    /// Whether a key is set and whether a keystore is open. Nothing of the key itself.
    pub fn status(&self, app: &AppHandle) -> Value {
        json!({
            "hasKey": !self.key(app).is_empty(),
            "keystore": with_store(app, |_| ()).is_some(),
        })
    }
}

fn diag(app: &AppHandle) -> Arc<Diagnostics> {
    Arc::clone(&app.state::<AppState>().diag)
}

/// Runs `use_store` on the open keystore. `None` when it is not open.
pub(crate) fn with_store<T>(
    app: &AppHandle,
    use_store: impl FnOnce(&mut Keystore) -> T,
) -> Option<T> {
    let mut held = held();
    // Another program may hold the key files for a moment, so all of it counts as waiting.
    off_the_workers(|| {
        let before = held.as_ref().and_then(Tried::error);
        let tried = opened(&mut held, || open(app, Ask::Never));
        let now = tried.error();
        if now != before {
            report(app, now.as_ref());
        }
        tried.opened.as_mut().ok().map(use_store)
    })
}

/// The keystore, opened on first use and again when a key file could not be read before.
fn opened(held: &mut Option<Tried>, open: impl FnOnce() -> Opened) -> &mut Tried {
    let tried = match held.take() {
        Some(tried) if !tried.is_due() => tried,
        // The first try waited long enough.
        Some(_) => Tried::new(without_waiting(open)),
        None => Tried::new(open()),
    };
    held.insert(tried)
}

fn held() -> MutexGuard<'static, Option<Tried>> {
    match STORE.try_lock() {
        Ok(held) => held,
        Err(_) => off_the_workers(|| STORE.lock().unwrap_or_else(PoisonError::into_inner)),
    }
}

/// The first use may wait seconds for the system's keyring. The async runtime goes on with its other work.
fn off_the_workers<T>(wait: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current() {
        Ok(runtime) if runtime.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(wait)
        }
        _ => wait(),
    }
}

/// Why the keystore is not open. `None` when it is.
pub(crate) fn problem(app: &AppHandle) -> Option<KeyError> {
    with_store(app, |_| ());
    held().as_ref()?.error()
}

/// Tries again to open a keystore that did not open, and lets the system's keyring ask the user. Says whether it
/// opened now.
pub(crate) fn unlock(app: &AppHandle) -> bool {
    if problem(app).is_none() {
        return false;
    }
    // Nothing is held while the user answers, so the rest of the app keeps running without the keys.
    let opened = open(app, Ask::User);
    report(app, opened.as_ref().err());
    let mut held = held();
    if matches!(*held, Some(Tried { opened: Ok(_), .. })) {
        return false;
    }
    let now_open = opened.is_ok();
    *held = Some(Tried::new(opened));
    now_open
}

fn open(app: &AppHandle, ask: Ask) -> Opened {
    let diag = diag(app);
    crate::paths::data_dir(std::env::var_os("APPDATA"))
        .map_err(|_| KeyError::File("there is no data folder".to_owned()))
        .and_then(|dir| Keystore::open(&dir, ask, move |value: &str| diag.register_secret(value)))
}

fn report(app: &AppHandle, error: Option<&KeyError>) {
    if let Some(error) = error {
        diag(app).warn(
            "settings.secrets",
            "keystore unavailable",
            Some(json!({ "error": error.to_string() })),
        );
    }
}

/// The key kept under an owner, with an error when there may be one that could not be read.
pub fn saved(app: &AppHandle, owner: &str) -> Result<Option<String>, String> {
    let answer = with_store(app, |store| store.saved(owner, FIELD));
    let key = match answer {
        Some(answer) => answer.map_err(|_| UNREAD.to_owned())?,
        // Nothing can be lost where nothing was ever saved.
        None if !may_be_saved() => None,
        None => return Err(UNREAD.to_owned()),
    };
    Ok(key.filter(|key| !key.is_empty()))
}

fn may_be_saved() -> bool {
    crate::paths::data_dir(std::env::var_os("APPDATA")).is_ok_and(|dir| may_hold_keys(&dir))
}

/// The key kept under an owner with no slot of its own, such as a provider's. Empty when none is kept.
pub fn stored(app: &AppHandle, owner: &str) -> String {
    with_store(app, |store| store.get(owner, FIELD))
        .flatten()
        .unwrap_or_default()
}

/// Clears what the retired Telegram gateway left behind: its bot token and its settings file.
pub fn forget_telegram(app: &AppHandle) {
    with_store(app, |store| {
        if !store.fields("telegram:bot").is_empty() {
            let _ = store.delete("telegram:bot");
        }
    });
    if let Ok(dir) = crate::paths::data_dir(std::env::var_os("APPDATA")) {
        let _ = std::fs::remove_file(dir.join("telegram.json"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unreadable() -> Opened {
        Err(KeyError::File("held".to_owned()))
    }

    fn long_ago(opened: Opened) -> Option<Tried> {
        let at = Instant::now().checked_sub(TRY_AGAIN_AFTER)?;
        Some(Tried { opened, at })
    }

    fn working(dir: &std::path::Path) -> Opened {
        Keystore::open(dir, Ask::Never, |_: &str| {})
    }

    #[test]
    fn a_keystore_whose_file_was_held_opens_later() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut held = long_ago(unreadable());

        assert_eq!(opened(&mut held, || working(dir.path())).error(), None);
        assert_eq!(opened(&mut held, unreadable).error(), None);
    }

    #[test]
    fn a_keystore_that_never_opens_is_not_tried_for_every_key() {
        let mut held = None;
        let mut tries = 0;
        for _ in 0..20 {
            let tried = opened(&mut held, || {
                tries += 1;
                unreadable()
            });
            assert!(tried.error().is_some());
        }
        assert_eq!(tries, 1);
    }

    #[test]
    fn a_locked_keyring_is_not_asked_again_without_the_user() {
        let locked = KeyError::Keyring(draggy_storage::secrets::KeyringError::Locked);
        let mut held = long_ago(Err(locked.clone()));

        let tried = opened(&mut held, || panic!("it was asked"));

        assert_eq!(tried.error(), Some(locked));
    }
}
