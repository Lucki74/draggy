//! A subscription plan's usage limits in one shape for Claude and Codex: one bar per window the vendor reports.
//! Adapted from T3 Code (github.com/pingdotgg/t3code, MIT, Copyright (c) 2026 T3 Tools Inc.; see LICENSE-t3code).

use serde::Serialize;
use serde_json::Value;

const SESSION_MINS: u32 = 5 * 60;
const WEEK_MINS: u32 = 7 * 24 * 60;
const MONTH_MINS: u32 = 30 * 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LimitKind {
    Session,
    Weekly,
    Monthly,
}

/// Money in minor units, as the vendor reports a capped spend: 340 with exponent 2 is 3.40.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Spend {
    pub used_minor: u64,
    pub limit_minor: u64,
    pub currency: String,
    pub exponent: u32,
}

/// One limit window. The page builds the label from `kind` and `model`, so the wording stays translated.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanLimit {
    pub id: String,
    pub kind: LimitKind,
    pub model: Option<String>,
    pub used_percent: f64,
    /// Seconds since the epoch.
    pub resets_at: Option<i64>,
    pub window_mins: Option<u32>,
    pub spend: Option<Spend>,
}

impl PlanLimit {
    fn new(
        id: &str,
        kind: LimitKind,
        used: f64,
        resets_at: Option<i64>,
        mins: Option<u32>,
    ) -> Self {
        Self {
            id: id.to_owned(),
            kind,
            model: None,
            used_percent: clamp_percent(used),
            resets_at,
            window_mins: mins,
            spend: None,
        }
    }
}

pub fn clamp_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Session rows first, then weekly, then monthly; ties by id so the order never shuffles between reads.
fn sorted(mut limits: Vec<PlanLimit>) -> Vec<PlanLimit> {
    limits.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.id.cmp(&b.id)));
    limits
}

/// Claude Code's `get_usage` answer, percentages already 0 to 100. None when the account has no plan limits.
pub fn claude_limits(response: &Value) -> Option<Vec<PlanLimit>> {
    let rate = response
        .get("rate_limits")
        .filter(|rate| rate.is_object())?;
    if response
        .get("rate_limits_available")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return None;
    }
    let mut limits = Vec::new();
    for (id, kind, mins) in [
        ("five_hour", LimitKind::Session, SESSION_MINS),
        ("seven_day", LimitKind::Weekly, WEEK_MINS),
    ] {
        let window = &rate[id];
        if let Some(used) = window["utilization"].as_f64() {
            limits.push(PlanLimit::new(
                id,
                kind,
                used,
                iso_seconds(&window["resets_at"]),
                Some(mins),
            ));
        }
    }
    for entry in rate["model_scoped"].as_array().into_iter().flatten() {
        let (Some(name), Some(used)) = (
            entry["display_name"].as_str(),
            entry["utilization"].as_f64(),
        ) else {
            continue;
        };
        let id = format!("seven_day_{}", scope_token(name));
        let resets_at = iso_seconds(&entry["resets_at"]);
        let mut limit = PlanLimit::new(&id, LimitKind::Weekly, used, resets_at, Some(WEEK_MINS));
        limit.model = Some(name.to_owned());
        limits.push(limit);
    }
    if let Some(limit) = extra_usage(rate) {
        limits.push(limit);
    }
    Some(sorted(limits))
}

/// "Fable" gives "fable": the id a model-scoped week keeps between reads.
fn scope_token(name: &str) -> String {
    let mut token = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            token.push(c);
        } else if !token.ends_with('_') {
            token.push('_');
        }
    }
    token
}

