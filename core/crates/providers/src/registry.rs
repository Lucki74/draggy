//! The providers the user added. Records live in the kv store under one key; a key lives only in the keystore and
//! never reaches the renderer, which sees whether one is set and its last four characters.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::info;
use url::Url;

use crate::adapters::common::Connection;
use crate::catalog::{Catalog, CatalogEntry};
use crate::facts::{self, FactBook, Learned, ModelFacts};
use crate::js::{slice_units, to_string};
use crate::models::ConnectionSource;
use crate::remote_catalog::InstanceUse;
use crate::routing::{self, RoutingRules, StoredRules};

/// The key the list of providers is kept under.
pub const LIST_KEY: &str = "providers";
pub const LIST_UNREAD: &str = "Draggy could not read your providers. Try again.";
pub const LIST_UNSAVED: &str = "Draggy could not save your providers.";
/// Said when a key that was to be removed is still stored.
pub const KEY_NOT_REMOVED: &str = "Draggy could not remove the saved key. Try again.";
/// A fingerprint of each listed model, by address, which tells a changed entry even after a restart.
const LISTINGS_KEY: &str = "providerListings";
const PROFILES: [&str; 3] = ["auto", "compact", "full"];
const FLAG_NAMES: [&str; 3] = ["tools", "vision", "thinking"];
const MAX_PINNED: usize = 500;
const MAX_SEEN: usize = 5000;
const MAX_KEYS: usize = 20;
/// The slot of the key every provider had before it could hold more than one.
const FIRST_KEY: &str = "default";

/// The store could not be read, so nothing is known about what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unread;

/// Where the records are kept. A write replaces the whole value.
pub trait KvStore {
    /// The saved value, and `None` only when none is saved.
    fn get(&self, key: &str) -> Result<Option<String>, Unread>;
    /// False when the value was not saved.
    fn set(&mut self, key: &str, value: &str) -> bool;
}

/// The keystore: one key per owner, never handed back to the renderer.
pub trait Keystore {
    fn available(&self) -> bool;
    fn get(&self, owner: &str) -> Option<String>;
    /// Stores the key, or clears it when `None`. False when the keystore refused the write.
    fn set(&mut self, owner: &str, key: Option<&str>) -> bool;
    /// Forgets the key. False when it is still stored.
    fn remove(&mut self, owner: &str) -> bool;
}

/// A user-visible refusal. Its text is the reference's message, shown to the user as it is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct RegistryError(pub String);

/// A flag a user set for one model. Only the three capability flags are kept.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
}

/// One added provider as it is stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub id: String,
    #[serde(rename = "type")]
    pub provider_type: String,
    pub label: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub pinned_models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_models: Option<Vec<String>>,
    /// Ids seen before, by the background refresh or by a user who unticked them all, so none is pinned again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_profile: Option<String>,
    #[serde(default)]
    pub model_overrides: BTreeMap<String, ModelOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    /// The name the user gave the first key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_label: Option<String>,
    /// Keys added after the first, each in its own keystore slot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_keys: Vec<KeySlot>,
    /// The slot requests use; `None` is the first key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_key: Option<String>,
    /// Which hosts serve an OpenRouter request, and in what order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<StoredRules>,
}

/// A key after the first: its slot id and the name the user gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySlot {
    pub id: String,
    pub label: String,
}

/// One stored key as the renderer sees it: never the key, only its last four characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyView {
    pub id: String,
    pub label: String,
    pub hint: String,
    pub active: bool,
}

/// What the renderer may see of an instance: everything but the key, with the address and key hint worked out.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub id: String,
    #[serde(rename = "type")]
    pub provider_type: String,
    pub label: String,
    pub enabled: bool,
    pub pinned_models: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub known_models: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_models: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_profile: Option<String>,
    pub model_overrides: BTreeMap<String, ModelOverride>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    pub name: String,
    pub kind: String,
    pub protocol: String,
    pub base_url: String,
    pub has_key: bool,
    pub key_hint: String,
    pub needs_key: bool,
    pub new_models: Vec<String>,
    /// Every stored key, listed once the provider has more than one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<KeyView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing: Option<RoutingRules>,
    /// Rules are stored that this version cannot read.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub routing_unread: bool,
}

/// What `add` takes: the type, and optionally a label, an address and headers.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddArgs {
    #[serde(rename = "type")]
    pub provider_type: String,
    pub label: Option<String>,
    pub base_url: Option<String>,
    pub headers: Option<BTreeMap<String, Value>>,
}

