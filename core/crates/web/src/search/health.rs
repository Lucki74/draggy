//! How each engine has been answering lately, and when a blocked one may be asked again. The table can live in a JSON
//! file stamped with the app version, so cooldowns survive a restart and a release with new parsers starts clean.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::{COOLDOWNS_MS, Provider};

/// The weight the newest answer gets in the rolling rates.
const RATE_WEIGHT: f64 = 0.25;

/// What one engine did with one query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Hits,
    /// A plain empty page while no other engine in the wave found anything either.
    Empty,
    /// An empty page while another engine in the same wave found results: most likely a block served as a 200.
    SoftBlocked,
    /// A block page, a captcha or a throttle status.
    Blocked,
    /// No usable answer, but a quick one: a refused connection or a server error.
    Failed,
    /// No answer in the time it had. Unlike a quick failure, this holds the search up.
    TimedOut,
}

/// Rolling rates of one engine's recent answers, with its cooldown.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EngineHealth {
    pub success: f64,
    pub blocked: f64,
    pub empty: f64,
    pub timed_out: f64,
    /// Blocks in a row, which pick the cooldown from `COOLDOWNS_MS`.
    pub strikes: usize,
    pub cooling_until_ms: u64,
}

impl EngineHealth {
    /// Higher is healthier. An engine never asked scores 0, so it sits between proven and failing ones.
    pub fn score(&self) -> f64 {
        self.success - self.blocked - self.timed_out - self.empty / 2.0
    }

