//! Spending limits and the check before a paid send, ported from `src/stats/budget.ts` and `budgetStop`. Pure: the
//! host reads the rows, the providers and the clock, and works out where its local day and month start.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A budget turns to a warning at this share of its limit and blocks new cloud sends at the whole of it.
pub const BUDGET_WARN_RATIO: f64 = 0.8;

/// Shown to the user and classified by `classifyTurnError`; keep the two in step.
pub const BUDGET_ERROR_PREFIX: &str = "Budget reached";

const DAY_MS: f64 = 86_400_000.0;
const MINUTE_MS: f64 = 60_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BudgetPeriod {
    Daily,
    Monthly,
}

impl BudgetPeriod {
    fn name(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Monthly => "monthly",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BudgetScope {
    Global,
    Provider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BudgetState {
    Ok,
    Warn,
    Blocked,
}

/// Micro-dollar caps for one scope. None, zero or less means no cap for that period.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetLimits {
    #[serde(default)]
    pub daily_micros: Option<f64>,
    #[serde(default)]
    pub monthly_micros: Option<f64>,
}

impl BudgetLimits {
    fn of(&self, period: BudgetPeriod) -> Option<f64> {
        match period {
            BudgetPeriod::Daily => self.daily_micros,
            BudgetPeriod::Monthly => self.monthly_micros,
        }
    }
}

/// The user's budgets: one over every provider, and one per provider instance id.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub global: Option<BudgetLimits>,
    #[serde(default)]
    pub providers: Option<BTreeMap<String, BudgetLimits>>,
}

/// The fields of a saved metrics row that spending reads. A row without a number cost spent nothing.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendRow {
    pub recorded_at: f64,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub cost_micros: Option<f64>,
}

/// What the turn under way has spent on one model and not saved yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningSpend {
    pub model: String,
    pub cost_micros: f64,
}

/// A configured provider, as the guard and the pricer need it: `kind` "cloud" is billed, "account" and "local" never are.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInstance {
    pub id: String,
    /// The provider it is, such as "openai", "custom" or a login like "chatgpt"; prices are looked up under it.
    #[serde(default, rename = "type")]
    pub r#type: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

/// Where the local day and month containing the clock reading start, in epoch milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PeriodStarts {
    pub daily: f64,
    pub monthly: f64,
}

impl PeriodStarts {
    /// The starts in a zone a fixed `utc_offset_minutes` ahead of UTC, as `new Date(y, m, d)` gives them there.
    pub fn fixed_offset(now: f64, utc_offset_minutes: i32) -> Self {
        let offset = f64::from(utc_offset_minutes) * MINUTE_MS;
        let day = ((now + offset) / DAY_MS).floor();
        let (year, month, _) = civil_from_days(day as i64);
        let month_day = days_from_civil(year, month, 1) as f64;
        Self {
            daily: day * DAY_MS - offset,
            monthly: month_day * DAY_MS - offset,
        }
    }

    /// The starts in the system's zone, as `new Date(y, m, d)` gives them there. `offset_at` is local time minus UTC,
    /// in milliseconds, at an instant; None when it cannot be read.
    pub fn local(now: f64, offset_at: &mut dyn FnMut(f64) -> Option<f64>) -> Option<Self> {
        let day = ((now + offset_at(now)?) / DAY_MS).floor();
        let (year, month, _) = civil_from_days(day as i64);
        let month_day = days_from_civil(year, month, 1) as f64;
        Some(Self {
            daily: local_instant(day * DAY_MS, offset_at)?,
            monthly: local_instant(month_day * DAY_MS, offset_at)?,
        })
    }

    fn of(&self, period: BudgetPeriod) -> f64 {
        match period {
            BudgetPeriod::Daily => self.daily,
            BudgetPeriod::Monthly => self.monthly,
        }
    }
}

/// The instant a local wall-clock reading names, by JavaScript's rule: of two (clocks set back) the earlier, and one
/// skipped (clocks set forward) reads with the offset before the jump, so it lands the gap later.
fn local_instant(wall: f64, offset_at: &mut dyn FnMut(f64) -> Option<f64>) -> Option<f64> {
    // A clock change near the reading lies within this of it, on either side.
    const SPAN: f64 = 3.0 * 60.0 * MINUTE_MS;
    let guess = offset_at(wall)?;
    let before = offset_at(wall - guess - SPAN)?;
    let after = offset_at(wall - guess + SPAN)?;
    let mut first: Option<f64> = None;
    for offset in [before, after] {
        let at = wall - offset;
        if offset_at(at)? == offset {
            first = Some(first.map_or(at, |earlier| earlier.min(at)));
        }
    }
    Some(first.unwrap_or(wall - before))
}