/// The fields `update` may change. Each `None` is left as it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    pub label: Option<String>,
    pub base_url: Option<String>,
    pub headers: Option<BTreeMap<String, Value>>,
    pub prompt_profile: Option<String>,
    pub pinned_models: Option<Vec<String>>,
    /// Written by the background refresh, and by the page with the first ticks.
    pub seen_models: Option<Vec<String>>,
    pub model_overrides: Option<BTreeMap<String, Value>>,
    pub enabled: Option<bool>,
    /// The key slot requests should use.
    pub active_key: Option<String>,
    pub routing: Option<Value>,
}

/// An instance and everything a request to it needs.
#[derive(Debug, Clone)]
pub struct InstanceConnection {
    pub instance: Instance,
    pub entry: Option<CatalogEntry>,
    pub base_url: String,
    pub api_key: String,
    pub headers: BTreeMap<String, String>,
}

impl InstanceConnection {
    /// A server the user runs, rather than a service with a key or an account, whose list runs into the hundreds.
    pub fn is_server(&self) -> bool {
        self.entry
            .as_ref()
            .is_some_and(|entry| entry.auth == "none" || entry.key_optional == Some(true))
    }

    /// The connection the adapters take.
    pub fn adapter(&self) -> Connection {
        Connection {
            instance_id: Some(self.instance.id.clone()),
            base_url: self.base_url.clone(),
            api_key: self.api_key.clone(),
            headers: self.headers.clone(),
            entry: self.entry.clone(),
            routing: self.instance.routing.as_ref().map(StoredRules::in_force),
        }
    }
}

/// The added providers over a kv store and a keystore. `catalog` is the list in use; `bundled` is what ships.
pub struct Registry<K: KvStore, S: Keystore> {
    storage: K,
    secrets: S,
    catalog: Catalog,
    bundled: Catalog,
}

/// Held from reading a saved value until it is saved again. Each change has a registry of its own, so without it two
/// at the same moment would both start from the same list and the later save would drop the other's change.
static CHANGES: Mutex<()> = Mutex::new(());

fn in_turn() -> MutexGuard<'static, ()> {
    CHANGES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The records in the saved list. `None` when it is damaged.
fn saved_records(text: Option<&str>) -> Option<Vec<Value>> {
    let Some(text) = text else {
        return Some(Vec::new());
    };
    match serde_json::from_str(text).ok()? {
        Value::Object(mut list) => match list.remove("instances") {
            Some(Value::Array(records)) => Some(records),
            Some(_) => None,
            None => Some(Vec::new()),
        },
        _ => None,
    }
}

/// Whether the saved list can be read and still holds no list.
pub fn is_damaged(text: &str) -> bool {
    saved_records(Some(text)).is_none()
}

impl<K: KvStore, S: Keystore> Registry<K, S> {
    pub fn new(storage: K, secrets: S, catalog: Catalog) -> Self {
        Self {
            storage,
            secrets,
            catalog,
            bundled: Catalog::bundled(),
        }
    }

    /// Swaps in a catalog, such as one a verified remote file produced.
    pub fn set_catalog(&mut self, catalog: Catalog) {
        self.catalog = catalog;
    }

    /// Every instance as the renderer sees it. An error when there may be some that could not be read.
    pub fn list(&self) -> Result<Vec<ProviderView>, RegistryError> {
        let instances = self.load()?;
        Ok(instances
            .iter()
            .map(|instance| self.view(instance))
            .collect())
    }

    /// What the catalog needs to know of each provider. No key is read, so this never waits for the keystore.
    pub fn uses(&self) -> Vec<InstanceUse> {
        self.known()
            .into_iter()
            .map(|instance| InstanceUse {
                kind: self.kind_of(&instance),
                provider_type: instance.provider_type,
                enabled: instance.enabled,
            })
            .collect()
    }

    fn kind_of(&self, instance: &Instance) -> String {
        self.catalog
            .find(&instance.provider_type)
            .map_or_else(|| "cloud".to_owned(), |entry| entry.kind.clone())
    }

    pub fn get(&self, id: &str) -> Option<Instance> {
        self.known().into_iter().find(|instance| instance.id == id)
    }

