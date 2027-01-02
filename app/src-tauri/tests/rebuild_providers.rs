//! A rebuilt database keeps the providers the user added. Their keys live in the keystore, outside the database,
//! so a rescued provider finds its key again and a turn can be routed to it.

use std::collections::BTreeMap;
use std::sync::Arc;

use draggy_providers::catalog::Catalog;
use draggy_providers::registry::{AddArgs, Keystore, KvStore, Patch, Registry, Unread};
use draggy_storage::Storage;

/// The app's provider records, kept in the database's settings table.
struct Records(Arc<Storage>);

impl KvStore for Records {
    fn get(&self, key: &str) -> Result<Option<String>, Unread> {
        self.0.get_value(key).map_err(|_| Unread)
    }

    fn set(&mut self, key: &str, value: &str) -> bool {
        self.0.set_value(key, value).is_ok()
    }
}

/// The keystore, which a rebuild of the database does not touch.
#[derive(Clone, Default)]
struct Keys(Arc<std::sync::Mutex<BTreeMap<String, String>>>);

impl Keystore for Keys {
    fn available(&self) -> bool {
        true
    }

    fn get(&self, owner: &str) -> Option<String> {
        self.0.lock().unwrap().get(owner).cloned()
    }

    fn set(&mut self, owner: &str, key: Option<&str>) -> bool {
        let mut keys = self.0.lock().unwrap();
        match key {
            Some(key) => keys.insert(owner.to_owned(), key.to_owned()),
            None => keys.remove(owner),
        };
        true
    }

    fn remove(&mut self, owner: &str) -> bool {
        self.0.lock().unwrap().remove(owner);
        true
    }
}

#[test]
fn a_rebuild_keeps_the_providers_and_a_turn_finds_its_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let keys = Keys::default();
    let id = {
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let mut registry = Registry::new(Records(storage), keys.clone(), Catalog::bundled());
        let added = registry
            .add(AddArgs {
                provider_type: "openai".to_owned(),
                label: None,
                base_url: None,
                headers: None,
            })
            .expect("a provider");
        registry
            .set_key(&added.id, "test-only-key")
            .expect("its key");
        let on = Patch {
            enabled: Some(true),
            ..Patch::default()
        };
        registry.update(&added.id, on).expect("turned on");
        added.id
    };
    rusqlite::Connection::open(dir.path().join("draggy.db"))
        .expect("open file")
        .execute_batch("DROP TABLE message_search_data")
        .expect("break the search index");

    let storage = Arc::new(Storage::open(dir.path()).expect("open rebuilds"));
    assert!(storage.set_aside().is_some(), "it was rebuilt");
    let registry = Registry::new(Records(storage), keys, Catalog::bundled());

    // What a turn checks before it is sent: an enabled provider with its key.
    let connection = registry
        .connection_for(&id)
        .expect("the provider is set up");
    assert!(connection.instance.enabled);
    assert!(
        connection.api_key == "test-only-key",
        "the key was not found again"
    );
}
