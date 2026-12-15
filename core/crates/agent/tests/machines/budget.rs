//! The spend cap: `budgetGuard` cases through `draggy_agent::budget`. A case's `utcOffsetMinutes` sets the zone
//! the day and month start in, as the TypeScript driver sets `TZ`.

use draggy_agent::agent_loop::GenerationMetrics;
use draggy_agent::budget::ProviderInstance;
use draggy_agent::budget::{
    BUDGET_ERROR_PREFIX, BUDGET_WARN_RATIO, BudgetPeriod, BudgetSettings, BudgetSources,
    BudgetStatus, PeriodStarts, RunningSpend, SpendRow, budget_message, budget_stop,
    budget_verdict, check_budget, dollars, spend_since,
};
use draggy_agent::pricing::running_spend;
use draggy_providers::cost::PriceTable;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn field<T: DeserializeOwned + Default>(input: &Value, name: &str) -> T {
    match input.get(name) {
        None | Some(Value::Null) => T::default(),
        Some(value) => serde_json::from_value(value.clone())
            .unwrap_or_else(|error| panic!("bad {name}: {error}")),
    }
}

fn micros(amount: f64) -> String {
    format!("{} micros", draggy_agent::json::stringify(&json!(amount)))
}

pub fn drive(input: &Value) -> Value {
    let now = input["now"].as_f64().unwrap_or(0.0);
    let offset = input["utcOffsetMinutes"].as_i64().unwrap_or(0) as i32;
    let starts = PeriodStarts::fixed_offset(now, offset);
    let rows: Vec<SpendRow> = field(input, "rows");
    let budgets: Option<BudgetSettings> = field(input, "budgets");
    match input["op"].as_str().unwrap_or_default() {
        "constants" => json!({
            "BUDGET_WARN_RATIO": BUDGET_WARN_RATIO,
            "BUDGET_ERROR_PREFIX": BUDGET_ERROR_PREFIX,
        }),
        "periodStart" => match field::<Option<BudgetPeriod>>(input, "period") {
            Some(BudgetPeriod::Daily) => json!(starts.daily),
            _ => json!(starts.monthly),
        },
        // The system's zone around one clock change, as the case's zone has it: its offset before and after.
        "localPeriodStarts" => {
            let change = &input["change"];
            let at = change["at"].as_f64().unwrap_or_default();
            let minutes = |key: &str| change[key].as_f64().unwrap_or_default() * 60_000.0;
            let (before, after) = (
                minutes("offsetBeforeMinutes"),
                minutes("offsetAfterMinutes"),
            );
            let mut offset_at = |instant: f64| Some(if instant < at { before } else { after });
            let starts = PeriodStarts::local(now, &mut offset_at).expect("starts");
            json!({ "daily": starts.daily, "monthly": starts.monthly })
        }
        "spendSince" => {
            let provider: Option<String> = field(input, "providerId");
            let since = input["since"].as_f64().unwrap_or(0.0);
            json!(spend_since(&rows, since, provider.as_deref()))
        }
        "checkBudget" => {
            let provider: Option<String> = field(input, "providerId");
            let status = check_budget(&rows, budgets.as_ref(), provider.as_deref(), starts);
            serde_json::to_value(status).unwrap_or_default()
        }
        "budgetMessage" => {
            let status: BudgetStatus = serde_json::from_value(input["status"].clone())
                .unwrap_or_else(|error| panic!("bad status: {error}"));
            let label: Option<String> = field(input, "providerLabel");
            json!(budget_message(&status, &micros, label.as_deref()))
        }
        // The writer takes no locale, so a case's `systemLocale` has nothing to reach on this side.
        "dollars" => json!(dollars(input["micros"].as_f64().unwrap_or(f64::NAN))),
        // The per-pass check as the host composes it: the turn's spend priced, then the budget with that counted.
        // The failed reply's two lines: the headline the window shows for the kind, and the sentence in the case's
        // words, as the window sends them with its view.
        "budgetFailure" => {
            let words: BTreeMap<String, String> = field(input, "strings");
            let text = |key: &str| {
                words
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| panic!("no words for {key}"))
            };
            let instances = field::<Vec<_>>(input, "instances");
            let sources = BudgetSources {
                rows: &rows,
                instances: &instances,
                now,
                starts,
            };
            let model = input["model"].as_str().unwrap_or_default();
            let stop = budget_verdict(model, budgets.as_ref(), &[], &sources)
                .expect("the case stops the send");
            json!({ "headline": text("errorKindBudget"), "sentence": stop.shown(&text) })
        }
        "passStop" => {
            let instances: Vec<ProviderInstance> = field(input, "instances");
            let table: Option<PriceTable> = field(input, "table");
            let spent: Vec<GenerationMetrics> = input["spent"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|entry| {
                    let mut metrics =
                        serde_json::to_value(GenerationMetrics::default()).unwrap_or_default();
                    if let (Value::Object(all), Value::Object(given)) = (&mut metrics, entry) {
                        all.extend(given.clone());
                    }
                    serde_json::from_value(metrics)
                        .unwrap_or_else(|error| panic!("bad spent: {error}"))
                })
                .collect();
            let turn_model = input["turnModel"].as_str().unwrap_or_default();
            let running = running_spend(turn_model, &spent, &instances, table.as_ref());
            let sources = BudgetSources {
                rows: &rows,
                instances: &instances,
                now,
                starts,
            };
            let sending = input["sending"].as_str().unwrap_or_default();
            json!(budget_stop(sending, budgets.as_ref(), &running, &sources))
        }
        "budgetStop" => {
            let running: Vec<RunningSpend> = field(input, "running");
            let instances = field::<Vec<_>>(input, "instances");
            let sources = BudgetSources {
                rows: &rows,
                instances: &instances,
                now,
                starts,
            };
            let model = input["model"].as_str().unwrap_or_default();
            json!(budget_stop(model, budgets.as_ref(), &running, &sources))
        }
        other => panic!("no budget case for {other}"),
    }
}