    /// Adds an instance, switched off, with the catalog's curated models ticked.
    pub fn add(&mut self, args: AddArgs) -> Result<ProviderView, RegistryError> {
        let _turn = in_turn();
        let entry = self
            .catalog
            .find(&args.provider_type)
            .cloned()
            .ok_or_else(|| err(format!("Unknown provider type: {}", args.provider_type)))?;
        let mut instances = self.load()?;
        // One provider per service: a second account's key goes in the same provider's key list. Custom and local
        // servers differ by address, so they may repeat.
        if entry.id != "custom"
            && entry.kind != "local"
            && instances
                .iter()
                .any(|instance| instance.provider_type == args.provider_type)
        {
            return Err(err(format!(
                "{} is already added. Add another key to it instead.",
                entry.name
            )));
        }
        // A key may outlive its provider, and must not go to another address under the same id.
        let own_address = args.base_url.is_some() || args.provider_type == "custom";
        let mut id = args.provider_type.clone();
        let mut n = 2;
        while instances.iter().any(|instance| instance.id == id)
            || (own_address && !self.key_of_owner(&owner_of(&id)).is_empty())
        {
            id = format!("{}-{n}", args.provider_type);
            n += 1;
        }
        let label = args
            .label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map_or_else(|| entry.name.clone(), str::to_owned);
        let mut instance = Instance {
            id,
            provider_type: args.provider_type.clone(),
            label: slice_units(&label, 80),
            enabled: false,
            pinned_models: entry.default_models.clone(),
            known_models: Some(entry.default_models.clone()),
            seen_models: None,
            prompt_profile: Some("auto".to_owned()),
            model_overrides: BTreeMap::new(),
            base_url: None,
            headers: None,
            key_label: None,
            extra_keys: Vec::new(),
            active_key: None,
            routing: None,
        };
        if own_address {
            instance.base_url = Some(check_base_url(Some(&entry), args.base_url.as_deref())?);
        }
        if let Some(headers) = &args.headers {
            instance.headers = Some(check_headers(headers)?);
        }
        instances.push(instance.clone());
        self.save(&instances)?;
        info!(target: "providers.registry", id = %instance.id, provider_type = %instance.provider_type, "provider added");
        Ok(self.view(&instance))
    }

    /// Changes an instance. A switch on needs a key, and a keyless provider needs a keystore to hold one.
    pub fn update(&mut self, id: &str, patch: Patch) -> Result<ProviderView, RegistryError> {
        let _turn = in_turn();
        self.change(id, patch)
    }

    /// Changes an instance by what `plan` makes of it as it is saved now. Nothing is changed when that is `None`.
    pub fn update_with(
        &mut self,
        id: &str,
        plan: impl FnOnce(&Instance) -> Option<Patch>,
    ) -> Result<(), RegistryError> {
        let _turn = in_turn();
        let instances = self.load()?;
        let instance = instances.iter().find(|instance| instance.id == id);
        match instance.and_then(plan) {
            Some(patch) => self.change(id, patch).map(|_| ()),
            None => Ok(()),
        }
    }

    fn change(&mut self, id: &str, patch: Patch) -> Result<ProviderView, RegistryError> {
        let mut instances = self.load()?;
        let index = instances
            .iter()
            .position(|instance| instance.id == id)
            .ok_or_else(|| err(format!("No provider {id}")))?;
        let mut instance = instances[index].clone();
        let entry = self.catalog.find(&instance.provider_type).cloned();
        if let Some(label) = patch.label {
            let cut = slice_units(label.trim(), 80);
            instance.label = if cut.is_empty() {
                entry
                    .as_ref()
                    .map_or_else(|| instance.provider_type.clone(), |e| e.name.clone())
            } else {
                cut
            };
        }
        if let Some(base_url) = patch.base_url {
            instance.base_url = Some(check_base_url(entry.as_ref(), Some(&base_url))?);
        }
        if let Some(headers) = &patch.headers {
            instance.headers = Some(check_headers(headers)?);
        }
        if let Some(profile) = patch.prompt_profile {
            if !PROFILES.contains(&profile.as_str()) {
                return Err(err("Unknown prompt profile".to_owned()));
            }
            instance.prompt_profile = Some(profile);
        }
        if let Some(pinned) = patch.pinned_models {
            let before = std::mem::take(&mut instance.pinned_models);
            instance.pinned_models = unique(pinned.into_iter())
                .into_iter()
                .take(MAX_PINNED)
                .collect();
            // One taken off the menu counts as seen, so the background refresh never puts it back.
            if let Some(seen) = &mut instance.seen_models {
                let taken_off = before
                    .into_iter()
                    .filter(|id| !instance.pinned_models.contains(id));
                *seen = unique(std::mem::take(seen).into_iter().chain(taken_off));
            }
            let mut known = self.known_of(&instance);
            known.extend(self.default_models_of(&instance.provider_type));
            instance.known_models = Some(unique(known.into_iter()));
        }
        if let Some(seen) = patch.seen_models {
            // Capped like the reference, so a long-lived provider cannot grow the record without limit.
            instance.seen_models = Some(
                unique(seen.into_iter())
                    .into_iter()
                    .take(MAX_SEEN)
                    .collect(),
            );
        }
        if let Some(overrides) = &patch.model_overrides {
            instance.model_overrides = check_overrides(overrides);
        }
        if let Some(rules) = patch.routing {
            if instance.provider_type != routing::PROVIDER {
                return Err(err("This provider has no routing rules.".to_owned()));
            }
            if matches!(instance.routing, Some(StoredRules::Unread(_))) {
                return Err(err(
                    "The stored routing rules could not be read, so they were kept.".to_owned(),
                ));
            }
            instance.routing = Some(StoredRules::Read(
                RoutingRules::checked(rules).map_err(err)?,
            ));
        }
        if let Some(slot) = patch.active_key {
            if !self.slots_of(&instance).iter().any(|(id, _)| *id == slot) {
                return Err(err("No such key.".to_owned()));
            }
            instance.active_key = (slot != FIRST_KEY).then_some(slot);
        }
        if let Some(enabled) = patch.enabled {
            if enabled
                && self.needs_key(&instance)
                && (!self.secrets.available() || self.active_secret(&instance).is_empty())
            {
                return Err(err(if self.secrets.available() {
                    "Add a key first."
                } else {
                    "Draggy could not open the keystore."
                }
                .to_owned()));
            }
            instance.enabled = enabled;
        }
        instances[index] = instance.clone();
        self.save(&instances)?;
        info!(target: "providers.registry", id, enabled = instance.enabled, pinned = instance.pinned_models.len(), "provider updated");
        Ok(self.view(&instance))
    }

