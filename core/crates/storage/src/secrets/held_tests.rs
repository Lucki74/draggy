//! The store while another program holds `secrets.bin`: for one call, and for good.

use serde_json::json;
use zeroize::Zeroizing;

use super::*;
use crate::held::testing::HeldFiles;

/// A folder with two saved keys, and a store on it whose files can be held.
struct Home {
    dir: tempfile::TempDir,
    files: HeldFiles,
}

impl Home {
    fn new() -> Self {
        let home = Self {
            dir: tempfile::tempdir().expect("tempdir"),
            files: HeldFiles::default(),
        };
        let mut store = home.store();
        assert!(store.set("openai", &key("sk-openai")));
        assert!(store.set("mistral", &key("sk-mistral")));
        home.files.tries();
        home
    }

    fn store(&self) -> SecretStore<WindowsVault> {
        SecretStore::new(self.dir.path(), WindowsVault::new(Zeroizing::new([7; 32])))
            .with_files(self.files.clone())
    }

    /// What a later start finds.
    fn saved(&self) -> Value {
        self.files.hold_reads(0);
        let mut store = self.store();
        let owners = store.owners();
        owners
            .iter()
            .map(|owner| (owner.clone(), store.get(owner)["apiKey"].clone()))
            .collect::<Map<_, _>>()
            .into()
    }

    fn names(&self) -> Vec<std::ffi::OsString> {
        fs::read_dir(self.dir.path())
            .expect("folder")
            .flatten()
            .map(|entry| entry.file_name())
            .collect()
    }
}

fn key(value: &str) -> Map<String, Value> {
    Map::from_iter([("apiKey".to_owned(), Value::from(value))])
}

#[test]
fn a_read_that_fails_once_is_tried_again() {
    let home = Home::new();
    home.files.hold_reads(1);
    let mut store = home.store();

    assert!(store.load_checked().is_ok());

    assert_eq!(store.get("openai")["apiKey"], "sk-openai");
    assert_eq!(home.files.tries(), 2);
}

#[test]
fn a_read_that_never_works_is_an_error_and_is_not_remembered() {
    let home = Home::new();
    home.files.hold_reads(usize::MAX);
    let mut store = home.store();

    assert!(store.load_checked().is_err());
    assert_eq!(store.get("openai"), json!({}));

    home.files.hold_reads(0);
    assert_eq!(store.get("openai")["apiKey"], "sk-openai");
}

/// A page that shows every key would otherwise wait again for each one.
#[test]
fn after_a_full_wait_the_next_reads_try_once_until_the_file_opens() {
    let home = Home::new();
    home.files.hold_reads(usize::MAX);
    let mut store = home.store();

    assert!(store.load_checked().is_err());
    assert!(home.files.tries() > 1);
    assert!(store.load_checked().is_err());
    assert_eq!(home.files.tries(), 1);

    home.files.hold_reads(0);
    assert!(store.load_checked().is_ok());
    store.close();
    home.files.hold_reads(1);
    assert!(store.load_checked().is_ok());
}

#[test]
fn nothing_is_saved_over_keys_that_could_not_be_read() {
    let home = Home::new();
    home.files.hold_reads(usize::MAX);
    let mut store = home.store();

    assert!(!store.set("openai", &key("sk-new")));
    assert!(!store.remove("mistral"));

    assert_eq!(
        home.saved(),
        json!({ "openai": "sk-openai", "mistral": "sk-mistral" })
    );
}

#[test]
fn a_replace_that_fails_once_is_tried_again() {
    let home = Home::new();
    home.files.hold_renames(1);

    assert!(home.store().set("openai", &key("sk-new")));

    assert_eq!(
        home.saved(),
        json!({ "openai": "sk-new", "mistral": "sk-mistral" })
    );
}

#[test]
fn a_replace_that_never_works_is_an_error_and_leaves_the_file_as_it_was() {
    let home = Home::new();
    home.files.hold_renames(usize::MAX);

    assert!(!home.store().set("openai", &key("sk-new")));

    assert_eq!(home.names(), [STORE_FILE]);
    assert_eq!(
        home.saved(),
        json!({ "openai": "sk-openai", "mistral": "sk-mistral" })
    );
}
