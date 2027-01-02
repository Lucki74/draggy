//! Provider keys and other secrets at rest, kept by `draggy_storage::secrets` in Electron's `secrets.bin` layout.
//! The key comes from `Local State` under DPAPI on Windows, and from the machine id with `secrets.key` or the
//! system keyring elsewhere.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

use draggy_storage::secrets::keyring::Ask;
use draggy_storage::secrets::{
    KeyError, SecretStore, WindowsVault, key_file, load_or_create_key, lock_store,
};
use serde_json::{Map, Value};

/// Why the keystore could not save. Names the owner or field at most, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeystoreError(String);

impl fmt::Display for KeystoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeystoreError {}

/// The Windows keystore. Credentials are grouped by owner (a server id, or `search:brave`) and each owner
/// holds named fields. Dropping it wipes the AES key it holds.
pub struct Keystore {
    store: SecretStore<WindowsVault>,
    /// `secrets.bin`'s modified time and length as this store last read or wrote it, so a save by
    /// `draggy acp --setup` is seen.
    seen: Option<(Option<SystemTime>, u64)>,
    /// Owners whose entry is gone though their fields could not be removed. They read as having none.
    left_behind: BTreeSet<String>,
}

impl Keystore {
    /// Opens the store in `user_data`, creating its key on first use. `register` receives every stored value so
    /// the log scrubber can drop it. `ask` says whether a locked keyring may ask the user.
    pub fn open(
        user_data: &Path,
        ask: Ask,
        register: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<Self, KeyError> {
        let key = load_or_create_key(user_data, ask)?;
        Ok(Self::with_vault(
            user_data,
            WindowsVault::new(key),
            register,
        ))
    }

    /// Opens the store under the `secrets.key` key for the machine named `machine`.
    #[cfg_attr(not(test), allow(dead_code))]
    fn open_keyed(
        user_data: &Path,
        machine: &str,
        register: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<Self, KeyError> {
        let key = key_file::load_or_create_for(user_data, machine)?;
        Ok(Self::with_vault(
            user_data,
            WindowsVault::new(key),
            register,
        ))
    }

    fn with_vault(
        user_data: &Path,
        vault: WindowsVault,
        register: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        let store = SecretStore::new(user_data, vault).with_registrar(register);
        let mut keystore = Self {
            store,
            seen: None,
            left_behind: BTreeSet::new(),
        };
        keystore.seen = keystore.stamp();
        keystore
    }

    fn stamp(&self) -> Option<(Option<SystemTime>, u64)> {
        let metadata = fs::metadata(self.store.path()).ok()?;
        Some((metadata.modified().ok(), metadata.len()))
    }

    /// Drops the cache when another process rewrote the file since this store last touched it.
    fn refresh(&mut self) {
        let now = self.stamp();
        if now != self.seen {
            self.store.close();
            self.seen = now;
        }
    }

    /// Runs a change under the writers' lock on the file as it is now, so no other writer's save is lost. After a
    /// failed save the file is read again, so a key still in it is never shown as removed.
    fn write(
        &mut self,
        change: impl FnOnce(&mut SecretStore<WindowsVault>) -> bool,
        failed: impl FnOnce() -> String,
    ) -> Result<(), KeystoreError> {
        let folder = self.store.path().parent().unwrap_or(Path::new("."));
        let _lock = lock_store(folder)
            .map_err(|error| KeystoreError(format!("could not lock the keystore: {error}")))?;
        self.store.close();
        self.store
            .load_checked()
            .map_err(|error| KeystoreError(format!("could not read the keystore: {error}")))?;
        let written = change(&mut self.store);
        self.seen = self.stamp();
        if written {
            Ok(())
        } else {
            self.store.close();
            Err(KeystoreError(failed()))
        }
    }

    /// From now on `owner` reads as having no fields, until something new is saved under it.
    pub fn leave_behind(&mut self, owner: &str) {
        self.left_behind.insert(owner.to_owned());
    }

    pub fn available(&self) -> bool {
        self.store.available()
    }

    /// Reads the file unless it is read already. An error means that nothing is known about the saved values.
    pub fn read(&mut self) -> Result<(), KeystoreError> {
        self.refresh();
        self.store
            .load_checked()
            .map_err(|error| KeystoreError(format!("could not read the keystore: {error}")))
    }

    /// The value of `field` under `owner`, and `None` only when none is stored.
    pub fn saved(&mut self, owner: &str, field: &str) -> Result<Option<String>, KeystoreError> {
        let fields = self.saved_fields(owner)?;
        Ok(fields.get(field).and_then(Value::as_str).map(str::to_owned))
    }

    /// `saved`, for callers that change nothing when the keystore cannot be read.
    pub fn get(&mut self, owner: &str, field: &str) -> Option<String> {
        self.saved(owner, field).ok().flatten()
    }

    /// Stores `value` under `field`, keeping the owner's other fields. An empty value removes the field.
    pub fn set(&mut self, owner: &str, field: &str, value: &str) -> Result<(), KeystoreError> {
        let left_behind = self.left_behind.contains(owner);
        self.write(
            |store| {
                let mut fields = match store.get(owner) {
                    Value::Object(fields) if !left_behind => fields,
                    _ => Map::new(),
                };
                fields.insert(field.to_owned(), Value::String(value.to_owned()));
                store.set(owner, &fields)
            },
            || format!("could not save {owner}.{field}"),
        )?;
        self.left_behind.remove(owner);
        Ok(())
    }

    /// Forgets every field of `owner`. Returns an error only when the file could not be rewritten.
    pub fn delete(&mut self, owner: &str) -> Result<(), KeystoreError> {
        self.write(
            |store| store.remove(owner),
            || format!("could not remove {owner}"),
        )?;
        self.left_behind.remove(owner);
        Ok(())
    }

    /// Every field stored under `owner`, and empty only when none is.
    pub fn saved_fields(&mut self, owner: &str) -> Result<Map<String, Value>, KeystoreError> {
        self.read()?;
        Ok(match self.store.get(owner) {
            Value::Object(fields) if !self.left_behind.contains(owner) => fields,
            _ => Map::new(),
        })
    }

    /// `saved_fields`, for callers that change nothing when the keystore cannot be read.
    pub fn fields(&mut self, owner: &str) -> Map<String, Value> {
        self.saved_fields(owner).unwrap_or_default()
    }

    /// Replaces the fields of `owner`. With no fields left the owner is forgotten.
    pub fn replace(
        &mut self,
        owner: &str,
        fields: &Map<String, Value>,
    ) -> Result<(), KeystoreError> {
        if fields.is_empty() {
            return self.delete(owner);
        }
        self.write(
            |store| store.set(owner, fields),
            || format!("could not save {owner}"),
        )?;
        self.left_behind.remove(owner);
        Ok(())
    }

    /// The owners that hold at least one stored field, in file order.
    pub fn list_names(&mut self) -> Vec<String> {
        self.refresh();
        self.store.owners()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::{Arc, Mutex};

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use draggy_storage::secrets::dpapi;

    /// Made with Node's aes-256-gcm under the key 00..1f: `{"github":{"GITHUB_TOKEN":"ghp_test"}}`.
    const ELECTRON_SECRETS_BIN: &str = "7631300102030405060708090a0b0c7ec83dbc98fc85e46e981865575abe601701beaad826158b8365db43f6c629b1e197effd13c881570622b564422aa835a49c03ddee51";

    fn no_register() -> impl Fn(&str) + Send + Sync + 'static {
        |_: &str| {}
    }

    fn open(dir: &Path) -> Keystore {
        Keystore::open(dir, Ask::Never, no_register()).expect("open")
    }

    #[test]
    fn reads_a_store_and_local_state_written_in_the_electron_layout() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Local State wraps the 00..1f key with DPAPI, as Chromium writes it.
        let key: Vec<u8> = (0u8..32).collect();
        let mut wrapped = b"DPAPI".to_vec();
        wrapped.extend(dpapi::protect(&key).expect("protect"));
        let local = format!(
            r#"{{"os_crypt":{{"encrypted_key":"{}"}}}}"#,
            STANDARD.encode(wrapped)
        );
        fs::write(dir.path().join("Local State"), local).expect("local state");
        let bytes: Vec<u8> = (0..ELECTRON_SECRETS_BIN.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&ELECTRON_SECRETS_BIN[i..i + 2], 16).expect("hex"))
            .collect();
        fs::write(dir.path().join("secrets.bin"), bytes).expect("secrets.bin");

        let mut store = open(dir.path());

        assert_eq!(
            store.get("github", "GITHUB_TOKEN").as_deref(),
            Some("ghp_test")
        );
        assert_eq!(store.list_names(), vec!["github".to_string()]);
    }