/// Year, month and day of a count of days since 1970-01-01, in the proleptic Gregorian calendar.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Billed micro-dollars since `since`, for one provider or all of them.
pub fn spend_since(rows: &[SpendRow], since: f64, provider_id: Option<&str>) -> f64 {
    rows.iter()
        .filter(|row| row.kind.as_deref() == Some("billed") && row.recorded_at >= since)
        .filter(|row| provider_id.is_none_or(|id| row.provider_id.as_deref() == Some(id)))
        .filter_map(|row| row.cost_micros)
        // `sum` of no f64 is -0.0, which JavaScript formats as -$0.00.
        .fold(0.0, |total, cost| total + cost)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetStatus {
    pub state: BudgetState,
    pub scope: Option<BudgetScope>,
    pub period: Option<BudgetPeriod>,
    pub spent_micros: f64,
    pub limit_micros: f64,
    /// spent / limit of the limit that decided the state, 1 for a limit of 0; 0 when nothing is limited.
    pub ratio: f64,
}

const CLEAR: BudgetStatus = BudgetStatus {
    state: BudgetState::Ok,
    scope: None,
    period: None,
    spent_micros: 0.0,
    limit_micros: 0.0,
    ratio: 0.0,
};

/// The tightest limit that applies to a send through `provider_id`: the highest share used wins, so a provider cap
/// about to run out outranks a global one with room left.
pub fn check_budget(
    rows: &[SpendRow],
    budgets: Option<&BudgetSettings>,
    provider_id: Option<&str>,
    starts: PeriodStarts,
) -> BudgetStatus {
    let Some(budgets) = budgets.filter(|budgets| budgets.enabled) else {
        return CLEAR;
    };

    let global = budgets.global.unwrap_or_default();
    let mut candidates = vec![(BudgetScope::Global, global, None)];
    // An empty id is falsy in the reference, so it has no cap of its own.
    let provider_id = provider_id.filter(|id| !id.is_empty());
    if let Some(id) = provider_id
        && let Some(own) = budgets.providers.as_ref().and_then(|caps| caps.get(id))
    {
        candidates.push((BudgetScope::Provider, *own, Some(id)));
    }

    let mut worst = CLEAR;
    for (scope, limits, provider) in candidates {
        for period in [BudgetPeriod::Daily, BudgetPeriod::Monthly] {
            let Some(limit) = limits.of(period).filter(|limit| *limit >= 0.0) else {
                continue;
            };
            let spent = spend_since(rows, starts.of(period), provider);
            // A limit of 0 allows nothing, so it is reached before anything is spent.
            let ratio = if limit == 0.0 { 1.0 } else { spent / limit };
            if ratio > worst.ratio || worst.scope.is_none() {
                let state = if ratio >= 1.0 {
                    BudgetState::Blocked
                } else if ratio >= BUDGET_WARN_RATIO {
                    BudgetState::Warn
                } else {
                    BudgetState::Ok
                };
                worst = BudgetStatus {
                    state,
                    scope: Some(scope),
                    period: Some(period),
                    spent_micros: spent,
                    limit_micros: limit,
                    ratio,
                };
            }
        }
    }
    worst
}

/// The reason a send was stopped, in words the failed reply can show.
pub fn budget_message(
    status: &BudgetStatus,
    money: &dyn Fn(f64) -> String,
    provider_label: Option<&str>,
) -> String {
    let place = match provider_label.filter(|label| !label.is_empty()) {
        Some(label) if status.scope == Some(BudgetScope::Provider) => format!(" for {label}"),
        _ => String::new(),
    };
    let period = status.period.map_or("null", BudgetPeriod::name);
    format!(
        "{BUDGET_ERROR_PREFIX}{place}: {} of {} {period} limit spent.",
        money(status.spent_micros),
        money(status.limit_micros),
    )
}

/// Micro-dollars as en-US dollars in every locale: "$1,234.50". The shortest decimal rounds half up to cents, as
/// `Intl.NumberFormat("en-US")` does in `budget.ts`; the two part only past about $72 trillion.
pub fn dollars(micros: f64) -> String {
    if !(micros > 0.0 && micros.is_finite()) {
        return "$0.00".to_string();
    }
    let amount = micros / 1e6;
    // Under a cent, decided before any rounding, so 0.009 is not shown as a whole cent.
    if micros < 10_000.0 {
        return "<$0.01".to_string();
    }
    // Display writes the shortest decimal that reads back as the same double, never in exponent form.
    let shortest = amount.to_string();
    let (whole, fraction) = shortest.split_once('.').unwrap_or((&shortest, ""));
    let fraction = format!("{fraction:0<3}");
    let mut cents: Vec<u8> = format!("{whole}{}", &fraction[..2]).into_bytes();
    if fraction.as_bytes()[2] >= b'5' {
        let carried = cents.iter().rposition(|digit| *digit != b'9');
        for digit in &mut cents[carried.map_or(0, |at| at + 1)..] {
            *digit = b'0';
        }
        match carried {
            Some(at) => cents[at] += 1,
            None => cents.insert(0, b'1'),
        }
    }
    let (whole, cents) = cents.split_at(cents.len() - 2);
    let mut text = String::from("$");
    for (index, digit) in whole.iter().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(char::from(*digit));
    }
    text.push('.');
    text.extend(cents.iter().map(|digit| char::from(*digit)));
    text
}

