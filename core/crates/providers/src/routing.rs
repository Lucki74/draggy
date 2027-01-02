//! How OpenRouter picks a host for a request: the rules a user set for the account or one model, and what they send.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

/// The only provider that takes these rules.
pub const PROVIDER: &str = "openrouter";
const MAX_HOSTS: usize = 50;
const MAX_MODELS: usize = 500;
/// Suffixes that already choose an order. One in the model id was picked by hand and wins.
const SORTING_VARIANTS: [&str; 3] = ["nitro", "floor", "exacto"];
const PRECISIONS: [&str; 7] = ["int4", "int8", "fp4", "fp8", "fp16", "bf16", "fp32"];

/// Sets the speed tier and the host order together. Only `Custom` reads the tier and the sort.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Flex,
    #[default]
    Balanced,
    Nitro,
    Exacto,
    Custom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceTier {
    Flex,
    #[default]
    Standard,
    Priority,
    Ultrafast,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sort {
    #[default]
    Automatic,
    Price,
    Throughput,
    Latency,
    Exacto,
}

/// What the list of hosts means.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostRule {
    #[default]
    Any,
    Only,
    Ignore,
    Order,
}

/// One set of rules. The starting values send nothing, so OpenRouter routes as it would without them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Routing {
    pub mode: Mode,
    pub service_tier: ServiceTier,
    pub sort: Sort,
    /// Dollars per million tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_price_in: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_price_out: Option<f64>,
    /// Tokens per second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_throughput: Option<f64>,
    /// Seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_latency: Option<f64>,
    pub host_rule: HostRule,
    pub hosts: Vec<String>,
    pub allow_fallbacks: bool,
    pub require_parameters: bool,
    pub quantizations: Vec<String>,
    pub zdr: bool,
    /// Whether hosts that store or train on prompts may serve.
    pub allow_training: bool,
    pub distillable: bool,
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            service_tier: ServiceTier::default(),
            sort: Sort::default(),
            max_price_in: None,
            max_price_out: None,
            min_throughput: None,
            max_latency: None,
            host_rule: HostRule::default(),
            hosts: Vec::new(),
            allow_fallbacks: true,
            require_parameters: false,
            quantizations: Vec::new(),
            zdr: false,
            allow_training: true,
            distillable: false,
        }
    }
}

/// An account's rules. A model with its own set ignores the defaults entirely. A field with another name makes them
/// unread, since leaving it out would lose what it says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoutingRules {
    pub defaults: Routing,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, Routing>,
}

/// A host as OpenRouter lists it. The slug is what the rules send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Host {
    pub slug: String,
    pub name: String,
}

/// The hosts in OpenRouter's list, sorted by name. One the rules could not send is left out.
pub fn parse_hosts(answer: &Value) -> Vec<Host> {
    let mut hosts: Vec<Host> = answer["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|host| {
            let slug = host["slug"].as_str().filter(|slug| valid_host(slug))?;
            let name = host["name"].as_str().filter(|name| !name.is_empty());
            Some(Host {
                slug: slug.to_owned(),
                name: name.unwrap_or(slug).to_owned(),
            })
        })
        .collect();
    hosts.sort_by_key(|host| host.name.to_lowercase());
    hosts
}

fn valid_host(host: &str) -> bool {
    (1..=100).contains(&host.len())
        && host
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || "-_./".contains(letter))
}

/// The model id to send, and the body fields that go with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Routed {
    pub model: String,
    pub fields: Map<String, Value>,
}

impl RoutingRules {
    /// The rules as the renderer sent them, or what is wrong with them.
    pub fn checked(value: Value) -> Result<Self, String> {
        let mut rules: Self =
            serde_json::from_value(value).map_err(|_| "Unknown routing rule.".to_owned())?;
        if rules.models.len() > MAX_MODELS {
            return Err("Too many models have their own routing rules.".to_owned());
        }
        for routing in std::iter::once(&mut rules.defaults).chain(rules.models.values_mut()) {
            routing.check()?;
        }
        Ok(rules)
    }

    fn for_model(&self, model: &str) -> &Routing {
        self.models.get(model).unwrap_or(&self.defaults)
    }

    /// Only the privacy rules for `model`, for an API that takes no other routing.
    pub fn privacy(&self, model: &str) -> Option<Value> {
        let mut provider = self.apply(model).fields.remove("provider")?;
        let fields = provider.as_object_mut()?;
        fields.retain(|name, _| name == "zdr" || name == "data_collection");
        (!fields.is_empty()).then_some(provider)
    }

    /// The request's model id and fields under these rules.
    pub fn apply(&self, model: &str) -> Routed {
        self.for_model(model).apply(model)
    }
}

/// An account's rules as they are stored. Ones this version cannot read, such as a newer version's, are written back as
/// they came: an error here would lose the provider with them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum StoredRules {
    Read(RoutingRules),
    Unread(Value),
}

impl<'de> Deserialize<'de> for StoredRules {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = Value::deserialize(deserializer)?;
        Ok(RoutingRules::checked(stored.clone()).map_or(Self::Unread(stored), Self::Read))
    }
}

