//! What the catalog asks about the user's providers at start, before the keystore may be open.

use std::collections::HashMap;

use draggy_providers::catalog::Catalog;
use draggy_providers::registry::{Keystore, KvStore, Registry, Unread};
use serde_json::json;

struct Records(HashMap<String, String>);

impl KvStore for Records {
    fn get(&self, key: &str) -> Result<Option<String>, Unread> {
        Ok(self.0.get(key).cloned())
    }

    fn set(&mut self, key: &str, value: &str) -> bool {
        self.0.insert(key.to_owned(), value.to_owned());
        true
    }
}

/// A keystore that must not be asked: at start it can take seconds to answer.
struct Asleep;

impl Keystore for Asleep {
    fn available(&self) -> bool {
        panic!("the keystore was asked");
    }

    fn get(&self, _owner: &str) -> Option<String> {
        panic!("the keystore was asked");
    }

    fn set(&mut self, _owner: &str, _key: Option<&str>) -> bool {
        panic!("the keystore was asked");
    }

    fn remove(&mut self, _owner: &str) -> bool {
        panic!("the keystore was asked");
    }
}

#[test]
fn the_uses_of_the_providers_need_no_key() {
    let saved = json!({ "instances": [
        { "id": "a", "type": "openai", "label": "", "enabled": true, "pinnedModels": [] },
        { "id": "b", "type": "ollama", "label": "", "enabled": false, "pinnedModels": [] },
    ] });
    let records = Records(HashMap::from([("providers".to_owned(), saved.to_string())]));

    let uses = Registry::new(records, Asleep, Catalog::bundled()).uses();

    let seen: Vec<_> = uses
        .iter()
        .map(|one| (one.provider_type.as_str(), one.kind.as_str(), one.enabled))
        .collect();
    assert_eq!(
        seen,
        [("openai", "cloud", true), ("ollama", "local", false)]
    );
}
