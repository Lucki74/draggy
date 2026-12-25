//! Opening the saved keys for reading only: what it reads, and that it creates, rewrites or moves no file.
//! The shared fixtures run through the same read in `secrets.rs`.

use std::fs;
use std::path::Path;

use draggy_storage::secrets::{
    ReadOnlyError, SecretStore, WindowsVault, key_file, open_saved_keys, read_saved_keys,
};
use serde_json::{Map, Value, json};

const STORE: &str = "secrets.bin";
const KEY_FILE: &str = if cfg!(windows) {
    "Local State"
} else {
    "secrets.key"
};

fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
        .expect("folder")
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, fs::read(entry.path()).expect("file"))
        })
        .collect();
    files.sort();
    files
}

fn fields(pairs: Value) -> Map<String, Value> {
    pairs.as_object().cloned().unwrap_or_default()
}

/// Saves `openai.apiKey` as the app's keystore does on macOS and Linux, under the machine named `machine`.
fn save_as_the_app(dir: &Path, machine: &str) {
    let key = key_file::load_or_create_for(dir, machine).expect("key");
    let mut store = SecretStore::new(dir, WindowsVault::new(key));
    assert!(store.set("openai", &fields(json!({"apiKey": "sk-test-value"}))));
}

#[test]
fn an_empty_folder_stays_empty_and_the_error_names_the_store() {
    let dir = tempfile::tempdir().expect("tempdir");

    let error = open_saved_keys(dir.path()).err().expect("refused");

    assert_eq!(error, ReadOnlyError::Missing(dir.path().join(STORE)));
    assert!(error.to_string().contains(STORE));
    assert!(listing(dir.path()).is_empty());
}

#[test]
fn a_missing_data_folder_is_not_created() {
    let root = tempfile::tempdir().expect("tempdir");
    let data = root.path().join("Draggy");

    let error = open_saved_keys(&data).err().expect("refused");

    assert_eq!(error, ReadOnlyError::Missing(data.join(STORE)));
    assert!(!data.exists());
}

#[test]
fn a_store_without_its_key_names_the_key_file_and_creates_none() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join(STORE), b"v10 sealed bytes").expect("store");
    let before = listing(dir.path());

    let error = open_saved_keys(dir.path()).err().expect("refused");

    assert_eq!(error, ReadOnlyError::Missing(dir.path().join(KEY_FILE)));
    assert_eq!(listing(dir.path()), before);
}

#[test]
fn reads_what_the_app_keystore_saved_without_touching_a_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    save_as_the_app(dir.path(), "machine-a");
    let before = listing(dir.path());

    let key = key_file::load_for(dir.path(), "machine-a").expect("key");
    let keys = read_saved_keys(dir.path(), WindowsVault::new(key)).expect("read");

    assert_eq!(
        keys.field("openai", "apiKey").as_deref(),
        Some("sk-test-value")
    );
    assert_eq!(keys.owners(), vec!["openai".to_string()]);
    assert_eq!(listing(dir.path()), before);
}

#[test]
fn a_store_from_another_machine_is_refused_and_left_in_place() {
    let dir = tempfile::tempdir().expect("tempdir");
    save_as_the_app(dir.path(), "machine-a");
    let before = listing(dir.path());

    let key = key_file::load_for(dir.path(), "machine-b").expect("key");
    let error = read_saved_keys(dir.path(), WindowsVault::new(key))
        .err()
        .expect("refused");

    let ReadOnlyError::Unreadable { path, .. } = &error else {
        panic!("expected an unreadable store, got {error}");
    };
    assert_eq!(path, &dir.path().join(STORE));
    assert_eq!(listing(dir.path()), before);
}

#[test]
fn a_damaged_key_file_is_named_and_left_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("secrets.key"), b"short").expect("key file");

    let error = key_file::load_for(dir.path(), "machine-a").expect_err("refused");

    let ReadOnlyError::Unreadable { path, .. } = &error else {
        panic!("expected an unreadable key file, got {error}");
    };
    assert_eq!(path, &dir.path().join("secrets.key"));
    assert_eq!(
        fs::read(dir.path().join("secrets.key")).expect("read"),
        b"short"
    );
}

/// The full path on systems where the key needs no machine id the test cannot fake.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn opens_what_the_platform_keystore_saved() {
    let dir = tempfile::tempdir().expect("tempdir");
    let key = draggy_storage::secrets::load_or_create_key(
        dir.path(),
        draggy_storage::secrets::keyring::Ask::Never,
    )
    .expect("key");
    let mut store = SecretStore::new(dir.path(), WindowsVault::new(key));
    assert!(store.set("openai", &fields(json!({"apiKey": "sk-test-value"}))));
    let before = listing(dir.path());

    let keys = open_saved_keys(dir.path()).expect("read");

    assert_eq!(
        keys.field("openai", "apiKey").as_deref(),
        Some("sk-test-value")
    );
    assert_eq!(listing(dir.path()), before);
}

#[cfg(windows)]
mod electron_layout {
    use super::*;

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use draggy_storage::secrets::dpapi;

    /// Made with Node's aes-256-gcm under the key 00..1f: `{"github":{"GITHUB_TOKEN":"ghp_test"}}`.
    const ELECTRON_SECRETS_BIN: &str = "7631300102030405060708090a0b0c7ec83dbc98fc85e46e981865575abe601701beaad826158b8365db43f6c629b1e197effd13c881570622b564422aa835a49c03ddee51";

    fn electron_store(dir: &Path) {
        let bytes: Vec<u8> = (0..ELECTRON_SECRETS_BIN.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&ELECTRON_SECRETS_BIN[i..i + 2], 16).expect("hex"))
            .collect();
        fs::write(dir.join(STORE), bytes).expect("secrets.bin");
    }

    #[test]
    fn reads_a_store_and_local_state_written_by_electron() {
        let dir = tempfile::tempdir().expect("tempdir");
        let key: Vec<u8> = (0u8..32).collect();
        let mut wrapped = b"DPAPI".to_vec();
        wrapped.extend(dpapi::protect(&key).expect("protect"));
        let local = format!(
            r#"{{"os_crypt":{{"encrypted_key":"{}"}}}}"#,
            STANDARD.encode(wrapped)
        );
        fs::write(dir.path().join(KEY_FILE), local).expect("local state");
        electron_store(dir.path());
        let before = listing(dir.path());

        let keys = open_saved_keys(dir.path()).expect("read");

        assert_eq!(
            keys.field("github", "GITHUB_TOKEN").as_deref(),
            Some("ghp_test")
        );
        assert_eq!(listing(dir.path()), before);
    }

    #[test]
    fn local_state_without_a_key_is_named_and_not_given_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join(KEY_FILE), r#"{"browser":{}}"#).expect("local state");
        electron_store(dir.path());
        let before = listing(dir.path());

        let error = open_saved_keys(dir.path()).err().expect("refused");

        let ReadOnlyError::Unreadable { path, .. } = &error else {
            panic!("expected an unreadable Local State, got {error}");
        };
        assert_eq!(path, &dir.path().join(KEY_FILE));
        assert_eq!(listing(dir.path()), before);
    }
}
