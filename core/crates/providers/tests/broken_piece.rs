//! A broken piece of a streamed reply is skipped, and the log says so without quoting it.

use std::fmt::{Debug, Write};
use std::sync::{Arc, Mutex};

use draggy_providers::adapters::{anthropic, gemini, openai};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// Keeps every warning as one line of `field=value` pairs.
#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<Vec<String>>>);

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        write!(self.0, "{}={value:?} ", field.name()).expect("a string takes text");
    }
}

impl Subscriber for Warnings {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() == Level::WARN
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        self.0.lock().expect("warnings").push(line.0);
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[test]
fn each_adapter_warns_once_and_keeps_the_text_out_of_the_log() {
    let warnings = Warnings::default();
    let piece = b"data: {\"secret plan\n\ndata:\n\n";
    tracing::subscriber::with_default(warnings.clone(), || {
        assert!(openai::stream(None, "m").push(piece).is_empty());
        assert!(anthropic::stream(None).push(piece).is_empty());
        assert!(gemini::stream(None).push(piece).is_empty());
    });

    let lines = warnings.0.lock().expect("warnings").clone();
    assert_eq!(lines.len(), 3, "{lines:?}");
    for line in lines {
        assert!(line.contains("skipped a broken piece of a reply"), "{line}");
        assert!(line.contains("chars=13"), "{line}");
        assert!(!line.contains("secret"), "{line}");
    }
}
