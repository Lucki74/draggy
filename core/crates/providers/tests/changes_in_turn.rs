//! Two changes to the provider list at the same moment: both are kept.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use draggy_providers::catalog::Catalog;
use draggy_providers::registry::{AddArgs, Keystore, KvStore, Patch, Registry, Unread};

/// A store that takes its time to answer, so changes made at the same moment overlap.
#[derive(Clone, Default)]
struct Slow(Arc<Mutex<Option<String>>>);

impl KvStore for Slow {
    fn get(&self, _key: &str) -> Result<Option<String>, Unread> {
        let saved = self.0.lock().expect("lock").clone();
        thread::sleep(Duration::from_millis(20));
        Ok(saved)
    }

    fn set(&mut self, _key: &str, value: &str) -> bool {
        *self.0.lock().expect("lock") = Some(value.to_owned());
        true
    }
}

struct NoKeys;

impl Keystore for NoKeys {
    fn available(&self) -> bool {
        true
    }

    fn get(&self, _owner: &str) -> Option<String> {
        None
    }

    fn set(&mut self, _owner: &str, _key: Option<&str>) -> bool {
        true
    }

    fn remove(&mut self, _owner: &str) -> bool {
        true
    }
}

fn registry(store: &Slow) -> Registry<Slow, NoKeys> {
    Registry::new(store.clone(), NoKeys, Catalog::bundled())
}

fn added(store: &Slow, address: &str) -> String {
    let args = AddArgs {
        provider_type: "openai-compatible".to_owned(),
        base_url: Some(address.to_owned()),
        ..AddArgs::default()
    };
    registry(store).add(args).expect("added").id
}

#[test]
fn two_changes_at_the_same_moment_are_both_kept() {
    let store = Slow::default();
    let ids = [
        added(&store, "http://127.0.0.1:1111/v1"),
        added(&store, "http://127.0.0.1:2222/v1"),
    ];
    thread::scope(|scope| {
        for id in &ids {
            let store = &store;
            scope.spawn(move || {
                let patch = Patch {
                    pinned_models: Some(vec![format!("model-of-{id}")]),
                    ..Patch::default()
                };
                registry(store).update(id, patch).expect("changed");
            });
        }
    });
    for id in &ids {
        let instance = registry(&store).get(id).expect("listed");
        assert_eq!(instance.pinned_models, [format!("model-of-{id}")]);
    }
}

#[test]
fn a_planned_change_starts_from_what_is_saved_now() {
    let store = Slow::default();
    let id = added(&store, "http://127.0.0.1:1111/v1");
    let pin = |models: &[String], name: &str| Patch {
        pinned_models: Some(models.iter().cloned().chain([name.to_owned()]).collect()),
        ..Patch::default()
    };
    thread::scope(|scope| {
        for name in ["one", "two"] {
            let (store, id, pin) = (&store, &id, &pin);
            scope.spawn(move || {
                registry(store)
                    .update_with(id, |saved| Some(pin(&saved.pinned_models, name)))
                    .expect("changed");
            });
        }
    });
    let mut pinned = registry(&store).get(&id).expect("listed").pinned_models;
    pinned.sort();
    assert_eq!(pinned, ["one", "two"]);

    registry(&store)
        .update_with(&id, |_| None)
        .expect("nothing to do");
    assert_eq!(
        registry(&store)
            .get(&id)
            .expect("listed")
            .pinned_models
            .len(),
        2
    );
}
