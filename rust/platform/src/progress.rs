//! How far the start has got before the server listens (apps/server/src/platform/StartupProgress.ts; docs/plan/
//! 06-server.md, Startup): `serve` prints each step as a `HUNTAWAY_PROGRESS {…}` line on stdout for the desktop app.
//! The steps are `huntaway-store`'s: `backup` (with its file and size) and `migrate` (`done` of `total`), then `start`
//! once the database is ready.

use std::io::Write;

use huntaway_store::StartupStep;
use serde_json::Value;

/// The `start` step: the database is ready, the rest of the server is built next.
pub fn start_step() -> StartupStep {
    StartupStep {
        step: "start".into(),
        done: None,
        total: None,
        file: None,
    }
}

/// A whole number in JSON as JavaScript writes it (`0`, not `0.0`).
fn js_numbers(value: Value) -> Value {
    match value {
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 9.0e15 => Value::from(f as i64),
            _ => Value::Number(n),
        },
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, js_numbers(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(js_numbers).collect()),
        other => other,
    }
}

/// The line for `step`: `HUNTAWAY_PROGRESS {"step":"migrate","done":0,"total":21}`.
pub fn line(step: &StartupStep) -> String {
    let value = serde_json::to_value(step)
        .map(js_numbers)
        .unwrap_or(Value::Null);
    format!("HUNTAWAY_PROGRESS {value}")
}

/// Prints `step`'s line on stdout (`printProgress`).
pub fn print(step: &StartupStep) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", line(step));
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_the_ts_servers() {
        let migrate = StartupStep {
            step: "migrate".into(),
            done: Some(0.0),
            total: Some(21.0),
            file: None,
        };
        assert_eq!(
            line(&migrate),
            r#"HUNTAWAY_PROGRESS {"step":"migrate","done":0,"total":21}"#
        );
        assert_eq!(line(&start_step()), r#"HUNTAWAY_PROGRESS {"step":"start"}"#);
        let backup = StartupStep {
            step: "backup".into(),
            done: Some(0.0),
            total: Some(4096.0),
            file: Some("/d/backups/b.db".into()),
        };
        assert_eq!(
            line(&backup),
            r#"HUNTAWAY_PROGRESS {"step":"backup","done":0,"total":4096,"file":"/d/backups/b.db"}"#
        );
    }
}
