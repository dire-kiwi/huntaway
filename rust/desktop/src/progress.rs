//! What the progress page and the error page say about a server's start (apps/desktop/src/main/progress.ts and
//! ServerProcess.ts's line parsers): the steps it reports on stdout (`HUNTAWAY_PROGRESS {step, done, total, file}`),
//! its ready line (`HUNTAWAY_READY {"port":…,"token":…}`), why it couldn't back up the database
//! (`HUNTAWAY_BACKUP_FAILED {reason, why, dir}`), and the app's own steps. Plain functions.

use huntaway_protocol::contracts::StartupStep;
use serde::Deserialize;

/// A step of the start, as the page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct StartupView {
    /// What is happening: "Backing up the database".
    pub step: String,
    /// More about it: "0.8 GB of 1.6 GB".
    pub detail: Option<String>,
    /// How far along the step is, 0 to 1, where that is known; none draws a bar that only moves.
    pub share: Option<f64>,
}

/// Why the server couldn't back up its database.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BackupFailure {
    pub reason: String,
    pub why: String,
    pub dir: String,
}

/// `Math.round` (halves up, as JavaScript rounds).
fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

/// A number of bytes, for people, in the unit `scale` would have ("0.4 GB of 1.6 GB").
pub fn bytes_text(n: f64, scale: f64) -> String {
    if scale >= 1e9 {
        format!("{:.1} GB", n / 1e9)
    } else if scale >= 1e6 {
        format!("{} MB", js_round(n / 1e6))
    } else {
        format!("{} KB", js_round(n / 1e3))
    }
}

/// What the app says before the server says anything.
pub fn app_step(step: &str, detail: Option<&str>) -> StartupView {
    StartupView {
        step: step.to_owned(),
        detail: detail.map(str::to_owned),
        share: None,
    }
}

/// A step the server reported. `written`: the bytes in the backup's file so far, which the app reads itself (the copy
/// holds the server's one thread, so it can't say).
pub fn server_step(step: &StartupStep, written: Option<f64>) -> StartupView {
    let total = step.total.unwrap_or(0.);
    match step.step.as_str() {
        "backup" => {
            let done = written.or(step.done).unwrap_or(0.).min(total);
            StartupView {
                step: "Backing up the database".into(),
                detail: (total > 0.).then(|| {
                    format!(
                        "{} of {}, so that it can go back if the new version is no good",
                        bytes_text(done, total),
                        bytes_text(total, total)
                    )
                }),
                share: (total > 0.).then_some(done / total),
            }
        }
        "migrate" => {
            let done = step.done.unwrap_or(0.).min(total);
            StartupView {
                step: "Updating the database".into(),
                detail: (total > 0.).then(|| format!("{} of {}", (done + 1.).min(total), total)),
                share: (total > 0.).then_some(done / total),
            }
        }
        "start" => app_step("Starting the board", None),
        _ => app_step("Starting the server", None),
    }
}

#[derive(Deserialize)]
struct Ready {
    #[allow(dead_code)]
    port: f64,
    token: Option<String>,
}

/// The token in a `HUNTAWAY_READY {…}` line (none inside when it was given one), or none if `line` is not one.
pub fn ready_token(line: &str) -> Option<Option<String>> {
    let at = line.find("HUNTAWAY_READY ")?;
    let ready: Ready = serde_json::from_str(line[at + "HUNTAWAY_READY ".len()..].trim()).ok()?;
    Some(ready.token)
}

/// The failure in a `HUNTAWAY_BACKUP_FAILED {…}` line, or none.
pub fn backup_failure(line: &str) -> Option<BackupFailure> {
    let at = line.find("HUNTAWAY_BACKUP_FAILED ")?;
    huntaway_protocol::json_text::from_str(line[at + "HUNTAWAY_BACKUP_FAILED ".len()..].trim()).ok()
}

/// The step in a `HUNTAWAY_PROGRESS {…}` line, or none.
pub fn startup_step(line: &str) -> Option<StartupStep> {
    serde_json::from_str(line.strip_prefix("HUNTAWAY_PROGRESS ")?.trim()).ok()
}

/// Whether a line of the server's stdout is one of its lines for the app (they aren't shown: the ready line has the
/// token).
pub fn protocol_line(line: &str) -> bool {
    line.contains("HUNTAWAY_READY ") || line.starts_with("HUNTAWAY_PROGRESS ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(json: &str) -> StartupStep {
        serde_json::from_str(json).unwrap()
    }

    // progress.test.ts: "says each of the server's steps, with its share where it's known".
    #[test]
    fn says_each_of_the_servers_steps() {
        let backup = server_step(
            &step(r#"{"step":"backup","done":0,"total":1600000000}"#),
            Some(800_000_000.),
        );
        assert_eq!(backup.step, "Backing up the database");
        assert_eq!(
            backup.detail.as_deref(),
            Some("0.8 GB of 1.6 GB, so that it can go back if the new version is no good")
        );
        assert_eq!(backup.share, Some(0.5));
        let migrate = server_step(&step(r#"{"step":"migrate","done":2,"total":5}"#), None);
        assert_eq!(migrate.step, "Updating the database");
        assert_eq!(migrate.detail.as_deref(), Some("3 of 5"));
        assert_eq!(migrate.share, Some(0.4));
        assert_eq!(
            server_step(&step(r#"{"step":"start"}"#), None),
            app_step("Starting the board", None)
        );
        assert_eq!(
            server_step(&step(r#"{"step":"something new"}"#), None),
            app_step("Starting the server", None)
        );
        // No total: no detail, a bar that only moves.
        let unknown = server_step(&step(r#"{"step":"backup"}"#), None);
        assert_eq!((unknown.detail, unknown.share), (None, None));
    }

    #[test]
    fn bytes_in_the_unit_of_the_total() {
        assert_eq!(bytes_text(3000., 3000.), "3 KB");
        assert_eq!(bytes_text(400_000_000., 1_600_000_000.), "0.4 GB");
        assert_eq!(bytes_text(2_500_000., 2_500_000.), "3 MB");
    }

    #[test]
    fn reads_the_servers_lines_for_the_app() {
        assert_eq!(
            ready_token(r#"HUNTAWAY_READY {"port":7879,"token":"t"}"#),
            Some(Some("t".into()))
        );
        assert_eq!(
            ready_token(r#"x HUNTAWAY_READY {"port":1,"token":null}"#),
            Some(None)
        );
        assert_eq!(ready_token("HUNTAWAY_READY nonsense"), None);
        assert_eq!(ready_token("ready"), None);
        let failed = backup_failure(
            r#"HUNTAWAY_BACKUP_FAILED {"reason":"space","why":"No space left on device","dir":"/backups"}"#,
        )
        .unwrap();
        assert_eq!(failed.reason, "space");
        assert_eq!(
            startup_step(r#"HUNTAWAY_PROGRESS {"step":"migrate","done":1,"total":2}"#)
                .unwrap()
                .done,
            Some(1.)
        );
        assert!(startup_step(r#" HUNTAWAY_PROGRESS {"step":"start"}"#).is_none());
        assert!(protocol_line(r#"HUNTAWAY_PROGRESS {"step":"start"}"#));
        assert!(!protocol_line("INFO server: backing up"));
    }
}