impl StoredRules {
    /// The rules a request follows: of unread ones, the privacy choices. Where those can't be found, requests are private.
    pub fn in_force(&self) -> RoutingRules {
        let stored = match self {
            Self::Read(rules) => return rules.clone(),
            Self::Unread(stored) => stored,
        };
        let models = stored.get("models");
        let readable = models.is_none_or(Value::is_object);
        let defaults = stored.get("defaults").filter(|_| readable);
        RoutingRules {
            defaults: privacy_in(defaults.unwrap_or(&Value::Null)),
            models: models
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(model, own)| (model.clone(), privacy_in(own)))
                .collect(),
        }
    }
}

/// The privacy choices in one unread set of rules. What is not clearly the starting value counts as private.
fn privacy_in(stored: &Value) -> Routing {
    let set = stored.is_object();
    Routing {
        zdr: !set || stored.get("zdr").is_some_and(|zdr| *zdr != json!(false)),
        allow_training: set
            && stored
                .get("allowTraining")
                .is_none_or(|allowed| *allowed == json!(true)),
        ..Routing::default()
    }
}

impl Routing {
    fn check(&mut self) -> Result<(), String> {
        let limits = [
            self.max_price_in,
            self.max_price_out,
            self.min_throughput,
            self.max_latency,
        ];
        if limits
            .into_iter()
            .flatten()
            .any(|limit| !limit.is_finite() || limit < 0.0)
        {
            return Err("A routing limit must be a positive number.".to_owned());
        }
        for host in &self.hosts {
            if !valid_host(host) {
                return Err(format!("Bad host name: {host}"));
            }
        }
        if self.hosts.len() > MAX_HOSTS {
            return Err("Too many hosts.".to_owned());
        }
        if self
            .quantizations
            .iter()
            .any(|precision| !PRECISIONS.contains(&precision.as_str()))
        {
            return Err("Unknown precision.".to_owned());
        }
        Ok(())
    }

    /// The suffix, tier and sort the mode stands for.
    fn order(
        &self,
    ) -> (
        Option<&'static str>,
        Option<&'static str>,
        Option<&'static str>,
    ) {
        match self.mode {
            Mode::Flex => (Some("floor"), None, None),
            Mode::Balanced => (None, None, None),
            Mode::Nitro => (Some("nitro"), None, None),
            Mode::Exacto => (Some("exacto"), None, None),
            Mode::Custom => {
                let tier = match self.service_tier {
                    ServiceTier::Flex => Some("flex"),
                    ServiceTier::Standard => None,
                    ServiceTier::Priority => Some("priority"),
                    ServiceTier::Ultrafast => Some("ultrafast"),
                };
                match self.sort {
                    Sort::Automatic => (None, tier, None),
                    Sort::Price => (None, tier, Some("price")),
                    Sort::Throughput => (None, tier, Some("throughput")),
                    Sort::Latency => (None, tier, Some("latency")),
                    Sort::Exacto => (Some("exacto"), tier, None),
                }
            }
        }
    }

    fn apply(&self, model: &str) -> Routed {
        let pinned = model
            .split(':')
            .skip(1)
            .any(|variant| SORTING_VARIANTS.contains(&variant));
        let (suffix, tier, sort) = self.order();
        let mut provider = Map::new();
        let mut set = |name: &str, value: Value| {
            provider.insert(name.to_owned(), value);
        };
        if let Some(sort) = sort.filter(|_| !pinned) {
            set("sort", json!(sort));
        }
        let mut max_price = Map::new();
        if let Some(price) = self.max_price_in {
            max_price.insert("prompt".to_owned(), json!(price));
        }
        if let Some(price) = self.max_price_out {
            max_price.insert("completion".to_owned(), json!(price));
        }
        if !max_price.is_empty() {
            set("max_price", Value::Object(max_price));
        }
        if let Some(speed) = self.min_throughput {
            set("preferred_min_throughput", json!(speed));
        }
        if let Some(delay) = self.max_latency {
            set("preferred_max_latency", json!(delay));
        }
        let list = match self.host_rule {
            HostRule::Any => None,
            HostRule::Only => Some("only"),
            HostRule::Ignore => Some("ignore"),
            HostRule::Order => Some("order"),
        };
        // An empty "only" would leave no host at all, so a rule waits for its first host.
        if let Some(list) = list.filter(|_| !self.hosts.is_empty()) {
            set(list, json!(self.hosts));
        }
        if !self.allow_fallbacks {
            set("allow_fallbacks", json!(false));
        }
        if self.require_parameters {
            set("require_parameters", json!(true));
        }
        if !self.quantizations.is_empty() {
            set("quantizations", json!(self.quantizations));
        }
        if self.zdr {
            set("zdr", json!(true));
        }
        if !self.allow_training {
            set("data_collection", json!("deny"));
        }
        if self.distillable {
            set("enforce_distillable_text", json!(true));
        }

        let mut fields = Map::new();
        if let Some(tier) = tier {
            fields.insert("service_tier".to_owned(), json!(tier));
        }
        if !provider.is_empty() {
            fields.insert("provider".to_owned(), Value::Object(provider));
        }
        Routed {
            model: match suffix.filter(|_| !pinned) {
                Some(suffix) => format!("{model}:{suffix}"),
                None => model.to_owned(),
            },
            fields,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_keeps_only_the_privacy_rules() {
        let rules = RoutingRules::checked(json!({
            "defaults": { "zdr": true, "allowTraining": false, "allowFallbacks": false }
        }))
        .unwrap();
        assert_eq!(
            rules.privacy("m"),
            Some(json!({ "zdr": true, "data_collection": "deny" }))
        );
        assert_eq!(RoutingRules::default().privacy("m"), None);
    }
}