/// The instance and model ids of a `@instance/model` name, as `parseRef` splits it; None for the built-in engine.
/// Only the first slash splits, since a model id may hold one.
pub(crate) fn remote_ref(model: &str) -> Option<(&str, &str)> {
    let rest = model.strip_prefix('@')?;
    Some(rest.split_once('/').unwrap_or((rest, "")))
}

/// What the host read for one budget check: the rows saved since the month began, the configured providers, the
/// clock and where its day and month start.
pub struct BudgetSources<'a> {
    pub rows: &'a [SpendRow],
    pub instances: &'a [ProviderInstance],
    pub now: f64,
    pub starts: PeriodStarts,
}

/// The provider a send through `model` bills, or None for the built-in engine, a local provider and an account login,
/// which no budget ever stops.
pub fn billed_instance<'a>(
    model: &str,
    instances: &'a [ProviderInstance],
) -> Option<&'a ProviderInstance> {
    let (instance_id, _) = remote_ref(model)?;
    instances
        .iter()
        .find(|item| item.id == instance_id)
        .filter(|item| item.kind.as_deref() == Some("cloud"))
}

/// The English words when a send through `model` must stop, or None when it may go ahead, as `budget_verdict` decides.
pub fn budget_stop(
    model: &str,
    budgets: Option<&BudgetSettings>,
    running: &[RunningSpend],
    sources: &BudgetSources,
) -> Option<String> {
    budget_verdict(model, budgets, running, sources).map(|stop| stop.message())
}

/// The limit that stops a send through `model`, or None when it may go ahead. Local models and account logins are
/// never stopped. `running` is what the turn under way has spent and not saved, each on its own provider.
pub fn budget_verdict(
    model: &str,
    budgets: Option<&BudgetSettings>,
    running: &[RunningSpend],
    sources: &BudgetSources,
) -> Option<BudgetStop> {
    if !budgets.is_some_and(|budgets| budgets.enabled) {
        return None;
    }
    let instance = billed_instance(model, sources.instances)?;
    let instance_id = instance.id.as_str();

    // The turn under way as the rows it will be saved as, so every limit counts it the way it counts saved turns.
    let unsaved = running.iter().filter_map(|spend| {
        let (provider, _) = remote_ref(&spend.model)?;
        (spend.cost_micros > 0.0).then(|| SpendRow {
            recorded_at: sources.now,
            provider_id: Some(provider.to_string()),
            kind: Some("billed".to_string()),
            cost_micros: Some(spend.cost_micros),
        })
    });
    let all: Vec<SpendRow> = sources.rows.iter().cloned().chain(unsaved).collect();
    let status = check_budget(&all, budgets, Some(instance_id), sources.starts);
    if status.state != BudgetState::Blocked {
        return None;
    }
    Some(BudgetStop {
        status,
        label: instance.label.clone(),
    })
}

/// The person's sentence for each period, with and without the provider's name: keys the window sends in every
/// language.
pub const BUDGET_WORDS: [&str; 4] = [
    "budgetReachedDaily",
    "budgetReachedMonthly",
    "budgetReachedDailyFor",
    "budgetReachedMonthlyFor",
];

