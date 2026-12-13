//! Prices a finished turn: who answered, who pays and what it cost. Ported from `costFields` and `withChildCosts` in
//! `src/stats/pricing.ts`, held to `shared/fixtures/cost/turnCost.json`. Pure: the host finds the instance and table.

use draggy_providers::cost::{CostSource, PriceTable, cost_of_passes};
use draggy_providers::types::{TokenUsage, UsageSource};
use serde::{Deserialize, Serialize};

use crate::agent_loop::GenerationMetrics;
use crate::budget::{ProviderInstance, RunningSpend, remote_ref};

/// Who pays: `billed` is an API key, `account` is a plan (value shown, nothing charged), `local` costs nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostKind {
    Billed,
    Account,
    Local,
}

/// Where a turn's dollar figure came from. `estimated` is a table price on token counts the loop guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PriceSource {
    Reported,
    Table,
    Estimated,
    Unknown,
}

/// What a turn used and cost, as a metrics row records it. Every key is written, absent ones as null.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCost {
    #[serde(default)]
    pub provider_id: Option<String>,
    pub kind: CostKind,
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default)]
    pub cache_write_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub reasoning_tokens: Option<u64>,
    /// Whole micro-dollars, or None when no price is known: zero would read as free.
    #[serde(default)]
    pub cost_micros: Option<u64>,
    #[serde(default)]
    pub cost_source: Option<PriceSource>,
    /// When the price table was built, for a figure worked out from it.
    #[serde(default)]
    pub price_updated_at: Option<String>,
}

/// Provider kind to cost kind. The built-in engine has no provider and is local.
pub fn cost_kind_of(kind: Option<&str>) -> CostKind {
    match kind {
        Some("cloud") => CostKind::Billed,
        Some("account") => CostKind::Account,
        _ => CostKind::Local,
    }
}

/// The price-table provider an instance is priced under, or None when the table cannot know it (a custom server).
/// An account login is priced at its vendor's own API list.
pub fn price_provider_of(instance: Option<&ProviderInstance>) -> Option<&str> {
    let instance = instance?;
    let provider = instance.r#type.as_deref();
    match instance.kind.as_deref() {
        Some("account") => match provider {
            Some("chatgpt") => Some("openai"),
            Some("claude") => Some("anthropic"),
            Some("google") => Some("gemini"),
            _ => None,
        },
        Some("cloud") => provider.filter(|provider| *provider != "custom"),
        _ => None,
    }
}

/// What a turn on `model` used and cost. A built-in or local model is `local` and carries no cost, so it never reads
/// as a bill. With no `pass_usage`, a paid turn is priced as one pass of the loop's own counts, as an estimate.
pub fn cost_fields(
    model: &str,
    prompt_tokens: f64,
    response_tokens: f64,
    pass_usage: &[TokenUsage],
    instance: Option<&ProviderInstance>,
    table: Option<&PriceTable>,
) -> TurnCost {
    let remote = remote_ref(model);
    let kind = match remote {
        Some(_) => cost_kind_of(instance.and_then(|instance| instance.kind.as_deref())),
        None => CostKind::Local,
    };
    // The loop's counts are whole: engine counts and rounded estimates, so the cast changes only the type.
    let estimate = [TokenUsage {
        input: prompt_tokens as u64,
        output: response_tokens as u64,
        source: UsageSource::Estimated,
        ..TokenUsage::default()
    }];
    let passes: &[TokenUsage] = match (pass_usage.is_empty(), kind) {
        (false, _) => pass_usage,
        (true, CostKind::Local) => &[],
        (true, _) => &estimate,
    };
    let total = |bucket: fn(&TokenUsage) -> u64| {
        (!passes.is_empty()).then(|| passes.iter().map(bucket).sum())
    };
    let mut fields = TurnCost {
        provider_id: remote.map(|(instance_id, _)| instance_id.to_owned()),
        kind,
        input_tokens: total(|pass| pass.input),
        cache_read_tokens: total(|pass| pass.cache_read),
        cache_write_tokens: total(|pass| pass.cache_write),
        output_tokens: total(|pass| pass.output),
        reasoning_tokens: total(|pass| pass.reasoning),
        cost_micros: None,
        cost_source: None,
        price_updated_at: None,
    };
    // A local engine has nothing to price; the stats page works out "what it would have cost" on its own.
    let Some((_, model_id)) = remote.filter(|_| kind != CostKind::Local) else {
        return fields;
    };

    let price = price_provider_of(instance)
        .zip(table)
        .and_then(|(provider, table)| table.lookup(provider, model_id));
    let cost = cost_of_passes(passes, price);
    let estimated = passes
        .iter()
        .any(|pass| pass.source == UsageSource::Estimated);
    fields.cost_micros = cost.micros;
    fields.cost_source = Some(match cost.source {
        // An estimated token count makes the dollar figure an estimate too; the stats page shows it with a "~".
        CostSource::Table if estimated => PriceSource::Estimated,
        CostSource::Table => PriceSource::Table,
        CostSource::Reported => PriceSource::Reported,
        CostSource::Unknown => PriceSource::Unknown,
    });
    if cost.source == CostSource::Table {
        fields.price_updated_at = table.and_then(|table| table.generated_at.clone());
    }
    fields
}