    /// Whether a key may be stored for an instance. Surely none is when its type takes no key and it shows no trace.
    pub fn may_have_key(&self, id: &str) -> bool {
        self.get(id).is_none_or(|instance| {
            let entry = self.catalog.find(&instance.provider_type);
            let takes_none =
                entry.is_some_and(|entry| matches!(entry.auth.as_str(), "none" | "account"));
            let traces = instance.key_label.is_some()
                || instance.active_key.is_some()
                || !instance.extra_keys.is_empty();
            !takes_none || traces
        })
    }

    /// Removes an instance and its keys. The keys go first, so an instance whose key is still stored stays listed and
    /// can be removed again, unless `leave` agrees to go without removing the key of that owner.
    pub fn remove(&mut self, id: &str, leave: impl Fn(&str) -> bool) -> Result<(), RegistryError> {
        let _turn = in_turn();
        let may_have_key = self.may_have_key(id);
        let (gone, kept): (Vec<Instance>, Vec<Instance>) = self
            .load()?
            .into_iter()
            .partition(|instance| instance.id == id);
        let extra = gone.iter().flat_map(|instance| &instance.extra_keys);
        let owners: Vec<String> = std::iter::once(owner_of(id))
            .chain(extra.map(|slot| slot_owner(id, &slot.id)))
            .collect();
        for owner in owners {
            let forgotten = self.forget_key(&owner);
            if may_have_key && forgotten.is_err() && !leave(&owner) {
                return forgotten;
            }
        }
        self.save(&kept)?;
        info!(target: "providers.registry", id, "provider removed");
        Ok(())
    }

    fn forget_key(&mut self, owner: &str) -> Result<(), RegistryError> {
        if self.secrets.remove(owner) {
            return Ok(());
        }
        Err(err(KEY_NOT_REMOVED.to_owned()))
    }

    /// Stores a key, or clears it. A cleared key switches its provider off. The result never carries the key.
    pub fn set_key(&mut self, id: &str, key: &str) -> Result<ProviderView, RegistryError> {
        let _turn = in_turn();
        let instances = self.load()?;
        let instance = instances
            .iter()
            .find(|instance| instance.id == id)
            .ok_or_else(|| err(format!("No provider {id}")))?;
        let owner = active_owner(instance);
        let key = key.trim();
        if !key.is_empty() && !self.secrets.available() {
            return Err(err("Draggy could not open the keystore.".to_owned()));
        }
        if key.is_empty() {
            self.forget_key(&owner)?;
        } else if !self.secrets.set(&owner, Some(key)) {
            return Err(err("The key could not be stored.".to_owned()));
        }
        if key.is_empty() {
            self.change(
                id,
                Patch {
                    enabled: Some(false),
                    ..Patch::default()
                },
            )?;
        }
        info!(target: "providers.registry", id, cleared = key.is_empty(), "key updated");
        let instance = self
            .get(id)
            .ok_or_else(|| err(format!("No provider {id}")))?;
        Ok(self.view(&instance))
    }

