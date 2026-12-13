//! What a reply cost, ported from `app/src/stats/cost.ts` and held to its golden cases in `shared/fixtures/cost`.
//! Money is whole micro-dollars: a rate in dollars per million tokens times a token count already is one.

use std::collections::HashMap;

use regex::Regex;
use serde::Deserialize;

use crate::types::TokenUsage;

/// The rate card the app ships with. The CLI never refreshes it, so it never makes a pricing request.
const BUNDLED: &str = include_str!("../../../../shared/pricing/prices.json");

/// Dollars per million tokens. A missing cache rate falls back to input, a missing reasoning rate to output.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceEntry {
    pub input_per_m: f64,
    pub output_per_m: f64,
    pub cache_read_per_m: Option<f64>,
    pub cache_write_per_m: Option<f64>,
    pub reasoning_per_m: Option<f64>,
    #[serde(default)]
    pub tiers: Vec<PriceTier>,
}

/// Rates that replace the base ones for the whole request once its prompt passes `above_input_tokens`. The app's
/// loader refuses a table whose tiers are not numbers, so they read as plain numbers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceTier {
    pub above_input_tokens: f64,
    pub input_per_m: Option<f64>,
    pub output_per_m: Option<f64>,
    pub cache_read_per_m: Option<f64>,
    pub cache_write_per_m: Option<f64>,
    pub reasoning_per_m: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceTable {
    #[serde(default)]
    pub generated_at: Option<String>,
    pub providers: HashMap<String, HashMap<String, PriceEntry>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostSource {
    Reported,
    Table,
    Unknown,
}

/// Micro-dollars per bucket as the table prices them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CostParts {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
    pub reasoning: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cost {
    /// None when no price is known: zero would read as free.
    pub micros: Option<u64>,
    pub parts: Option<CostParts>,
    pub source: CostSource,
}

pub const UNKNOWN_COST: Cost = Cost {
    micros: None,
    parts: None,
    source: CostSource::Unknown,
};

/// How OpenRouter spells each vendor in `vendor/model` ids.
fn openrouter_vendor(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "openai" => "openai",
        "anthropic" => "anthropic",
        "gemini" => "google",
        "xai" => "x-ai",
        "deepseek" => "deepseek",
        "mistral" => "mistralai",
        _ => return None,
    })
}

/// Spellings of one model id that a price table might use, most specific first.
fn candidates(provider: &str, model_id: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |id: String| {
        if !id.is_empty() && !out.contains(&id) {
            out.push(id);
        }
    };
    let trimmed = model_id.trim();
    let id = trimmed.strip_prefix("models/").unwrap_or(trimmed);
    let lowered = id.to_lowercase();
    add(id.to_owned());
    add(lowered.clone());
    if provider == "anthropic" {
        add(lowered.replace('.', "-"));
    }
    if provider == "openrouter" {
        let routing = Regex::new(":(online|nitro|floor|exacto)$").expect("valid pattern");
        add(routing.replace(id, "").into_owned());
    }
    for suffix in ["-[0-9]{8}$", "-[0-9]{4}-[0-9]{2}-[0-9]{2}$", "-latest$"] {
        let stripped = Regex::new(suffix)
            .expect("valid pattern")
            .replace(&lowered, "")
            .into_owned();
        if stripped != lowered {
            add(stripped.clone());
            if provider == "anthropic" {
                add(stripped.replace('.', "-"));
            }
        }
    }
    out
}

impl PriceTable {
    pub fn bundled() -> Option<Self> {
        serde_json::from_str(BUNDLED).ok()
    }

    /// The price of a model, or None when the table has none. A miss is never a zero price.
    pub fn lookup(&self, provider: &str, model_id: &str) -> Option<&PriceEntry> {
        if provider.is_empty() || model_id.is_empty() {
            return None;
        }
        let ids = candidates(provider, model_id);
        let own = self.providers.get(provider);
        if let Some(hit) = own.and_then(|own| ids.iter().find_map(|id| own.get(id))) {
            return Some(hit);
        }
        let prefix = openrouter_vendor(provider)?;
        let routed = self.providers.get("openrouter")?;
        ids.iter()
            .find_map(|id| routed.get(&format!("{prefix}/{id}")))
    }
}

struct Rates {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
    reasoning: f64,
}

