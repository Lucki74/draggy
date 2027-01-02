//! A provider list that could not be read or saved: nothing is saved over it, and no key goes astray.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use draggy_providers::catalog::Catalog;
use draggy_providers::registry::{
    AddArgs, Keystore, KvStore, LIST_KEY, LIST_UNREAD, LIST_UNSAVED, Patch, Registry, Unread,
    is_damaged,
};

/// What is saved, and how many of the next reads and writes fail. `usize::MAX` lets none through.
#[derive(Clone, Default)]
struct Saved {
    list: Rc<RefCell<Option<String>>>,
    keys: Rc<RefCell<BTreeMap<String, String>>>,
    /// How many reads go through before the failing ones.
    good_reads: Rc<Cell<usize>>,
    failing_reads: Rc<Cell<usize>>,
    failing_writes: Rc<Cell<usize>>,
}

fn works(left: &Cell<usize>) -> bool {
    match left.get() {
        0 => return true,
        usize::MAX => {}
        count => left.set(count - 1),
    }
    false
}

impl KvStore for Saved {
    fn get(&self, key: &str) -> Result<Option<String>, Unread> {
        assert_eq!(key, LIST_KEY);
        if !works(&self.good_reads) || works(&self.failing_reads) {
            Ok(self.list.borrow().clone())
        } else {
            Err(Unread)
        }
    }

    fn set(&mut self, _key: &str, value: &str) -> bool {
        let works = works(&self.failing_writes);
        if works {
            *self.list.borrow_mut() = Some(value.to_owned());
        }
        works
    }
}

struct Keys(Saved);

impl Keystore for Keys {
    fn available(&self) -> bool {
        true
    }

    fn get(&self, owner: &str) -> Option<String> {
        self.0.keys.borrow().get(owner).cloned()
    }

    fn set(&mut self, owner: &str, key: Option<&str>) -> bool {
        let key = key.unwrap_or_default().to_owned();
        self.0.keys.borrow_mut().insert(owner.to_owned(), key);
        true
    }

    fn remove(&mut self, owner: &str) -> bool {
        self.0.keys.borrow_mut().remove(owner);
        true
    }
}

fn registry(saved: &Saved) -> Registry<Saved, Keys> {
    Registry::new(saved.clone(), Keys(saved.clone()), Catalog::bundled())
}

fn adding(provider_type: &str, base_url: Option<&str>) -> AddArgs {
    AddArgs {
        provider_type: provider_type.to_owned(),
        base_url: base_url.map(str::to_owned),
        ..AddArgs::default()
    }
}

/// OpenAI with two keys.
fn with_openai() -> (Saved, Registry<Saved, Keys>) {
    let saved = Saved::default();
    let mut registry = registry(&saved);
    registry.add(adding("openai", None)).expect("added");
    for key in ["sk-first", "sk-second"] {
        registry.add_key("openai", "", key).expect("stored");
    }
    (saved, registry)
}

type Change = fn(&mut Registry<Saved, Keys>) -> Option<String>;

const CHANGES: [(&str, Change); 7] = [
    ("add", |r| said(r.add(adding("ollama", None)))),
    ("update", |r| said(r.update("openai", Patch::default()))),
    ("remove", |r| said(r.remove("openai", |_| true))),
    ("set a key", |r| said(r.set_key("openai", "sk-third"))),
    ("clear a key", |r| said(r.set_key("openai", ""))),
    ("add a key", |r| said(r.add_key("openai", "", "sk-third"))),
    ("remove a key", |r| said(r.remove_key("openai", "k2"))),
];

fn said<T>(result: Result<T, draggy_providers::registry::RegistryError>) -> Option<String> {
    result.err().map(|error| error.0)
}

#[test]
fn no_change_goes_through_while_the_list_cannot_be_read() {
    for (name, change) in CHANGES {
        let (saved, mut registry) = with_openai();
        let (list, keys) = (saved.list.borrow().clone(), saved.keys.borrow().clone());

        saved.failing_reads.set(usize::MAX);
        assert_eq!(
            change(&mut registry).as_deref(),
            Some(LIST_UNREAD),
            "{name}"
        );
        assert_eq!(said(registry.list()).as_deref(), Some(LIST_UNREAD));
        assert_eq!(*saved.list.borrow(), list, "{name}");
        assert_eq!(*saved.keys.borrow(), keys, "{name}");

        saved.failing_reads.set(0);
        assert_eq!(change(&mut registry), None, "{name}");
    }
}

#[test]
fn a_list_that_could_not_be_read_once_keeps_its_providers() {
    // Adding reads twice: at first, and again as it saves.
    for good_reads in 0..2 {
        let (saved, mut registry) = with_openai();
        saved.good_reads.set(good_reads);
        saved.failing_reads.set(1);
        let refused = said(registry.add(adding("ollama", None)));
        assert_eq!(refused.as_deref(), Some(LIST_UNREAD));

        registry.add(adding("ollama", None)).expect("added");

        let ids: Vec<String> = registry
            .list()
            .expect("read")
            .into_iter()
            .map(|view| view.id)
            .collect();
        assert_eq!(ids, ["openai", "ollama"]);
    }
}

#[test]
fn a_change_that_was_not_saved_is_an_error() {
    let (saved, mut registry) = with_openai();
    let (list, keys) = (saved.list.borrow().clone(), saved.keys.borrow().clone());
    saved.failing_writes.set(usize::MAX);

    let refused = said(registry.add(adding("ollama", None)));
    assert_eq!(refused.as_deref(), Some(LIST_UNSAVED));
    // A key no provider names could not be removed by anyone.
    let refused = said(registry.add_key("openai", "", "sk-third"));
    assert_eq!(refused.as_deref(), Some(LIST_UNSAVED));

    assert_eq!(*saved.list.borrow(), list);
    assert_eq!(*saved.keys.borrow(), keys);
}

#[test]
fn a_damaged_list_is_not_an_empty_one() {
    for damaged in [
        "{\"instances\":[{",
        "{\"instances\":{}}",
        "[]",
        "\"text\"",
        "",
    ] {
        assert!(is_damaged(damaged), "{damaged}");
        let (saved, mut registry) = with_openai();
        *saved.list.borrow_mut() = Some(damaged.to_owned());

        let refused = said(registry.add(adding("ollama", None)));

        assert_eq!(refused.as_deref(), Some(LIST_UNREAD), "{damaged}");
        assert_eq!(saved.list.borrow().as_deref(), Some(damaged));
    }
    for whole in ["{}", "{\"instances\":[]}", "{\"instances\":[{\"new\":1}]}"] {
        assert!(!is_damaged(whole), "{whole}");
    }
}

#[test]
fn a_new_address_is_never_given_a_key_that_was_left_behind() {
    let saved = Saved::default();
    let mut registry = registry(&saved);
    let left = ("provider:custom".to_owned(), "sk-left".to_owned());
    saved.keys.borrow_mut().extend([left]);

    let added = registry.add(adding("custom", Some("https://new.example/v1")));

    let added = added.expect("added");
    assert_eq!(added.id, "custom-2");
    assert!(!added.has_key);
}