    /// Stores one more key under a name and makes it the one requests use. The first key fills the first slot.
    pub fn add_key(
        &mut self,
        id: &str,
        label: &str,
        key: &str,
    ) -> Result<ProviderView, RegistryError> {
        let _turn = in_turn();
        let mut instances = self.load()?;
        let index = instances
            .iter()
            .position(|instance| instance.id == id)
            .ok_or_else(|| err(format!("No provider {id}")))?;
        if !self.secrets.available() {
            return Err(err("Draggy could not open the keystore.".to_owned()));
        }
        let key = key.trim();
        if key.is_empty() {
            return Err(err("Paste a key first.".to_owned()));
        }
        let mut instance = instances[index].clone();
        let label = slice_units(label.trim(), 40);
        let label = (!label.is_empty()).then_some(label);
        let first_taken = !self.key_of_owner(&owner_of(id)).is_empty();
        let slot = if first_taken {
            if instance.extra_keys.len() + 1 >= MAX_KEYS {
                return Err(err("This provider holds as many keys as it can.".to_owned()));
            }
            let mut n = instance.extra_keys.len() + 2;
            while instance
                .extra_keys
                .iter()
                .any(|slot| slot.id == format!("k{n}"))
            {
                n += 1;
            }
            format!("k{n}")
        } else {
            FIRST_KEY.to_owned()
        };
        let owner = slot_owner(id, &slot);
        if !self.secrets.set(&owner, Some(key)) {
            return Err(err("The key could not be stored.".to_owned()));
        }
        if slot == FIRST_KEY {
            instance.key_label = label;
            instance.active_key = None;
        } else {
            let label = label.unwrap_or_else(|| format!("Key {}", instance.extra_keys.len() + 2));
            instance.extra_keys.push(KeySlot {
                id: slot.clone(),
                label,
            });
            instance.active_key = Some(slot);
        }
        instances[index] = instance.clone();
        if let Err(error) = self.save(&instances) {
            // No provider would name the key, so nobody could remove it.
            self.secrets.remove(&owner);
            return Err(error);
        }
        info!(target: "providers.registry", id, keys = self.slots_of(&instance).len(), "key added");
        Ok(self.view(&instance))
    }

    /// Deletes one stored key. When it was the one in use the next one takes over, and the last one gone switches
    /// the provider off.
    pub fn remove_key(&mut self, id: &str, slot: &str) -> Result<ProviderView, RegistryError> {
        let _turn = in_turn();
        let mut instances = self.load()?;
        let index = instances
            .iter()
            .position(|instance| instance.id == id)
            .ok_or_else(|| err(format!("No provider {id}")))?;
        let mut instance = instances[index].clone();
        if !self.slots_of(&instance).iter().any(|(id, _)| id == slot) {
            return Err(err("No such key.".to_owned()));
        }
        self.forget_key(&slot_owner(id, slot))?;
        if slot == FIRST_KEY {
            instance.key_label = None;
        } else {
            instance.extra_keys.retain(|kept| kept.id != slot);
        }
        let current = instance
            .active_key
            .clone()
            .unwrap_or_else(|| FIRST_KEY.to_owned());
        if current == slot {
            instance.active_key = self
                .slots_of(&instance)
                .first()
                .map(|(id, _)| id.clone())
                .filter(|id| id != FIRST_KEY);
        }
        if self.active_secret(&instance).is_empty() && self.needs_key(&instance) {
            instance.enabled = false;
        }
        instances[index] = instance.clone();
        self.save(&instances)?;
        info!(target: "providers.registry", id, "key removed");
        Ok(self.view(&instance))
    }

    /// The address, key and headers a request to the instance uses. Only the main process reads these.
    pub fn connection_for(&self, id: &str) -> Option<InstanceConnection> {
        let instance = self.get(id)?;
        Some(InstanceConnection {
            base_url: self.base_url_of(&instance),
            api_key: self.active_secret(&instance),
            headers: instance.headers.clone().unwrap_or_default(),
            entry: self.catalog.find(&instance.provider_type).cloned(),
            instance,
        })
    }

    /// What a model's own answers have taught about it.
    pub fn facts_of(&self, base_url: &str, model: &str) -> ModelFacts {
        self.fact_book().of(base_url, model)
    }