/// Extra usage as one monthly row. `spend` is exact; `extra_usage` is the fallback; a $0 cap draws nothing.
fn extra_usage(rate: &Value) -> Option<PlanLimit> {
    let extra = &rate["extra_usage"];
    let spend = spend_of(&rate["spend"]);
    let enabled = extra["is_enabled"].as_bool() == Some(true);
    if (spend.is_none() && !enabled) || (enabled && extra["monthly_limit"].as_f64() == Some(0.0)) {
        return None;
    }
    let fallback = || {
        let minor = |value: &Value| {
            value
                .as_f64()
                .filter(|v| *v >= 0.0)
                .map(|v| v.round() as u64)
        };
        let used = minor(&extra["used_credits"])?;
        let limit = minor(&extra["monthly_limit"]).filter(|limit| *limit > 0)?;
        Some(Spend {
            used_minor: used,
            limit_minor: limit,
            currency: extra["currency"].as_str().unwrap_or("USD").to_owned(),
            exponent: extra["decimal_places"].as_u64().unwrap_or(2) as u32,
        })
    };
    let spend = spend.or_else(fallback);
    let used = match &spend {
        Some(spend) => spend.used_minor as f64 / spend.limit_minor as f64 * 100.0,
        None => extra["utilization"].as_f64().filter(|used| *used >= 0.0)?,
    };
    let mut limit = PlanLimit::new("extra", LimitKind::Monthly, used, None, None);
    limit.spend = spend;
    Some(limit)
}

/// The spend budget, only when used and limit share a currency and scale, since `percent` is rounded.
fn spend_of(spend: &Value) -> Option<Spend> {
    if spend["enabled"].as_bool() != Some(true) {
        return None;
    }
    let (used, limit) = (&spend["used"], &spend["limit"]);
    let currency = used["currency"].as_str()?.trim();
    let exponent = used["exponent"].as_u64()?;
    if currency.is_empty()
        || limit["currency"].as_str().map(str::trim) != Some(currency)
        || limit["exponent"].as_u64() != Some(exponent)
    {
        return None;
    }
    Some(Spend {
        used_minor: used["amount_minor"].as_u64()?,
        limit_minor: limit["amount_minor"].as_u64().filter(|limit| *limit > 0)?,
        currency: currency.to_owned(),
        exponent: exponent as u32,
    })
}

/// Codex's `account/rateLimits/read` answer. Primary and secondary are positions, not durations.
pub fn codex_limits(read: &Value) -> Vec<PlanLimit> {
    let by_id = &read["rateLimitsByLimitId"]["codex"];
    let snapshot = if by_id.is_object() {
        by_id
    } else {
        &read["rateLimits"]
    };
    let limit_id = snapshot["limitId"].as_str().unwrap_or("codex");
    // Model-specific allowances such as Spark stay out of the main rows; older CLIs send no id.
    if !snapshot.is_object() || limit_id != "codex" {
        return Vec::new();
    }
    let plan = snapshot["planType"].as_str().unwrap_or_default();
    let first_fallback = if plan == "free" || plan == "go" {
        MONTH_MINS
    } else {
        SESSION_MINS
    };
    let mut limits = Vec::new();
    for (id, fallback) in [("primary", first_fallback), ("secondary", WEEK_MINS)] {
        let window = &snapshot[id];
        let Some(used) = window["usedPercent"].as_f64() else {
            continue;
        };
        let mins = window["windowDurationMins"]
            .as_u64()
            .map_or(fallback, |mins| mins as u32);
        let resets_at = window["resetsAt"].as_i64().filter(|at| *at > 0);
        limits.push(PlanLimit::new(
            id,
            kind_for(mins),
            used,
            resets_at,
            Some(mins),
        ));
    }
    let individual = &snapshot["individualLimit"];
    if let Some(left) = individual["remainingPercent"].as_f64() {
        let resets_at = individual["resetsAt"].as_i64().filter(|at| *at > 0);
        limits.push(PlanLimit::new(
            "individual",
            LimitKind::Monthly,
            100.0 - left,
            resets_at,
            None,
        ));
    }
    sorted(limits)
}

fn kind_for(mins: u32) -> LimitKind {
    if mins >= MONTH_MINS {
        LimitKind::Monthly
    } else if mins >= WEEK_MINS {
        LimitKind::Weekly
    } else {
        LimitKind::Session
    }
}