    fn roll(&mut self, answer: Answer) {
        let rate =
            |current: f64, hit: bool| current + RATE_WEIGHT * (f64::from(u8::from(hit)) - current);
        self.success = rate(self.success, answer == Answer::Hits);
        self.blocked = rate(
            self.blocked,
            matches!(answer, Answer::Blocked | Answer::SoftBlocked),
        );
        self.empty = rate(self.empty, answer == Answer::Empty);
        self.timed_out = rate(self.timed_out, answer == Answer::TimedOut);
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HealthTable {
    engines: HashMap<Provider, EngineHealth>,
}

impl HealthTable {
    pub fn get(&self, provider: Provider) -> EngineHealth {
        self.engines.get(&provider).copied().unwrap_or_default()
    }

    pub fn cooling(&self, provider: Provider, now_ms: u64) -> bool {
        now_ms < self.get(provider).cooling_until_ms
    }

    /// Counts one answer. A block adds a strike and returns the cooldown it starts; results clear the strikes.
    pub fn record(&mut self, provider: Provider, answer: Answer, now_ms: u64) -> Option<u64> {
        let health = self.engines.entry(provider).or_default();
        health.roll(answer);
        match answer {
            Answer::Hits => {
                health.strikes = 0;
                health.cooling_until_ms = 0;
                None
            }
            Answer::Blocked => {
                health.strikes += 1;
                let cooldown_ms = COOLDOWNS_MS[health.strikes.min(COOLDOWNS_MS.len()) - 1];
                health.cooling_until_ms = now_ms + cooldown_ms;
                Some(cooldown_ms)
            }
            Answer::Empty | Answer::SoftBlocked | Answer::Failed | Answer::TimedOut => None,
        }
    }

    pub fn to_json(&self, version: &str) -> Value {
        let engines: Map<String, Value> = Provider::ALL
            .into_iter()
            .filter_map(|provider| {
                let health = self.engines.get(&provider)?;
                Some((
                    provider.id().to_owned(),
                    json!({
                        "success": health.success,
                        "blocked": health.blocked,
                        "empty": health.empty,
                        "timedOut": health.timed_out,
                        "strikes": health.strikes,
                        "coolingUntilMs": health.cooling_until_ms,
                    }),
                ))
            })
            .collect();
        json!({ "version": version, "engines": engines })
    }

    /// The table a file holds, or an empty one when it was written by another app version or cannot be read.
    pub fn from_json(value: &Value, version: &str) -> Self {
        if value["version"].as_str() != Some(version) {
            return Self::default();
        }
        let engines = Provider::ALL
            .into_iter()
            .filter_map(|provider| {
                let saved = value["engines"].get(provider.id())?;
                let rate = |key: &str| saved[key].as_f64().unwrap_or_default().clamp(0.0, 1.0);
                Some((
                    provider,
                    EngineHealth {
                        success: rate("success"),
                        blocked: rate("blocked"),
                        empty: rate("empty"),
                        timed_out: rate("timedOut"),
                        strikes: saved["strikes"]
                            .as_u64()
                            .and_then(|strikes| usize::try_from(strikes).ok())
                            .unwrap_or_default(),
                        cooling_until_ms: saved["coolingUntilMs"].as_u64().unwrap_or_default(),
                    },
                ))
            })
            .collect();
        Self { engines }
    }

    pub fn load(path: &Path, version: &str) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .map(|value| Self::from_json(&value, version))
            .unwrap_or_default()
    }

    /// Writes beside the file and renames over it, so a reader never sees half a table. Makes the folder if it is missing.
    pub fn save(&self, path: &Path, version: &str) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut staging = path.as_os_str().to_owned();
        staging.push(".tmp");
        std::fs::write(&staging, self.to_json(version).to_string())?;
        std::fs::rename(&staging, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_escalate_and_results_reset_the_ladder() {
        let mut table = HealthTable::default();
        assert_eq!(
            table.record(Provider::Bing, Answer::Blocked, 0),
            Some(30_000)
        );
        assert_eq!(
            table.record(Provider::Bing, Answer::Blocked, 0),
            Some(120_000)
        );
        assert_eq!(
            table.record(Provider::Bing, Answer::Blocked, 0),
            Some(600_000)
        );
        assert_eq!(
            table.record(Provider::Bing, Answer::Blocked, 0),
            Some(600_000)
        );
        assert!(table.cooling(Provider::Bing, 599_999));
        assert_eq!(table.record(Provider::Bing, Answer::Hits, 1), None);
        assert!(!table.cooling(Provider::Bing, 2));
        assert_eq!(
            table.record(Provider::Bing, Answer::Blocked, 0),
            Some(30_000)
        );
    }

    #[test]
    fn a_soft_block_ranks_an_engine_below_one_that_answered() {
        let mut table = HealthTable::default();
        table.record(Provider::Mojeek, Answer::SoftBlocked, 0);
        table.record(Provider::Yahoo, Answer::Hits, 0);
        assert!(table.get(Provider::Mojeek).score() < 0.0);
        assert!(table.get(Provider::Yahoo).score() > 0.0);
        assert!(!table.cooling(Provider::Mojeek, 0));
    }

    #[test]
    fn a_timeout_ranks_an_engine_below_an_untried_one_and_a_quick_failure_does_not() {
        let mut table = HealthTable::default();
        table.record(Provider::Mojeek, Answer::TimedOut, 0);
        table.record(Provider::Yahoo, Answer::Failed, 0);
        let untried = table.get(Provider::Bing).score();
        assert!(table.get(Provider::Mojeek).score() < untried);
        assert!(table.get(Provider::Yahoo).score() >= untried);
        assert!(!table.cooling(Provider::Mojeek, 0));
    }

    #[test]
    fn a_table_saved_before_timeouts_were_counted_still_loads() {
        let mut table = HealthTable::default();
        table.record(Provider::Bing, Answer::Hits, 0);
        let mut saved = table.to_json("3.0.0");
        let engine = saved["engines"]["bing"].as_object_mut().unwrap();
        engine.remove("timedOut").unwrap();
        assert_eq!(HealthTable::from_json(&saved, "3.0.0"), table);
    }

    #[test]
    fn a_table_round_trips_only_for_its_own_version() {
        let mut table = HealthTable::default();
        table.record(Provider::DuckDuckGo, Answer::Blocked, 1_000);
        table.record(Provider::Mojeek, Answer::TimedOut, 1_000);
        let saved = table.to_json("3.0.0");
        assert_eq!(HealthTable::from_json(&saved, "3.0.0"), table);
        assert_eq!(
            HealthTable::from_json(&saved, "3.0.1"),
            HealthTable::default()
        );
    }
}