    pub fn learn(&mut self, learned: Vec<Learned>, now: u64) {
        let _turn = in_turn();
        let Ok(mut book) = self.known_facts() else {
            return;
        };
        for lesson in learned {
            book.learn(lesson, now);
        }
        self.save_facts(&book);
    }

    /// The user picked a level for a model, so it is tried even if the model refused it lately.
    pub fn level_picked(&mut self, base_url: &str, model: &str, level: &str) {
        // Auto wishes for nothing but to see the thoughts.
        let wish = if level == "auto" { "see" } else { level };
        let _turn = in_turn();
        let Ok(mut book) = self.known_facts() else {
            return;
        };
        if book.allow(base_url, model, wish) {
            self.save_facts(&book);
        }
    }

    /// An error when they could not be read, so that nothing is saved over them.
    fn known_facts(&self) -> Result<FactBook, Unread> {
        let known = self.storage.get(facts::KEY)?;
        Ok(FactBook::read(known.as_deref()))
    }

    fn save_facts(&mut self, book: &FactBook) {
        if let Ok(text) = serde_json::to_string(book) {
            self.storage.set(facts::KEY, &text);
        }
    }

    /// The addresses of the switched-on instances, for the gateway.
    pub fn enabled_base_urls(&self) -> Vec<String> {
        self.known()
            .iter()
            .filter(|instance| instance.enabled)
            .map(|instance| self.base_url_of(instance))
            .filter(|url| !url.is_empty())
            .collect()
    }

    /// The address an instance uses: its own, else the catalog's, without trailing slashes.
    pub fn base_url_of(&self, instance: &Instance) -> String {
        let raw = match instance.base_url.as_deref().filter(|url| !url.is_empty()) {
            Some(url) => url.to_owned(),
            None => self
                .catalog
                .find(&instance.provider_type)
                .map(|entry| entry.base_url.clone())
                .unwrap_or_default(),
        };
        raw.trim_end_matches('/').to_owned()
    }

    /// Every record as it is saved. An error when there may be some that could not be read.
    fn records(&self) -> Result<Vec<Value>, RegistryError> {
        let saved = self.storage.get(LIST_KEY).ok();
        saved
            .and_then(|text| saved_records(text.as_deref()))
            .ok_or_else(|| err(LIST_UNREAD.to_owned()))
    }

    fn load(&self) -> Result<Vec<Instance>, RegistryError> {
        let records = self.records()?;
        Ok(records
            .into_iter()
            // TS quirk: the reference keeps a stored record that is not a complete instance; the port skips it.
            .filter_map(|item| serde_json::from_value::<Instance>(item).ok())
            .map(without_default)
            .collect())
    }

    /// `load`, for callers that change nothing when the list cannot be read.
    fn known(&self) -> Vec<Instance> {
        self.load().unwrap_or_default()
    }

    fn save(&mut self, instances: &[Instance]) -> Result<(), RegistryError> {
        // Records this build cannot read are written back untouched, so a newer or damaged entry is not lost the
        // first time something else is added, changed or removed.
        let unread: Vec<Value> = self
            .records()?
            .into_iter()
            .filter(|item| serde_json::from_value::<Instance>(item.clone()).is_err())
            .collect();
        let mut all: Vec<Value> = instances
            .iter()
            .filter_map(|instance| serde_json::to_value(instance).ok())
            .collect();
        all.extend(unread);
        let text = serde_json::json!({ "instances": all }).to_string();
        if self.storage.set(LIST_KEY, &text) {
            return Ok(());
        }
        Err(err(LIST_UNSAVED.to_owned()))
    }

    fn key_of_owner(&self, owner: &str) -> String {
        self.secrets.get(owner).unwrap_or_default()
    }

    /// The key requests use: the chosen slot's, else the first stored one.
    fn active_secret(&self, instance: &Instance) -> String {
        let chosen = self.key_of_owner(&active_owner(instance));
        if !chosen.is_empty() {
            return chosen;
        }
        self.slots_of(instance)
            .into_iter()
            .map(|(slot, _)| self.key_of_owner(&slot_owner(&instance.id, &slot)))
            .find(|key| !key.is_empty())
            .unwrap_or_default()
    }

    /// Every slot that holds a key, with its name, the first key first.
    fn slots_of(&self, instance: &Instance) -> Vec<(String, String)> {
        let mut slots = Vec::new();
        if !self.key_of_owner(&owner_of(&instance.id)).is_empty() {
            slots.push((
                FIRST_KEY.to_owned(),
                instance.key_label.clone().unwrap_or_default(),
            ));
        }
        slots.extend(
            instance
                .extra_keys
                .iter()
                .map(|slot| (slot.id.clone(), slot.label.clone())),
        );
        slots
    }