    #[test]
    fn reads_back_what_it_was_given() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = open(dir.path());

        store
            .set("github", "GITHUB_TOKEN", "ghp_secret")
            .expect("set");

        assert_eq!(
            store.get("github", "GITHUB_TOKEN").as_deref(),
            Some("ghp_secret")
        );
    }

    #[test]
    fn does_not_leave_it_readable_on_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = open(dir.path());

        store
            .set("github", "GITHUB_TOKEN", "ghp_secret")
            .expect("set");

        let raw = fs::read(dir.path().join("secrets.bin")).expect("file");
        assert!(raw.starts_with(b"v10"));
        assert!(!String::from_utf8_lossy(&raw).contains("ghp_secret"));
    }

    #[test]
    fn survives_a_restart_and_keeps_other_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        {
            let mut store = open(dir.path());
            store
                .set("github", "GITHUB_TOKEN", "ghp_secret")
                .expect("set");
            store.set("github", "GITHUB_USER", "someone").expect("set");
        }

        let mut store = open(dir.path());
        assert_eq!(
            store.get("github", "GITHUB_TOKEN").as_deref(),
            Some("ghp_secret")
        );
        assert_eq!(
            store.get("github", "GITHUB_USER").as_deref(),
            Some("someone")
        );
    }

    #[test]
    fn drops_a_field_that_was_emptied_and_an_owner_left_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = open(dir.path());
        store
            .set("github", "GITHUB_TOKEN", "ghp_secret")
            .expect("set");

        store.set("github", "GITHUB_TOKEN", "").expect("clear");

        assert_eq!(store.get("github", "GITHUB_TOKEN"), None);
        assert!(store.list_names().is_empty());
    }

    #[test]
    fn forgets_a_deleted_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = open(dir.path());
        store.set("github", "GITHUB_TOKEN", "x").expect("set");
        store.set("gitlab", "GITLAB_TOKEN", "y").expect("set");

        store.delete("github").expect("delete");

        assert_eq!(store.get("github", "GITHUB_TOKEN"), None);
        assert_eq!(store.get("gitlab", "GITLAB_TOKEN").as_deref(), Some("y"));
    }

    #[test]
    fn registers_each_stored_value_with_the_scrubber() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&seen);
        let mut store = Keystore::open(dir.path(), Ask::Never, move |value: &str| {
            sink.lock().expect("lock").push(value.to_owned());
        })
        .expect("open");

        store
            .set("github", "GITHUB_TOKEN", "ghp_secret")
            .expect("set");

        assert!(seen.lock().expect("lock").iter().any(|v| v == "ghp_secret"));
    }
}

