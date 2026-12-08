//! Bridges `tracing` events into the `log` crate.
//!
//! The desktop shell captures logs with `tauri-plugin-log` (a `log`-crate
//! logger writing to `Audify.log`), while `model`/`server` emit through
//! `tracing`. Without this bridge every `tracing::info!/warn!` (including the
//! AcoustID request logging) never reaches the log file. When no `log` logger
//! is installed (standalone server mode) the bridge is a no-op and the
//! `fmt` layer keeps writing to stdout.

use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

#[derive(Debug, Default, Clone, Copy)]
pub struct LogBridge;

impl<S: Subscriber> Layer<S> for LogBridge {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let message = visitor.render();
        match *meta.level() {
            tracing::Level::TRACE => log::trace!("{message}"),
            tracing::Level::DEBUG => log::debug!("{message}"),
            tracing::Level::INFO => log::info!("{message}"),
            tracing::Level::WARN => log::warn!("{message}"),
            tracing::Level::ERROR => log::error!("{message}"),
        }
    }
}

/// Renders the event: the `message` field plus any other fields as `k=v`.
#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: Vec<String>,
}

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            // `{:?}` on a string adds quotes — strip them for the common case.
            self.message = format!("{value:?}").trim_matches('"').to_string();
        } else {
            self.fields.push(format!("{}={:?}", field.name(), value));
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.record_debug(field, &value);
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.record_debug(field, &value);
    }

    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        self.record_debug(field, &value);
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.record_debug(field, &value);
    }
}

impl MessageVisitor {
    fn render(&self) -> String {
        if self.fields.is_empty() {
            return self.message.clone();
        }
        format!("{} {}", self.message, self.fields.join(" "))
    }
}
