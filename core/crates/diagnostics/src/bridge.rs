//! Sends `tracing` events to the log files. Spans are not kept: the core logs events with their own fields,
//! and the writer's levels and scopes decide what reaches each file.

use std::sync::Arc;

use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

use crate::Diagnostics;

/// A `tracing` subscriber that writes each event through a `Diagnostics` writer, scoped by the event's target.
pub struct TracingBridge {
    diagnostics: Arc<Diagnostics>,
}

impl TracingBridge {
    pub fn new(diagnostics: Arc<Diagnostics>) -> Self {
        Self { diagnostics }
    }

    /// Makes this the process-wide subscriber. False when another one was installed first.
    pub fn install(self) -> bool {
        tracing::subscriber::set_global_default(self).is_ok()
    }
}

#[derive(Default)]
struct Fields {
    message: Option<String>,
    data: Map<String, Value>,
}

impl Fields {
    fn put(&mut self, field: &Field, value: Value) {
        if field.name() == "message" {
            self.message = Some(match value {
                Value::String(text) => text,
                other => other.to_string(),
            });
        } else {
            self.data.insert(field.name().to_owned(), value);
        }
    }
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, Value::from(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.put(field, Value::from(value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.put(field, Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.put(field, Value::from(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.put(field, Value::from(value));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.put(field, Value::from(format!("{value:?}")));
    }
}

/// Info lines kept: the sandbox's boots and retries, and the engine's install and update steps (release tag,
/// asset name, checksum). Other info and debug events come per request, token or file and would fill the log.
const INFO_TARGETS: [&str; 3] = ["tools.vm", "engine.binary", "engine.update"];

/// Warnings from every crate, and info lines from `INFO_TARGETS`.
fn kept(metadata: &Metadata<'_>) -> bool {
    let level = *metadata.level();
    let target = metadata.target();
    // The writer warns while holding its lock, so its own warnings coming back through it would hang.
    !target.starts_with("diagnostics.")
        && (level <= Level::WARN || (level == Level::INFO && INFO_TARGETS.contains(&target)))
}

impl Subscriber for TracingBridge {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        kept(metadata)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::INFO)
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let metadata = event.metadata();
        let mut fields = Fields::default();
        event.record(&mut fields);
        let message = fields.message.unwrap_or_default();
        let data = (!fields.data.is_empty()).then(|| Value::Object(fields.data));
        let scope = metadata.target();
        match *metadata.level() {
            Level::ERROR => self.diagnostics.error(scope, &message, data),
            Level::WARN => self.diagnostics.warn(scope, &message, data),
            Level::INFO => self.diagnostics.info(scope, &message, data),
            _ => self.diagnostics.debug(scope, &message, data),
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Level as LogLevel, LogFile, SystemClock};

    fn open(dir: &std::path::Path) -> Arc<Diagnostics> {
        let config = Config {
            app_level: LogLevel::Info,
            debug_level: LogLevel::Debug,
            scopes: Vec::new(),
            session_id: "test".into(),
            pid: 1,
            max_bytes: crate::DEFAULT_MAX_BYTES,
        };
        Arc::new(Diagnostics::open(
            dir,
            config,
            Arc::new(SystemClock::default()),
        ))
    }

    #[test]
    fn events_reach_the_debug_log_with_their_fields() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = open(dir.path());
        let bridge = TracingBridge::new(Arc::clone(&diagnostics));

        tracing::subscriber::with_default(bridge, || {
            tracing::warn!(target: "tools.shell", reason = "too-long", chars = 9000_u64, "command refused");
        });

        let tail = diagnostics.read_tail(LogFile::Debug, None);
        assert!(tail.contains("[tools.shell] command refused"), "{tail}");
        assert!(tail.contains("\"reason\":\"too-long\""), "{tail}");
        assert!(tail.contains("\"chars\":9000"), "{tail}");
    }

    #[test]
    fn only_warnings_and_the_sandbox_info_lines_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = open(dir.path());
        let bridge = TracingBridge::new(Arc::clone(&diagnostics));

        tracing::subscriber::with_default(bridge, || {
            tracing::info!(target: "tools.vm", "vm starting");
            tracing::info!(target: "engine.llama", "server ready");
            tracing::debug!(target: "tools.vm", "container listed");
        });

        let tail = diagnostics.read_tail(LogFile::App, None);
        assert!(tail.contains("[tools.vm] vm starting"), "{tail}");
        let debug = diagnostics.read_tail(LogFile::Debug, None);
        assert!(!debug.contains("server ready"), "{debug}");
        assert!(!debug.contains("container listed"), "{debug}");
    }
}
