//! Keys for the search sources, kept in the keystore. The renderer only
//! writes a key and reads back whether one is set.

mod later;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use draggy_diagnostics::Diagnostics;
use draggy_storage::Storage;
use draggy_storage::held::without_waiting;
use draggy_storage::secrets::keyring::Ask;
use draggy_storage::secrets::{KeyError, KeyringError, may_hold_keys};
use serde_json::{Map, Value, json};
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
/// Said when a key that was to be removed is still stored.
const NOT_REMOVED: &str = draggy_providers::registry::KEY_NOT_REMOVED;
/// The same, with what the person can do about their keyring.
const NOT_REMOVED_LOCKED: &str = "Unlock your keyring, then try again.";
const NOT_REMOVED_UNREACHABLE: &str =
    "The system keyring does not answer, so Draggy can't open your saved keys.";
const NOT_REMOVED_MISSING: &str = "The system keyring no longer has the key to your saved keys. Restore the keyring, or see Privacy in the docs to start over.";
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

    /// The key kept for this run, as it is newer, else the stored one. Empty when neither is set.
    pub fn key(&self, app: &AppHandle) -> String {
        self.saved(app).unwrap_or_default()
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

    /// Write-only. An empty value removes the key, and one that could not be removed is an error. `kept` says whether
    /// it survives a restart.
    pub fn set(&self, app: &AppHandle, value: &str) -> Value {
        let key = value.trim();
        if key.is_empty() {
            open_for_removal(app);
        }
        // Held until the end, so that two changes at once cannot save the older one last.
        let mut this_run = self.this_run.lock().unwrap_or_else(PoisonError::into_inner);
        let saved = if key.is_empty() {
            forget(app, self.owner)
        } else {
            self.save(app, key)
        };
        let (done, mut answer) = settle(&mut this_run, key, saved);
        if answer["success"] == json!(false) {
            answer["error"] = json!(not_removed(app));
        }
        let diag = diag(app);
        let data =
            Some(json!({ "owner": self.owner, "keystore": with_store(app, |_| ()).is_some() }));
        if saved {
            diag.info("settings.secrets", done, data);
        } else {
            diag.warn("settings.secrets", done, data);
        }
        answer
    }

    fn save(&self, app: &AppHandle, key: &str) -> bool {
        with_store(app, |store| store.set(self.owner, FIELD, key).is_ok()).unwrap_or(false)
    }

    /// Whether the key would be lost on quitting. Tries to save it once more first.
    pub fn is_unsaved(&self, app: &AppHandle) -> bool {
        let mut this_run = self.this_run.lock().unwrap_or_else(PoisonError::into_inner);
        if !this_run.is_empty() && without_waiting(|| self.save(app, &this_run)) {
            this_run.clear();
        }
        !this_run.is_empty()
    }

    /// Whether a key is set and whether a keystore is open. Nothing of the key itself.
    pub fn status(&self, app: &AppHandle) -> Value {
        json!({
            "hasKey": !self.key(app).is_empty(),
            "keystore": with_store(app, |_| ()).is_some(),
        })
    }
}

/// Keeps for this run what could not be saved. Gives back the log's words and the answer.
fn settle(this_run: &mut String, key: &str, saved: bool) -> (&'static str, Value) {
    this_run.clear();
    match (key.is_empty(), saved) {
        (true, true) => ("key removed", json!({ "success": true, "kept": true })),
        (false, true) => ("key saved", json!({ "success": true, "kept": true })),
        (true, false) => (
            "key not removed",
            json!({ "success": false, "kept": false, "error": NOT_REMOVED }),
        ),
        (false, false) => {
            key.clone_into(this_run);
            (
                "key kept for this run only",
                json!({ "success": true, "kept": false }),
            )
        }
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
        .map(|mut store| {
            // Before anything reads from it, so that no entry is given a key of one that was removed.
            if let Some(db) = app.state::<AppState>().storage.handle() {
                forget_noted(&db, &mut store);
            }
            store
        })
}

fn forget_noted(db: &Storage, store: &mut Keystore) {
    later::forget_noted(db, |owner| {
        let gone = store.delete(owner).is_ok();
        if !gone {
            store.leave_behind(owner);
        }
        gone
    });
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
    let fields = saved_fields(app, owner)?;
    let key = fields.get(FIELD).and_then(Value::as_str);
    Ok(key.filter(|key| !key.is_empty()).map(str::to_owned))
}

/// Everything kept under an owner, with an error when there may be something that could not be read.
pub fn saved_fields(app: &AppHandle, owner: &str) -> Result<Map<String, Value>, String> {
    match with_store(app, |store| store.saved_fields(owner)) {
        Some(answer) => answer.map_err(|_| UNREAD.to_owned()),
        // Nothing can be lost where nothing was ever saved.
        None if !may_be_saved() => Ok(Map::new()),
        None => Err(UNREAD.to_owned()),
    }
}

/// Forgets everything kept under an owner. False when some of it may still be stored.
pub fn forget(app: &AppHandle, owner: &str) -> bool {
    with_store(app, |store| store.delete(owner).is_ok()).unwrap_or_else(|| !may_be_saved())
}

/// Opens the keystore for a removal the person asked for, so their keyring may ask them to unlock it.
pub fn open_for_removal(app: &AppHandle) {
    if may_be_saved() {
        off_the_workers(|| crate::ipc::keyring::open_again(app));
    }
}

/// Why a key could not be removed, and what the person can do about it.
pub fn not_removed(app: &AppHandle) -> &'static str {
    why_not_removed(problem(app).as_ref())
}