/// An RFC 3339 time such as "2026-12-04T23:59:59.928279+00:00", in whole seconds since the epoch.
fn iso_seconds(value: &Value) -> Option<i64> {
    let text = value.as_str()?;
    let (date, rest) = text.split_once('T')?;
    let mut ymd = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (ymd.next()??, ymd.next()??, ymd.next()??);
    let zone_at = rest.find(['Z', 'z', '+', '-'])?;
    let (clock, zone) = rest.split_at(zone_at);
    let mut hms = clock
        .split('.')
        .next()?
        .splitn(3, ':')
        .map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (hms.next()??, hms.next()??, hms.next()??);
    let offset = match zone.as_bytes().first()? {
        b'Z' | b'z' => 0,
        sign => {
            let (h, m) = zone[1..].split_once(':')?;
            let minutes = h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?;
            if *sign == b'-' { -minutes } else { minutes }
        }
    };
    let days = crate::errors::days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute - offset) * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn limit(
        id: &str,
        kind: LimitKind,
        used: f64,
        resets_at: Option<i64>,
        mins: Option<u32>,
    ) -> PlanLimit {
        PlanLimit::new(id, kind, used, resets_at, mins)
    }

    fn scoped(model: &str, used: f64, resets_at: Option<i64>) -> PlanLimit {
        let mut limit = limit(
            &format!("seven_day_{}", model.to_lowercase()),
            LimitKind::Weekly,
            used,
            resets_at,
            Some(WEEK_MINS),
        );
        limit.model = Some(model.to_owned());
        limit
    }

    // 2026-07-18T14:39:00Z and 2026-07-24T08:59:00Z.
    const SESSION_RESET: i64 = 1_784_385_540;
    const WEEK_RESET: i64 = 1_784_883_540;

    #[test]
    fn maps_the_session_weekly_and_model_scoped_weekly_windows() {
        let response = json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": 54, "resets_at": "2026-07-18T14:39:00Z" },
                "seven_day": { "utilization": 18.4, "resets_at": "2026-07-24T08:59:00+00:00" },
                "seven_day_opus": { "utilization": 3, "resets_at": null },
                "model_scoped": [
                    { "display_name": "Fable", "utilization": 73, "resets_at": "2026-07-24T08:59:00Z" },
                    { "display_name": "Ghost", "utilization": null, "resets_at": null },
                ],
                "extra_usage": { "is_enabled": false, "monthly_limit": null, "used_credits": null, "utilization": null },
            },
        });
        assert_eq!(
            claude_limits(&response),
            Some(vec![
                limit(
                    "five_hour",
                    LimitKind::Session,
                    54.0,
                    Some(SESSION_RESET),
                    Some(300)
                ),
                limit(
                    "seven_day",
                    LimitKind::Weekly,
                    18.4,
                    Some(WEEK_RESET),
                    Some(10_080)
                ),
                scoped("Fable", 73.0, Some(WEEK_RESET)),
            ])
        );
    }

    #[test]
    fn skips_a_window_the_endpoint_reports_without_a_utilization() {
        let response = json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": null, "resets_at": null },
                "seven_day": { "utilization": 250, "resets_at": null },
            },
        });
        assert_eq!(
            claude_limits(&response),
            Some(vec![limit(
                "seven_day",
                LimitKind::Weekly,
                100.0,
                None,
                Some(10_080)
            )])
        );
    }

    fn enterprise() -> Value {
        json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": null,
                "seven_day": null,
                "spend": {
                    "enabled": true,
                    "used": { "amount_minor": 4631, "currency": "USD", "exponent": 2 },
                    "limit": { "amount_minor": 50000, "currency": "USD", "exponent": 2 },
                    "percent": 9,
                },
                "extra_usage": {
                    "is_enabled": true, "used_credits": 4631, "monthly_limit": 50000,
                    "utilization": 9.261999999999999, "currency": "USD", "decimal_places": 2,
                },
            },
        })
    }

    fn monthly(used_minor: u64) -> PlanLimit {
        let mut row = limit(
            "extra",
            LimitKind::Monthly,
            used_minor as f64 / 50_000.0 * 100.0,
            None,
            None,
        );
        row.spend = Some(Spend {
            used_minor,
            limit_minor: 50_000,
            currency: "USD".into(),
            exponent: 2,
        });
        row
    }

    #[test]
    fn maps_the_captured_enterprise_budget_precisely_preferring_spend_beside_rolling_windows() {
        assert_eq!(claude_limits(&enterprise()), Some(vec![monthly(4631)]));
        let mut response = enterprise();
        response["rate_limits"]["five_hour"] = json!({ "utilization": 12, "resets_at": null });
        response["rate_limits"]["extra_usage"]["used_credits"] = json!(30_000);
        response["rate_limits"]["extra_usage"]["utilization"] = json!(60);
        assert_eq!(
            claude_limits(&response),
            Some(vec![
                limit("five_hour", LimitKind::Session, 12.0, None, Some(300)),
                monthly(4631)
            ])
        );
    }

    #[test]
    fn falls_back_to_enabled_extra_usage_amounts_or_utilization_when_spend_is_unusable() {
        let mut response = enterprise();
        response["rate_limits"]["spend"]["enabled"] = json!(false);
        response["rate_limits"]["spend"]["used"]["amount_minor"] = json!(30_000);
        response["rate_limits"]["extra_usage"]["utilization"] = json!(9);
        assert_eq!(claude_limits(&response), Some(vec![monthly(4631)]));
        response["rate_limits"]["spend"] =
            json!({ "enabled": true, "used": null, "limit": null, "percent": 9 });
        response["rate_limits"]["extra_usage"]["used_credits"] = Value::Null;
        response["rate_limits"]["extra_usage"]["monthly_limit"] = Value::Null;
        let mut utilization_only = limit("extra", LimitKind::Monthly, 9.0, None, None);
        utilization_only.spend = None;
        assert_eq!(claude_limits(&response), Some(vec![utilization_only]));
    }

    #[test]
    fn draws_no_row_for_a_zero_dollar_cap() {
        let response = json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": null,
                "seven_day": null,
                "extra_usage": { "is_enabled": true, "used_credits": 0, "monthly_limit": 0, "utilization": null },
            },
        });
        assert_eq!(claude_limits(&response), Some(Vec::new()));
    }

    #[test]
    fn omits_disabled_budgets_and_refuses_invalid_money_without_an_enabled_fallback() {
        let mut response = enterprise();
        response["rate_limits"]["spend"]["enabled"] = json!(false);
        response["rate_limits"]["extra_usage"]["is_enabled"] = json!(false);
        assert_eq!(claude_limits(&response), Some(Vec::new()));
        let mut response = enterprise();
        response["rate_limits"]["extra_usage"]["is_enabled"] = json!(false);
        response["rate_limits"]["spend"]["limit"]["currency"] = json!("EUR");
        assert_eq!(claude_limits(&response), Some(Vec::new()));
        response["rate_limits"]["spend"]["limit"]["currency"] = json!("USD");
        response["rate_limits"]["spend"]["limit"]["amount_minor"] = json!(0);
        assert_eq!(claude_limits(&response), Some(Vec::new()));
    }

    #[test]
    fn a_plan_without_a_five_hour_window_shows_its_week_a_model_week_and_extra_usage() {
        let response = json!({
            "subscription_type": "max",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": null,
                "seven_day": { "utilization": 66, "resets_at": "2026-12-04T23:59:59.928279+00:00", "utilization_precise": 65.5 },
                "seven_day_opus": null,
                "extra_usage": { "is_enabled": true, "monthly_limit": 2000, "used_credits": 340, "utilization": null, "currency": "USD", "decimal_places": 2 },
                "spend": {
                    "used": { "amount_minor": 340, "currency": "USD", "exponent": 2 },
                    "limit": { "amount_minor": 2000, "currency": "USD", "exponent": 2 },
                    "percent": 17, "severity": "normal", "enabled": true,
                },
                "model_scoped": [{ "display_name": "Fable", "utilization": 47, "resets_at": "2026-12-04T23:59:59.928455+00:00" }],
            },
        });
        let reset = 1_796_428_799;
        let mut extra = limit("extra", LimitKind::Monthly, 17.0, None, None);
        extra.spend = Some(Spend {
            used_minor: 340,
            limit_minor: 2000,
            currency: "USD".into(),
            exponent: 2,
        });
        assert_eq!(
            claude_limits(&response),
            Some(vec![
                limit(
                    "seven_day",
                    LimitKind::Weekly,
                    66.0,
                    Some(reset),
                    Some(10_080)
                ),
                scoped("Fable", 47.0, Some(reset)),
                extra,
            ])
        );
    }

    #[test]
    fn reads_the_pinned_claude_code_answer_with_fractional_credits_and_no_currency() {
        // Claude Code 2.1.284 sends no `spend` or `decimal_places`, and credits in fractional cents.
        let response = json!({
            "subscription_type": "max",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": 12, "resets_at": null },
                "seven_day": null,
                "extra_usage": { "is_enabled": true, "monthly_limit": 5000, "used_credits": 1234.56, "utilization": 24.69, "currency": null },
            },
        });
        let mut extra = limit("extra", LimitKind::Monthly, 1235.0 / 50.0, None, None);
        extra.spend = Some(Spend {
            used_minor: 1235,
            limit_minor: 5000,
            currency: "USD".into(),
            exponent: 2,
        });
        assert_eq!(
            claude_limits(&response),
            Some(vec![
                limit("five_hour", LimitKind::Session, 12.0, None, Some(300)),
                extra
            ])
        );
    }

    #[test]
    fn an_account_without_plan_limits_has_none() {
        assert_eq!(
            claude_limits(&json!({ "rate_limits_available": false, "rate_limits": {} })),
            None
        );
        assert_eq!(
            claude_limits(&json!({ "rate_limits_available": true, "rate_limits": null })),
            None
        );
    }

    #[test]
    fn reads_offsets_and_fractions_in_reset_times() {
        assert_eq!(
            iso_seconds(&json!("2026-07-24T08:59:00Z")),
            Some(WEEK_RESET)
        );
        assert_eq!(
            iso_seconds(&json!("2026-07-24T10:59:00.5+02:00")),
            Some(WEEK_RESET)
        );
        assert_eq!(
            iso_seconds(&json!("2026-07-24T03:59:00-05:00")),
            Some(WEEK_RESET)
        );
        assert_eq!(iso_seconds(&json!("soon")), None);
        assert_eq!(iso_seconds(&Value::Null), None);
    }

    #[test]
    fn maps_codex_primary_and_secondary_onto_the_session_and_weekly_windows() {
        let read = json!({
            "rateLimits": {
                "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1_784_000_000 },
                "secondary": { "usedPercent": 47, "windowDurationMins": 10_080, "resetsAt": 1_784_400_000 },
            },
        });
        assert_eq!(
            codex_limits(&read),
            vec![
                limit(
                    "primary",
                    LimitKind::Session,
                    12.0,
                    Some(1_784_000_000),
                    Some(300)
                ),
                limit(
                    "secondary",
                    LimitKind::Weekly,
                    47.0,
                    Some(1_784_400_000),
                    Some(10_080)
                ),
            ]
        );
    }

    #[test]
    fn treats_a_lone_duration_less_codex_primary_as_monthly_on_free_and_go() {
        for plan in ["free", "go"] {
            let read =
                json!({ "rateLimits": { "planType": plan, "primary": { "usedPercent": 30 } } });
            assert_eq!(
                codex_limits(&read),
                vec![limit(
                    "primary",
                    LimitKind::Monthly,
                    30.0,
                    None,
                    Some(MONTH_MINS)
                )]
            );
        }
        let read =
            json!({ "rateLimits": { "planType": "plus", "primary": { "usedPercent": 30 } } });
        assert_eq!(
            codex_limits(&read),
            vec![limit("primary", LimitKind::Session, 30.0, None, Some(300))]
        );
    }

    #[test]
    fn selects_the_main_codex_allowance_and_leaves_spark_out() {
        let read = json!({
            "rateLimits": { "limitId": "codex_spark", "primary": { "usedPercent": 90, "windowDurationMins": 300 } },
            "rateLimitsByLimitId": {
                "codex": { "limitId": "codex", "primary": { "usedPercent": 10, "windowDurationMins": 300 } },
                "codex_spark": { "limitId": "codex_spark", "primary": { "usedPercent": 90, "windowDurationMins": 300 } },
            },
        });
        assert_eq!(
            codex_limits(&read),
            vec![limit("primary", LimitKind::Session, 10.0, None, Some(300))]
        );
        let spark_only =
            json!({ "rateLimits": { "limitId": "codex_spark", "primary": { "usedPercent": 90 } } });
        assert_eq!(codex_limits(&spark_only), Vec::new());
    }

    #[test]
    fn a_codex_workspace_credit_cap_is_a_monthly_row() {
        let read = json!({ "rateLimits": { "individualLimit": { "remainingPercent": 75, "resetsAt": 1_784_000_000 } } });
        assert_eq!(
            codex_limits(&read),
            vec![limit(
                "individual",
                LimitKind::Monthly,
                25.0,
                Some(1_784_000_000),
                None
            )]
        );
        assert_eq!(codex_limits(&json!({})), Vec::new());
    }
}