/// A limit that stops a send: which one, and the provider it names.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetStop {
    pub status: BudgetStatus,
    pub label: Option<String>,
}

impl BudgetStop {
    /// The English sentence the model reads, in a subagent's summary or a refused subagent's tool result.
    pub fn message(&self) -> String {
        budget_message(&self.status, &dollars, self.label.as_deref())
    }

    /// The sentence the person reads on the failed reply, as `budgetShown` writes it: `text` gives the words of one
    /// key, and the amounts stay en-US dollars, filled in literally.
    pub fn shown(&self, text: &dyn Fn(&str) -> String) -> String {
        let label = self
            .label
            .as_deref()
            .filter(|label| !label.is_empty() && self.status.scope == Some(BudgetScope::Provider));
        let monthly = usize::from(self.status.period == Some(BudgetPeriod::Monthly));
        let key = BUDGET_WORDS[monthly + if label.is_some() { 2 } else { 0 }];
        let spent = dollars(self.status.spent_micros);
        let limit = dollars(self.status.limit_micros);
        let values = [
            ("spent", spent.as_str()),
            ("limit", limit.as_str()),
            ("provider", label.unwrap_or_default()),
        ];
        fill(&text(key), &values)
    }
}

/// `{name}` slots filled in one pass, so a value is never read as a slot itself; an unknown slot stays as written.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let slot = after.find('}').map(|close| &after[..close]);
        match slot.filter(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|letter| letter.is_ascii_alphanumeric() || letter == '_')
        }) {
            Some(name) => {
                let value = values.iter().find(|(slot, _)| *slot == name);
                out.push_str(value.map_or(&rest[open..open + name.len() + 2], |(_, value)| *value));
                rest = &after[name.len() + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_sends_every_word_the_stop_is_written_in() {
        let list: serde_json::Value =
            serde_json::from_str(include_str!("../../../../shared/strings/view.json"))
                .expect("list");
        let keys: Vec<&str> = list["keys"]
            .as_array()
            .expect("keys")
            .iter()
            .filter_map(|key| key.as_str())
            .collect();
        for word in BUDGET_WORDS {
            assert!(
                keys.contains(&word),
                "{word} is not in shared/strings/view.json"
            );
        }
    }

    #[test]
    fn a_provider_name_is_filled_in_as_written() {
        let stop = BudgetStop {
            status: BudgetStatus {
                state: BudgetState::Blocked,
                scope: Some(BudgetScope::Provider),
                period: Some(BudgetPeriod::Daily),
                spent_micros: 20_000.0,
                limit_micros: 10_000.0,
                ratio: 2.0,
            },
            label: Some("$& {limit} $1".to_string()),
        };
        let text = |key: &str| format!("{key}: {{provider}} {{spent}} {{limit}} {{other}}");
        assert_eq!(
            stop.shown(&text),
            "budgetReachedDailyFor: $& {limit} $1 $0.02 $0.01 {other}"
        );
    }

    #[test]
    fn a_fixed_offset_day_and_month_start_at_local_midnight() {
        // 2026-03-01T02:00Z is still 28 February at UTC-5.
        let now = 1_772_330_400_000.0;
        let starts = PeriodStarts::fixed_offset(now, -300);
        assert_eq!(starts.daily, 1_772_254_800_000.0);
        assert_eq!(starts.monthly, 1_769_922_000_000.0);
        let utc = PeriodStarts::fixed_offset(now, 0);
        assert_eq!(utc.daily, 1_772_323_200_000.0);
        assert_eq!(utc.monthly, utc.daily);
    }

    #[test]
    fn calendar_round_trips_across_leap_and_era_edges() {
        for days in [-719_468, -1, 0, 59, 10_956, 11_016, 20_513, 2_932_896] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn no_spend_is_positive_zero() {
        let budgets = BudgetSettings {
            enabled: true,
            global: Some(BudgetLimits {
                daily_micros: Some(1_000_000.0),
                monthly_micros: None,
            }),
            providers: None,
        };
        let status = check_budget(
            &[],
            Some(&budgets),
            None,
            PeriodStarts::fixed_offset(0.0, 0),
        );
        assert!(!status.spent_micros.is_sign_negative());
        assert!(!status.ratio.is_sign_negative());
    }
}
