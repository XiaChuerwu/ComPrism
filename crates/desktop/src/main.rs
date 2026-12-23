#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod autostart;
mod ipc;
mod memory_trim;
mod tray;
mod vibrancy;
mod window_lifecycle;

use std::fmt::Write as _;

/// Returns `true` if command-line arguments request silent tray startup (`--minimized`).
#[must_use]
fn parse_start_minimized<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .skip(1)
        .any(|arg| arg.as_ref() == "--minimized")
}

/// Zero-dependency, zero-allocation-at-idle `tracing` subscriber used only in
/// debug builds or when `COMPRISM_LOG` is explicitly set (keeps release tray
/// working set ultra-lean without pulling `tracing-subscriber` + `regex`).
struct CompactStderrSubscriber {
    max_level: tracing::Level,
}

impl tracing::Subscriber for CompactStderrSubscriber {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= self.max_level
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let meta = event.metadata();
        let mut line = String::with_capacity(128);
        let _ = write!(&mut line, "[{}] {}: ", meta.level(), meta.target());
        let mut visitor = FieldFormatter {
            buf: &mut line,
            first: true,
        };
        event.record(&mut visitor);
        eprintln!("{line}");
    }

    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

struct FieldFormatter<'a> {
    buf: &'a mut String,
    first: bool,
}

impl tracing::field::Visit for FieldFormatter<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if !self.first {
            self.buf.push(' ');
        }
        self.first = false;
        if field.name() == "message" {
            let _ = write!(self.buf, "{value:?}");
        } else {
            let _ = write!(self.buf, "{}={value:?}", field.name());
        }
    }
}

fn init_compact_tracing() {
    let level = match std::env::var("COMPRISM_LOG").ok().as_deref() {
        Some("trace") => Some(tracing::Level::TRACE),
        Some("debug") => Some(tracing::Level::DEBUG),
        Some("info") => Some(tracing::Level::INFO),
        Some("warn") => Some(tracing::Level::WARN),
        Some("error") => Some(tracing::Level::ERROR),
        Some(_) => Some(tracing::Level::INFO),
        None if cfg!(debug_assertions) => Some(tracing::Level::INFO),
        None => None,
    };

    if let Some(max_level) = level {
        let _ = tracing::subscriber::set_global_default(CompactStderrSubscriber { max_level });
    }
}

fn main() {
    init_compact_tracing();
    let start_minimized = parse_start_minimized(std::env::args());

    if let Err(err) = app::run(start_minimized) {
        eprintln!("ComPrism desktop shell failed: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimized_cli_flag() {
        assert!(!parse_start_minimized(["comprism.exe"]));
        assert!(parse_start_minimized(["comprism.exe", "--minimized"]));
        assert!(parse_start_minimized([
            "comprism.exe",
            "--other",
            "--minimized"
        ]));
        assert!(!parse_start_minimized(["--minimized"]));
    }
}