    fn needs_key(&self, instance: &Instance) -> bool {
        match self.catalog.find(&instance.provider_type) {
            None => true,
            Some(entry) => {
                entry.auth != "none" && entry.auth != "account" && entry.key_optional != Some(true)
            }
        }
    }

    /// The models the instance has been shown before: its own list, else the bundled catalog's.
    fn known_of(&self, instance: &Instance) -> Vec<String> {
        instance
            .known_models
            .clone()
            .unwrap_or_else(|| self.default_models_of_bundled(&instance.provider_type))
    }

    fn default_models_of(&self, provider_type: &str) -> Vec<String> {
        self.catalog
            .find(provider_type)
            .map(|entry| entry.default_models.clone())
            .unwrap_or_default()
    }

    fn default_models_of_bundled(&self, provider_type: &str) -> Vec<String> {
        self.bundled
            .find(provider_type)
            .map(|entry| entry.default_models.clone())
            .unwrap_or_default()
    }

    fn view(&self, instance: &Instance) -> ProviderView {
        let key = self.active_secret(instance);
        let slots = self.slots_of(instance);
        let current = instance.active_key.as_deref().unwrap_or(FIRST_KEY);
        // A lone first key is described by hasKey and keyHint alone, as before.
        let keys =
            if slots.len() > 1 || instance.key_label.is_some() || !instance.extra_keys.is_empty() {
                slots
                    .iter()
                    .map(|(slot, label)| KeyView {
                        id: slot.clone(),
                        label: label.clone(),
                        hint: last_four(&self.key_of_owner(&slot_owner(&instance.id, slot))),
                        active: slot == current,
                    })
                    .collect()
            } else {
                Vec::new()
            };
        let entry = self.catalog.find(&instance.provider_type);
        let known = self.known_of(instance);
        let new_models = entry
            .map(|entry| entry.default_models.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !known.contains(id) && !instance.pinned_models.contains(id))
            .collect();
        ProviderView {
            id: instance.id.clone(),
            provider_type: instance.provider_type.clone(),
            label: instance.label.clone(),
            enabled: instance.enabled,
            pinned_models: instance.pinned_models.clone(),
            known_models: instance.known_models.clone(),
            seen_models: instance.seen_models.clone(),
            prompt_profile: instance.prompt_profile.clone(),
            model_overrides: instance.model_overrides.clone(),
            headers: instance.headers.clone(),
            name: entry.map_or_else(|| instance.provider_type.clone(), |e| e.name.clone()),
            kind: self.kind_of(instance),
            protocol: entry.map_or_else(|| "openai".to_owned(), |e| e.protocol.clone()),
            base_url: self.base_url_of(instance),
            has_key: !key.is_empty(),
            key_hint: last_four(&key),
            needs_key: self.needs_key(instance),
            new_models,
            keys,
            routing: match &instance.routing {
                Some(StoredRules::Read(rules)) => Some(rules.clone()),
                _ => None,
            },
            routing_unread: matches!(instance.routing, Some(StoredRules::Unread(_))),
        }
    }
}

impl<K: KvStore, S: Keystore> ConnectionSource for Registry<K, S> {
    fn connection_for(&self, instance_id: &str) -> Option<InstanceConnection> {
        Registry::connection_for(self, instance_id)
    }

    fn fact_book(&self) -> FactBook {
        self.known_facts().unwrap_or_default()
    }

    fn note_listing(&mut self, base_url: &str, prints: BTreeMap<String, String>) {
        let _turn = in_turn();
        // What could not be read now is compared at the next listing.
        let (Ok(seen), Ok(mut book)) = (self.storage.get(LISTINGS_KEY), self.known_facts()) else {
            return;
        };
        let mut listings: BTreeMap<String, BTreeMap<String, String>> = seen
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let known = listings.entry(base_url.to_owned()).or_default();
        let changed: Vec<String> = prints
            .iter()
            .filter(|(model, print)| known.get(*model).is_some_and(|before| before != *print))
            .map(|(model, _)| model.clone())
            .collect();
        let news = !changed.is_empty() || prints.keys().any(|model| !known.contains_key(model));
        // A model missing from this listing keeps its print, for when it comes back as another one.
        known.extend(prints);
        if !changed.is_empty() {
            book.forget(base_url, &changed);
            self.save_facts(&book);
        }
        if news && let Ok(text) = serde_json::to_string(&listings) {
            self.storage.set(LISTINGS_KEY, &text);
        }
    }
}