#[cfg(test)]
mod file_key_tests {
    use std::io;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use draggy_storage::held::Files;

    use super::*;

    /// Files another program holds for this many reads, then renames. `usize::MAX` never lets one through.
    #[derive(Clone, Default)]
    struct Held(Arc<AtomicUsize>, Arc<AtomicUsize>);

    fn call(left: &AtomicUsize) -> io::Result<()> {
        match left.load(Ordering::SeqCst) {
            0 => return Ok(()),
            usize::MAX => {}
            count => left.store(count - 1, Ordering::SeqCst),
        }
        Err(io::ErrorKind::PermissionDenied.into())
    }

    impl Files for Held {
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            call(&self.0)?;
            fs::read(path)
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            call(&self.1)?;
            fs::rename(from, to)
        }

        fn held(&self, error: &io::Error) -> bool {
            error.kind() == io::ErrorKind::PermissionDenied
        }
    }

    /// A keystore on a folder where one key is saved, not read yet.
    fn with_a_saved_key(files: &Held) -> (tempfile::TempDir, PathBuf, Keystore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let open = || Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
        open()
            .set("openai", "apiKey", "sk-test-value")
            .expect("set");
        let mut store = open();
        store.store = store.store.with_files(files.clone());
        let path = dir.path().join("secrets.bin");
        (dir, path, store)
    }

    #[test]
    fn a_key_whose_read_fails_once_is_still_found() {
        let files = Held::default();
        let (_dir, _, mut store) = with_a_saved_key(&files);
        files.0.store(1, Ordering::SeqCst);

        let saved = store.saved("openai", "apiKey");

        assert_eq!(saved, Ok(Some("sk-test-value".to_owned())));
        assert_eq!(store.saved("mistral", "apiKey"), Ok(None));
    }

    #[test]
    fn a_key_that_cannot_be_read_is_not_a_missing_key() {
        let files = Held::default();
        let (_dir, path, mut store) = with_a_saved_key(&files);
        let before = fs::read(&path).expect("file");
        files.0.store(usize::MAX, Ordering::SeqCst);

        assert!(store.saved("openai", "apiKey").is_err());
        assert!(store.saved_fields("openai").is_err());
        assert!(store.set("openai", "apiKey", "sk-new").is_err());
        assert_eq!(fs::read(&path).expect("file"), before);

        files.0.store(0, Ordering::SeqCst);
        assert_eq!(
            store.get("openai", "apiKey").as_deref(),
            Some("sk-test-value")
        );
    }

    /// What the API server does at the start, on key files that are held for longer than one read waits.
    #[tokio::test(start_paused = true)]
    async fn a_key_held_at_the_start_is_found_by_a_later_try() {
        use crate::ipc::again::{Changes, Start, tries};
        use std::sync::Mutex;

        let files = Held::default();
        let (_dir, path, mut store) = with_a_saved_key(&files);
        let before = fs::read(&path).expect("file");
        files.0.store(9, Ordering::SeqCst);
        assert!(store.saved("openai", "apiKey").is_err());
        let found = Arc::new(Mutex::new(Vec::new()));

        let (seen, store) = (Arc::clone(&found), Mutex::new(store));
        let changes = Changes::new();
        tries(&changes, changes.note(), move || {
            let read = store.lock().expect("store").saved("openai", "apiKey");
            seen.lock().expect("seen").push(read.clone().ok().flatten());
            read.map_or(Start::Unread, |_| Start::Settled)
        })
        .await;

        let found = found.lock().expect("found");
        assert_eq!(*found, [None, None, Some("sk-test-value".to_owned())]);
        assert_eq!(fs::read(&path).expect("file"), before);
    }

    #[test]
    fn a_key_left_behind_is_given_to_nobody_and_a_new_one_takes_its_place() {
        let files = Held::default();
        let (_dir, _, mut store) = with_a_saved_key(&files);
        files.1.store(usize::MAX, Ordering::SeqCst);
        assert!(store.delete("openai").is_err());

        store.leave_behind("openai");

        assert_eq!(store.get("openai", "apiKey"), None);
        assert!(store.fields("openai").is_empty());
        assert!(store.set("openai", "other", "new").is_err());
        assert_eq!(store.get("openai", "apiKey"), None);

        files.1.store(0, Ordering::SeqCst);
        store.set("openai", "other", "new").expect("set");
        assert_eq!(store.get("openai", "other").as_deref(), Some("new"));
        assert_eq!(store.get("openai", "apiKey"), None);
    }

    #[test]
    fn a_key_that_could_not_be_removed_is_not_shown_as_removed() {
        let files = Held::default();
        let (_dir, _, mut store) = with_a_saved_key(&files);
        files.1.store(usize::MAX, Ordering::SeqCst);

        assert!(store.delete("openai").is_err());
        assert!(store.set("openai", "apiKey", "").is_err());
        assert_eq!(
            store.get("openai", "apiKey").as_deref(),
            Some("sk-test-value")
        );

        files.1.store(1, Ordering::SeqCst);
        assert_eq!(store.delete("openai"), Ok(()));
        assert_eq!(store.get("openai", "apiKey"), None);
    }

    #[test]
    fn keeps_keys_across_a_restart_without_a_system_keystore() {
        let dir = tempfile::tempdir().expect("tempdir");
        {
            let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
            store.set("openai", "apiKey", "sk-test-value").expect("set");
        }
        let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("reopen");
        assert_eq!(
            store.get("openai", "apiKey").as_deref(),
            Some("sk-test-value")
        );
        let raw = std::fs::read(dir.path().join("secrets.bin")).expect("file");
        assert!(!String::from_utf8_lossy(&raw).contains("sk-test-value"));
    }

    #[test]
    fn another_machine_cannot_read_the_keys() {
        let dir = tempfile::tempdir().expect("tempdir");
        {
            let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
            store.set("openai", "apiKey", "sk-test-value").expect("set");
        }
        let mut store = Keystore::open_keyed(dir.path(), "mac-2", |_: &str| {}).expect("reopen");
        assert_eq!(store.get("openai", "apiKey"), None);
    }

    /// A store that is there but cannot be read, here a link to a folder, fails the save and stays as it was.
    #[cfg(unix)]
    #[test]
    fn a_save_over_a_store_it_cannot_read_fails_and_leaves_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
        let target = dir.path().join("elsewhere");
        std::fs::create_dir(&target).expect("target");
        std::os::unix::fs::symlink(&target, dir.path().join("secrets.bin")).expect("link");
        let error = store
            .set("openai", "apiKey", "sk-test-value")
            .expect_err("refused");
        assert!(error.0.contains("could not read"), "{error}");
        let link = std::fs::symlink_metadata(dir.path().join("secrets.bin")).expect("store");
        assert!(link.file_type().is_symlink());
    }

    /// What `draggy acp --setup` does: one field saved through the shared lock, from another handle.
    fn save_from_setup(dir: &Path, owner: &str, value: &str) {
        let key = key_file::load_or_create_for(dir, "mac-1").expect("key");
        draggy_storage::secrets::set_saved_field_with_vault(
            dir,
            WindowsVault::new(key),
            owner,
            "apiKey",
            value,
        )
        .expect("saved");
    }

    #[test]
    fn an_open_keystore_sees_a_key_setup_saved_at_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
        store.set("github", "token", "ghp-first").expect("set");
        assert_eq!(store.get("provider:openai", "apiKey"), None);

        save_from_setup(dir.path(), "provider:openai", "sk-from-setup");

        assert_eq!(
            store.get("provider:openai", "apiKey").as_deref(),
            Some("sk-from-setup")
        );
        assert_eq!(store.list_names(), ["github", "provider:openai"]);
        assert_eq!(
            store.fields("provider:openai")["apiKey"],
            Value::String("sk-from-setup".to_owned())
        );
    }

    #[test]
    fn app_and_setup_saves_in_turn_lose_no_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
        store.set("github", "token", "ghp-first").expect("set");
        save_from_setup(dir.path(), "provider:openai", "sk-from-setup");
        store.set("gitlab", "token", "glpat-second").expect("set");
        save_from_setup(dir.path(), "provider:anthropic", "sk-ant-setup");
        store.delete("github").expect("delete");
        let mut fields = Map::new();
        fields.insert("apiKey".to_owned(), Value::String("sk-mistral".to_owned()));
        store.replace("provider:mistral", &fields).expect("replace");

        let mut fresh = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("reopen");
        assert_eq!(
            fresh.list_names(),
            [
                "provider:openai",
                "gitlab",
                "provider:anthropic",
                "provider:mistral"
            ]
        );
        assert_eq!(
            fresh.get("provider:openai", "apiKey").as_deref(),
            Some("sk-from-setup")
        );
    }

    #[test]
    fn app_and_setup_saving_at_the_same_time_lose_no_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().to_path_buf();
        let setup = std::thread::spawn(move || {
            for round in 0..20 {
                save_from_setup(&folder, &format!("provider:setup{round}"), "sk-setup-key");
            }
        });
        let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
        for round in 0..20 {
            store
                .set(&format!("app{round}"), "token", "app-token-value")
                .expect("set");
        }
        setup.join().expect("setup thread");

        let mut fresh = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("reopen");
        for round in 0..20 {
            assert!(
                fresh.get(&format!("app{round}"), "token").is_some(),
                "app{round}"
            );
            assert!(
                fresh
                    .get(&format!("provider:setup{round}"), "apiKey")
                    .is_some(),
                "setup{round}"
            );
        }
    }

    #[test]
    fn a_read_only_open_reads_what_the_keystore_saved_and_writes_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        {
            let mut store = Keystore::open_keyed(dir.path(), "mac-1", |_: &str| {}).expect("open");
            store.set("openai", "apiKey", "sk-test-value").expect("set");
        }
        let before = std::fs::read(dir.path().join("secrets.bin")).expect("file");

        let key = key_file::load_for(dir.path(), "mac-1").expect("key");
        let keys = draggy_storage::secrets::read_saved_keys(dir.path(), WindowsVault::new(key))
            .expect("read");

        assert_eq!(
            keys.field("openai", "apiKey").as_deref(),
            Some("sk-test-value")
        );
        let after = std::fs::read(dir.path().join("secrets.bin")).expect("file");
        assert_eq!(after, before);
    }
}
