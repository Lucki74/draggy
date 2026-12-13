//! One turn's money under the "core" runtime: whether the budget lets it send, what it has spent, the rows it saves
//! and the cost its reply shows. The parent's host and its children's hosts share one per turn, as the TypeScript
//! task manager's closures over `priceTurn`, `checkBudget` and `childCosts` do (`app/src/agent/taskManager.ts`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::GenerationMetrics;
use draggy_agent::budget::{
    BudgetSettings, BudgetSources, PeriodStarts, ProviderInstance, RunningSpend, SpendRow,
    budget_stop,
};
use draggy_agent::pricing::{TurnCost, running_spend, turn_cost, with_child_costs};
use draggy_agent::task_manager::MetricRow;
use draggy_providers::cost::PriceTable;
use draggy_providers::types::TokenUsage;
use draggy_storage::{MetricInput, Storage};
use serde_json::{Value, json};

/// Where prices and providers come from. Both are read on every use, as the window's pricer reads them: a provider
/// added or a table refreshed during a turn counts from that moment.
pub trait Prices: Send + Sync {
    fn table(&self) -> Option<Arc<PriceTable>>;
    fn instances(&self) -> Vec<ProviderInstance>;
}

/// What a turn's money starts from, read when the turn starts.
pub struct SpendStart {
    pub chat_id: String,
    pub workspace_id: String,
    /// The turn's model, which spend with no model of its own was spent on.
    pub model: String,
    /// The budgets as the window last sent them; later changes apply from the next turn.
    pub budgets: Option<BudgetSettings>,
    /// "Continue anyway": this turn has no per-pass cap, and its children are still checked before they start.
    pub overridden: bool,
}

pub struct TurnSpend {
    start: SpendStart,
    storage: Option<Arc<Storage>>,
    prices: Arc<dyn Prices>,
    /// What this turn's children on other models cost, for the reply's figure.
    children: Mutex<Vec<TurnCost>>,
}

impl std::fmt::Debug for TurnSpend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TurnSpend")
            .field("model", &self.start.model)
            .field("overridden", &self.start.overridden)
            .finish_non_exhaustive()
    }
}

impl TurnSpend {
    pub fn new(start: SpendStart, storage: Option<Arc<Storage>>, prices: Arc<dyn Prices>) -> Self {
        Self {
            start,
            storage,
            prices,
            children: Mutex::new(Vec::new()),
        }
    }

    /// `budgetStop`: why a send through `model` must stop, with `running` spent and not saved yet. A store that
    /// cannot be read lets the send go, as a failed lookup does in the window.
    pub fn check(&self, model: &str, running: &[RunningSpend]) -> Option<String> {
        let budgets = self
            .start
            .budgets
            .as_ref()
            .filter(|budgets| budgets.enabled)?;
        let instances = self.prices.instances();
        draggy_agent::budget::billed_instance(model, &instances)?;
        let storage = self.storage.as_ref()?;
        let now = now_ms();
        let read = storage
            .local_period_starts(now)
            .and_then(|(daily, monthly)| {
                let rows = storage.list_metrics(monthly)?;
                Ok((PeriodStarts { daily, monthly }, rows))
            });
        let (starts, rows) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(target: "agent.budget", %error, "an unreadable budget never blocks a send");
                return None;
            }
        };
        let rows: Vec<SpendRow> = rows
            .into_iter()
            .map(|row| SpendRow {
                recorded_at: row.recorded_at,
                provider_id: row.provider_id,
                kind: row.kind,
                cost_micros: row.cost_micros.map(|micros| micros as f64),
            })
            .collect();
        let sources = BudgetSources {
            rows: &rows,
            instances: &instances,
            now,
            starts,
        };
        budget_stop(model, Some(budgets), running, &sources)
    }

    /// The per-pass check: what the turn spent so far, each entry priced on its own model as its row will be.
    pub fn pass(&self, sending: &str, spent: &[GenerationMetrics]) -> Option<String> {
        if self.start.overridden {
            return None;
        }
        let instances = self.prices.instances();
        let table = self.prices.table();
        let running = running_spend(&self.start.model, spent, &instances, table.as_deref());
        self.check(sending, &running)
    }

    /// A child turn on another model than the parent's ended: it gets its own row now, and its cost joins the
    /// reply's figure. Its tool calls count in the parent's row and its time is inside the parent's task.
    pub fn child_ended(&self, metrics: &GenerationMetrics) {
        let cost = self.cost(
            &metrics.model,
            metrics.prompt_tokens,
            metrics.response_tokens,
            &metrics.pass_usage,
        );
        self.record(
            json!({
                "recordedAt": now_ms(),
                "workspaceId": self.start.workspace_id,
                "chatId": self.start.chat_id,
                "model": metrics.model,
                "promptTokens": metrics.prompt_tokens,
                "responseTokens": metrics.response_tokens,
                "responseMs": metrics.response_ms,
                "firstTokenMs": metrics.time_to_first_token_ms,
                "loadMs": metrics.load_ms,
                "taskMs": 0,
                "loops": 0,
                "tools": {},
            }),
            &cost,
        );
        self.children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(cost);
    }

    /// The turn ended with `row`: it is priced and saved, stopped or not. Returns what the reply shows, children on
    /// other models included, or None for a stopped turn.
    pub fn finished(&self, row: &MetricRow) -> Option<TurnCost> {
        let cost = self.cost(
            &row.model,
            row.prompt_tokens,
            row.response_tokens,
            &row.pass_usage,
        );
        let mut saved = serde_json::to_value(row).unwrap_or(Value::Null);
        if let Value::Object(fields) = &mut saved {
            fields.remove("passUsage");
        }
        self.record(saved, &cost);
        if row.aborted {
            return None;
        }
        let children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        with_child_costs(Some(&cost), &children)
    }

    /// `costFields` against the table and providers as they are now.
    fn cost(&self, model: &str, prompt: f64, response: f64, passes: &[TokenUsage]) -> TurnCost {
        let instances = self.prices.instances();
        turn_cost(
            model,
            prompt,
            response,
            passes,
            &instances,
            self.prices.table().as_deref(),
        )
    }

    /// Saves a row through the same reading `metrics:record` gives the window's. A failed save never fails the turn.
    fn record(&self, mut row: Value, cost: &TurnCost) {
        let Some(storage) = &self.storage else {
            return;
        };
        if let (Value::Object(fields), Ok(Value::Object(cost))) =
            (&mut row, serde_json::to_value(cost))
        {
            fields.extend(cost);
        }
        let saved = serde_json::from_value::<MetricInput>(row)
            .map_err(|error| error.to_string())
            .and_then(|input| {
                storage
                    .record_metric(&input)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = saved {
            tracing::warn!(target: "agent.budget", %error, "a turn's row was not saved");
        }
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_millis() as f64)
}