fn err(message: String) -> RegistryError {
    RegistryError(message)
}

fn owner_of(id: &str) -> String {
    format!("provider:{id}")
}

/// The keystore owner of one key slot. The first key keeps the owner it always had.
fn slot_owner(id: &str, slot: &str) -> String {
    if slot == FIRST_KEY {
        owner_of(id)
    } else {
        format!("provider:{id}#{slot}")
    }
}

/// The keystore owner of the key this instance uses, where a new key for it is saved.
pub fn active_owner(instance: &Instance) -> String {
    slot_owner(
        &instance.id,
        instance.active_key.as_deref().unwrap_or(FIRST_KEY),
    )
}

fn last_four(key: &str) -> String {
    key.chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// A set of strings in first-seen order.
fn unique(items: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    items.filter(|item| seen.insert(item.clone())).collect()
}

/// Ticked models the provider no longer offers, and what took their place: Claude's `default` named `opus`, the
/// ChatGPT backend refuses gpt-5.5 to plan accounts, and OpenAI and DeepSeek shut theirs down.
fn retired_for(provider_type: &str) -> &'static [(&'static str, Option<&'static str>)] {
    match provider_type {
        "claude" => &[("default", Some("opus"))],
        "chatgpt" => &[("gpt-5.5", None)],
        "openai" => &[("gpt-5-mini", Some("gpt-6-luna"))],
        "deepseek" => &[
            ("deepseek-chat", Some("deepseek-flash")),
            ("deepseek-reasoner", Some("deepseek-flash")),
        ],
        _ => &[],
    }
}

fn without_default(mut instance: Instance) -> Instance {
    let retired = retired_for(&instance.provider_type);
    if retired.is_empty()
        || !instance
            .pinned_models
            .iter()
            .any(|id| retired.iter().any(|(old, _)| old == id))
    {
        return instance;
    }
    let replaced = instance.pinned_models.iter().filter_map(|id| {
        match retired.iter().find(|(old, _)| old == id) {
            Some((_, new)) => new.map(str::to_owned),
            None => Some(id.clone()),
        }
    });
    instance.pinned_models = unique(replaced);
    instance
}

/// The address a user may give: http or https, no key or credentials in it, and the one the catalog allows.
fn check_base_url(
    entry: Option<&CatalogEntry>,
    value: Option<&str>,
) -> Result<String, RegistryError> {
    let text = value.unwrap_or_default().trim();
    let url = Url::parse(text).map_err(|_| err("That address is not a URL.".to_owned()))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(err("Only http and https addresses are allowed.".to_owned()));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some_and(|query| !query.is_empty())
    {
        return Err(err(
            "Put a key in the key field, not in the address.".to_owned()
        ));
    }
    if let Some(entry) = entry {
        if entry.kind == "cloud" && entry.id != "custom" {
            return Err(err("This provider's address cannot be changed.".to_owned()));
        }
        if entry.kind == "local"
            && !matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
        {
            return Err(err(
                "A server elsewhere on the network is added as Custom.".to_owned()
            ));
        }
    }
    Ok(text.trim_end_matches('/').to_owned())
}

/// Header names that are plain tokens and values that cannot break out of their line.
fn check_headers(
    headers: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, String>, RegistryError> {
    let mut kept = BTreeMap::new();
    for (name, value) in headers {
        let valid_name = (1..=64).contains(&name.chars().count())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid_name {
            return Err(err(format!("Bad header name: {name}")));
        }
        let text = to_string(value);
        if text.contains('\r') || text.contains('\n') {
            return Err(err(format!("Bad header value for {name}")));
        }
        kept.insert(name.clone(), slice_units(&text, 2000));
    }
    Ok(kept)
}

/// Keeps only the capability flags a user set, as booleans, and drops a model that set none.
fn check_overrides(overrides: &BTreeMap<String, Value>) -> BTreeMap<String, ModelOverride> {
    let mut kept = BTreeMap::new();
    for (model, flags) in overrides {
        let flag = |name: &str| flags.get(name).and_then(Value::as_bool);
        let entry = ModelOverride {
            tools: flag(FLAG_NAMES[0]),
            vision: flag(FLAG_NAMES[1]),
            thinking: flag(FLAG_NAMES[2]),
        };
        if entry != ModelOverride::default() {
            kept.insert(model.clone(), entry);
        }
    }
    kept
}