/// `createTurnPricer().price`: `cost_fields` with the instance the model names looked up among `instances`.
pub fn turn_cost(
    model: &str,
    prompt_tokens: f64,
    response_tokens: f64,
    pass_usage: &[TokenUsage],
    instances: &[ProviderInstance],
    table: Option<&PriceTable>,
) -> TurnCost {
    let instance =
        remote_ref(model).and_then(|(id, _)| instances.iter().find(|instance| instance.id == id));
    cost_fields(
        model,
        prompt_tokens,
        response_tokens,
        pass_usage,
        instance,
        table,
    )
}

/// What a turn has spent so far as the per-pass check counts it, as `runningSpend` in `budgetGuard.ts`: each entry
/// priced on its own model, `turn_model` for one with none, and an unknown price counting nothing.
pub fn running_spend(
    turn_model: &str,
    spent: &[GenerationMetrics],
    instances: &[ProviderInstance],
    table: Option<&PriceTable>,
) -> Vec<RunningSpend> {
    spent
        .iter()
        .map(|metrics| {
            let model = if metrics.model.is_empty() {
                turn_model
            } else {
                &metrics.model
            };
            let cost = turn_cost(
                model,
                metrics.prompt_tokens,
                metrics.response_tokens,
                &metrics.pass_usage,
                instances,
                table,
            );
            RunningSpend {
                model: model.to_string(),
                cost_micros: cost.cost_micros.map_or(0.0, |micros| micros as f64),
            }
        })
        .collect()
}

fn is_priced(cost: &TurnCost) -> bool {
    cost.kind != CostKind::Local && cost.cost_micros.is_some()
}

/// A turn's cost with what its children on other models spent added in, so a local parent with cloud children does
/// not read as free. The sum keeps the first priced entry's provider and price date, as the reference does.
pub fn with_child_costs(own: Option<&TurnCost>, children: &[TurnCost]) -> Option<TurnCost> {
    let spent: Vec<&TurnCost> = children.iter().filter(|child| is_priced(child)).collect();
    // A billed turn with no known price stays unknown, since a partial figure would read as the whole.
    if spent.is_empty() || own.is_some_and(|own| own.kind != CostKind::Local && !is_priced(own)) {
        return own.cloned();
    }
    let all: Vec<&TurnCost> = own
        .filter(|own| is_priced(own))
        .into_iter()
        .chain(spent)
        .collect();
    let first = all[0];
    let sum = |bucket: fn(&TurnCost) -> Option<u64>| {
        Some(all.iter().map(|cost| bucket(cost).unwrap_or(0)).sum())
    };
    let any = |test: fn(&TurnCost) -> bool| all.iter().any(|cost| test(cost));
    Some(TurnCost {
        kind: if any(|cost| cost.kind == CostKind::Billed) {
            CostKind::Billed
        } else {
            CostKind::Account
        },
        cost_micros: sum(|cost| cost.cost_micros),
        cost_source: if any(|cost| cost.cost_source == Some(PriceSource::Estimated)) {
            Some(PriceSource::Estimated)
        } else {
            first.cost_source
        },
        input_tokens: sum(|cost| cost.input_tokens),
        cache_read_tokens: sum(|cost| cost.cache_read_tokens),
        cache_write_tokens: sum(|cost| cost.cache_write_tokens),
        output_tokens: sum(|cost| cost.output_tokens),
        reasoning_tokens: sum(|cost| cost.reasoning_tokens),
        ..first.clone()
    })
}