/// The rates for a request whose prompt had `prompt_tokens` tokens. The highest tier it passes wins.
fn rates_for(price: &PriceEntry, prompt_tokens: u64) -> Rates {
    let mut tier: Option<&PriceTier> = None;
    for candidate in &price.tiers {
        let higher = tier.is_none_or(|t| candidate.above_input_tokens > t.above_input_tokens);
        if prompt_tokens as f64 > candidate.above_input_tokens && higher {
            tier = Some(candidate);
        }
    }
    let rate = |pick: fn(&PriceTier) -> Option<f64>, base: f64| tier.and_then(pick).unwrap_or(base);
    let input = rate(|t| t.input_per_m, price.input_per_m);
    let output = rate(|t| t.output_per_m, price.output_per_m);
    Rates {
        input,
        output,
        cache_read: rate(
            |t| t.cache_read_per_m,
            price.cache_read_per_m.unwrap_or(input),
        ),
        cache_write: rate(
            |t| t.cache_write_per_m,
            price.cache_write_per_m.unwrap_or(input),
        ),
        reasoning: rate(
            |t| t.reasoning_per_m,
            price.reasoning_per_m.unwrap_or(output),
        ),
    }
}

/// Rounds as `Math.round` does for the non-negative amounts priced here.
fn whole(amount: f64) -> u64 {
    amount.round().max(0.0) as u64
}

/// One request. A tier applies per request, so a turn of several passes is priced pass by pass and summed.
pub fn cost_of(usage: &TokenUsage, price: Option<&PriceEntry>) -> Cost {
    let reported = usage.cost_usd.map(|usd| whole(usd * 1e6));
    let Some(price) = price else {
        return match reported {
            Some(micros) => Cost {
                micros: Some(micros),
                parts: None,
                source: CostSource::Reported,
            },
            None => UNKNOWN_COST,
        };
    };
    let r = rates_for(price, usage.input + usage.cache_read + usage.cache_write);
    let parts = CostParts {
        input: usage.input as f64 * r.input,
        cache_read: usage.cache_read as f64 * r.cache_read,
        cache_write: usage.cache_write as f64 * r.cache_write,
        output: usage.output as f64 * r.output,
        reasoning: usage.reasoning as f64 * r.reasoning,
    };
    let total = parts.input + parts.cache_read + parts.cache_write + parts.output + parts.reasoning;
    // Six decimals first, as toFixed(6) does: float noise must not tip a half micro-dollar the wrong way.
    let fixed: f64 = format!("{total:.6}").parse().unwrap_or(total);
    Cost {
        micros: Some(reported.unwrap_or_else(|| whole(fixed))),
        parts: Some(parts),
        source: if reported.is_some() {
            CostSource::Reported
        } else {
            CostSource::Table
        },
    }
}

/// Several passes of one turn, each priced on its own. Unknown if any pass is: a partial sum would understate.
pub fn cost_of_passes(passes: &[TokenUsage], price: Option<&PriceEntry>) -> Cost {
    if passes.is_empty() {
        return UNKNOWN_COST;
    }
    let mut micros = 0;
    let mut parts = Some(CostParts::default());
    let mut source = CostSource::Table;
    for pass in passes {
        let cost = cost_of(pass, price);
        let Some(pass_micros) = cost.micros else {
            return UNKNOWN_COST;
        };
        micros += pass_micros;
        if cost.source == CostSource::Reported {
            source = CostSource::Reported;
        }
        parts = match (parts, cost.parts) {
            (Some(sum), Some(add)) => Some(CostParts {
                input: sum.input + add.input,
                cache_read: sum.cache_read + add.cache_read,
                cache_write: sum.cache_write + add.cache_write,
                output: sum.output + add.output,
                reasoning: sum.reasoning + add.reasoning,
            }),
            _ => None,
        };
    }
    Cost {
        micros: Some(micros),
        parts,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_table_prices_by_every_spelling() {
        let table = PriceTable::bundled().expect("the bundled table parses");
        let exact = table.lookup("anthropic", "claude-sonnet-4-5");
        assert!(exact.is_some());
        assert_eq!(table.lookup("anthropic", "Claude-Sonnet-4.5-latest"), exact);
        assert_eq!(
            table.lookup("anthropic", "claude-sonnet-4-5-20250929"),
            exact
        );
        assert_eq!(table.lookup("custom", "qwen3.8-27b"), None);
        assert_eq!(table.lookup("openai", "no-such-model"), None);
    }
}