fn why_not_removed(closed: Option<&KeyError>) -> &'static str {
    match closed {
        Some(KeyError::Keyring(KeyringError::Locked)) => NOT_REMOVED_LOCKED,
        Some(KeyError::Keyring(KeyringError::Unreachable(_))) => NOT_REMOVED_UNREACHABLE,
        Some(KeyError::Keyring(KeyringError::NoEntry | KeyringError::WrongKey)) => {
            NOT_REMOVED_MISSING
        }
        Some(KeyError::File(_)) | None => NOT_REMOVED,
    }
}

/// Notes keys that could not be removed, to forget them once the keystore opens. Until then nobody is given them.
/// False when the note was not saved.
pub fn forget_later(app: &AppHandle, owner: &str) -> bool {
    let db = app.state::<AppState>().storage.handle();
    let noted = db.is_some_and(|db| later::note(&db, owner));
    if noted {
        with_store(app, |store| store.leave_behind(owner));
    }
    diag(app).warn(
        "settings.secrets",
        "an old key is still stored, to be removed later",
        Some(json!({ "owner": owner, "noted": noted })),
    );
    noted
}

/// Saves something new under an owner, also one whose old key was still to be forgotten.
pub fn save_under(app: &AppHandle, owner: &str, save: impl FnOnce(&mut Keystore) -> bool) -> bool {
    with_store(app, |store| {
        let db = app.state::<AppState>().storage.handle();
        match db {
            Some(db) => later::save_over(&db, owner, || save(store)),
            None => save(store),
        }
    })
    .unwrap_or(false)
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
    fn a_key_that_could_not_be_removed_is_an_error_and_a_new_one_lasts_for_this_run() {
        let mut this_run = "sk-old".to_owned();

        let (_, answer) = settle(&mut this_run, "sk-new", false);
        assert_eq!(answer, json!({ "success": true, "kept": false }));
        assert_eq!(this_run, "sk-new");

        let (_, answer) = settle(&mut this_run, "", false);
        assert_eq!(answer["success"], json!(false));
        assert_eq!(answer["error"], json!(NOT_REMOVED));
        assert_eq!(this_run, "");

        let (_, answer) = settle(&mut this_run, "", true);
        assert_eq!(answer, json!({ "success": true, "kept": true }));
    }

    #[test]
    fn a_key_left_behind_is_never_given_to_a_later_entry_of_that_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Storage::open(dir.path()).expect("open");
        let open = || working(dir.path()).unwrap_or_else(|error| panic!("{error}"));
        let mut store = open();
        for owner in ["local-files", "local-notes"] {
            store.set(owner, "TOKEN", "old").expect("saved");
        }
        assert!(later::note(&db, "local-files"));

        let mut opened = open();
        forget_noted(&db, &mut opened);

        assert!(opened.fields("local-files").is_empty());
        assert_eq!(opened.fields("local-notes")["TOKEN"], json!("old"));
        // One saved under that name from now on stays.
        opened.set("local-files", "TOKEN", "new").expect("saved");
        forget_noted(&db, &mut opened);
        assert_eq!(opened.fields("local-files")["TOKEN"], json!("new"));
    }

    #[test]
    fn a_removal_that_failed_says_what_to_do_about_the_keyring() {
        let keyring = |error| why_not_removed(Some(&KeyError::Keyring(error)));

        assert_eq!(keyring(KeyringError::Locked), NOT_REMOVED_LOCKED);
        assert_eq!(keyring(KeyringError::NoEntry), NOT_REMOVED_MISSING);
        assert_eq!(keyring(KeyringError::WrongKey), NOT_REMOVED_MISSING);
        let silent = KeyringError::Unreachable("no answer".to_owned());
        assert_eq!(keyring(silent), NOT_REMOVED_UNREACHABLE);
        let held = KeyError::File("held".to_owned());
        assert_eq!(why_not_removed(Some(&held)), NOT_REMOVED);
        assert_eq!(why_not_removed(None), NOT_REMOVED);
    }

    #[test]
    fn a_locked_keyring_is_not_asked_again_without_the_user() {
        let locked = KeyError::Keyring(draggy_storage::secrets::KeyringError::Locked);
        let mut held = long_ago(Err(locked.clone()));

        let tried = opened(&mut held, || panic!("it was asked"));

        assert_eq!(tried.error(), Some(locked));
    }
}
