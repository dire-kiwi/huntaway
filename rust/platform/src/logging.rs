//! The server's log (apps/server/src/platform/Logging.ts): one line per entry on stderr, in the old format,
//! `<ISO time>  INFO <module>: <message>`, so the habits and scripts that read `server.log` (where `bin/huntaway` and
//! `scripts/test-server.sh` send stderr) keep working. Stdout is kept for the ready and progress lines.
//!
//! Entries are `tracing` events at `INFO` and above, from any crate (`huntaway-store`'s "applied migration …" too). A
//! module is the event's `module` field, `tracing::info!(module = "tasks", "…")`; without one it is `server`. A `cause`
//! field goes on the lines after, as the TypeScript prints a failure's cause.

use std::fmt::Write as _;
use std::io::Write;
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Context, SubscriberExt};

/// A log line as the TS server writes one: `2026-11-29T09:29:04.022Z  INFO server: …`.
pub fn line(at: &str, level: Level, module: &str, text: &str) -> String {
    format!("{at}  {} {module}: {text}", level_name(level))
}

/// Effect's level names, upper case.
pub fn level_name(level: Level) -> &'static str {
    match level {
        Level::ERROR => "ERROR",
        Level::WARN => "WARN",
        Level::INFO => "INFO",
        Level::DEBUG => "DEBUG",
        Level::TRACE => "TRACE",
    }
}

#[derive(Default)]
struct Fields {
    message: String,
    module: Option<String>,
    cause: Option<String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message = value.to_owned(),
            "module" => self.module = Some(value.to_owned()),
            "cause" => self.cause = Some(value.to_owned()),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let mut text = String::new();
        let _ = write!(text, "{value:?}");
        match field.name() {
            "message" => self.message = text,
            "module" => self.module = Some(text.trim_matches('"').to_owned()),
            "cause" => self.cause = Some(text),
            _ => {}
        }
    }
}

/// The layer that writes the lines, to stderr or (tests) a buffer.
pub struct LineLayer {
    out: Arc<Mutex<dyn Write + Send>>,
}

impl LineLayer {
    pub fn stderr() -> LineLayer {
        LineLayer {
            out: Arc::new(Mutex::new(std::io::stderr())),
        }
    }

    pub fn to(out: Arc<Mutex<dyn Write + Send>>) -> LineLayer {
        LineLayer { out }
    }
}

impl<S: Subscriber> Layer<S> for LineLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let at = huntaway_store::columns::now_timestamp();
        let module = fields.module.as_deref().unwrap_or("server");
        let mut text = line(&at, *event.metadata().level(), module, &fields.message);
        if let Some(cause) = fields.cause {
            text.push('\n');
            text.push_str(&cause);
        }
        text.push('\n');
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }
}

/// Logs to stderr from now on, `INFO` and above (`LoggingLive`, `InfoAndAbove`). A second call does nothing.
/// Where the tee's lines go once telemetry is up (`Telemetry::install_tee`).
type Tee = Box<dyn Fn(crate::telemetry::LogLevel, &str, &str) + Send + Sync>;
static TEE: std::sync::OnceLock<Tee> = std::sync::OnceLock::new();

/// Gives the server's log lines (info and above) to `tee` too: telemetry's logs tee. Once per process.
pub fn set_tee(tee: Tee) {
    let _ = TEE.set(tee);
}

/// The logs tee as a layer beside the line writer (Telemetry.ts's `logs`): it hands each line to [`set_tee`]'s.
pub struct TeeLayer;

impl<S: Subscriber> Layer<S> for TeeLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let Some(tee) = TEE.get() else { return };
        let level = match *event.metadata().level() {
            Level::ERROR => crate::telemetry::LogLevel::Error,
            Level::WARN => crate::telemetry::LogLevel::Warn,
            Level::INFO => crate::telemetry::LogLevel::Info,
            _ => return,
        };
        let mut fields = Fields::default();
        event.record(&mut fields);
        tee(
            level,
            fields.module.as_deref().unwrap_or("server"),
            &fields.message,
        );
    }
}

pub fn init() {
    init_at(None);
}

/// As [`init`], at the level effect/cli's `--log-level` names (`all`, `trace`, `debug`, `info`, `warn`, `warning`,
/// `error`, `fatal`, `none`); INFO without one.
pub fn init_at(level: Option<&str>) {
    let filter = match level {
        Some("all" | "trace") => LevelFilter::TRACE,
        Some("debug") => LevelFilter::DEBUG,
        Some("warn" | "warning") => LevelFilter::WARN,
        Some("error" | "fatal") => LevelFilter::ERROR,
        Some("none") => LevelFilter::OFF,
        _ => LevelFilter::INFO,
    };
    let subscriber = tracing_subscriber::registry()
        .with(LineLayer::stderr().with_filter(filter))
        .with(TeeLayer.with_filter(LevelFilter::INFO));
    let _ = tracing::subscriber::set_global_default(subscriber);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_the_ts_servers() {
        assert_eq!(
            line("2026-11-29T09:29:04.022Z", Level::WARN, "server", "x"),
            "2026-11-29T09:29:04.022Z  WARN server: x"
        );
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let subscriber = tracing_subscriber::registry()
            .with(LineLayer::to(buffer.clone()).with_filter(LevelFilter::INFO));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("applied migration {}", "2026-11-12-initial");
            tracing::warn!(module = "tasks", cause = "boom", "it failed");
            tracing::debug!("not shown");
        });
        let text = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().map(|l| l.get(24..).unwrap_or(l)).collect();
        assert_eq!(
            lines,
            [
                "  INFO server: applied migration 2026-11-12-initial",
                "  WARN tasks: it failed",
                "boom"
            ]
        );
        assert!(text.starts_with("20") && text.as_bytes()[23] == b'Z');
    }
}
