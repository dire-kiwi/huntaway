//! An automation's precheck (apps/server/src/automations/precheck.ts): a bash command run before each run, in the
//! assistant's workspace or the project's folder, for up to two minutes. Exit 0 goes on with what it printed
//! (`{{precheck}}`); exit 1 skips the run; anything else fails it.

use std::process::Stdio;
use std::time::Duration;

use huntaway_platform::proc::Running;
use tokio::io::AsyncReadExt;

use super::delivery::cut;

/// What a routine's precheck is given (as well as the agents' environment): the whole minutes since the user last
/// messaged the assistant in its own thread, unset if they never have.
pub const SINCE_USER_MESSAGE_ENV: &str = "HUNTAWAY_MINUTES_SINCE_USER_MESSAGE";

/// How long a precheck may run before it's stopped (and the run fails).
pub const PRECHECK_LIMIT: Duration = Duration::from_secs(120);
/// What a precheck prints that a template gets, at most.
const MAX_PRECHECK_CHARS: usize = 20_000;

/// Why a run doesn't go on: it's skipped (with why), or it failed (with the task it made or messaged first, if any).
#[derive(Debug, Clone, PartialEq)]
pub struct RunStopped {
    pub skipped: bool,
    pub detail: String,
    pub task: Option<String>,
}

pub fn skipped(detail: impl Into<String>) -> RunStopped {
    RunStopped {
        skipped: true,
        detail: detail.into(),
        task: None,
    }
}

pub fn failed(detail: impl Into<String>) -> RunStopped {
    RunStopped {
        skipped: false,
        detail: detail.into(),
        task: None,
    }
}

pub fn failed_with(detail: impl Into<String>, task: Option<String>) -> RunStopped {
    RunStopped {
        skipped: false,
        detail: detail.into(),
        task,
    }
}

/// git/paths.ts's `truncate`: `text` cut to `max` bytes at a character's start, saying how much went.
pub fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… [truncated {} bytes]", &text[..end], text.len() - end)
}

fn tail(t: &str) -> String {
    truncate(t, 2000)
}

async fn collect(mut r: impl tokio::io::AsyncRead + Unpin) -> String {
    let mut out: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.len() <= 4 * MAX_PRECHECK_CHARS * 4 {
                    out.extend_from_slice(&buf[..n]);
                }
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Runs `command` in `cwd` with `env` over the agents' environment (None removes a variable): what it printed, or why
/// the run stops.
pub async fn run_precheck(
    env: &[(String, Option<String>)],
    command: &str,
    cwd: &str,
) -> Result<String, RunStopped> {
    run_precheck_for(env, command, cwd, PRECHECK_LIMIT).await
}

pub async fn run_precheck_for(
    env: &[(String, Option<String>)],
    command: &str,
    cwd: &str,
    limit: Duration,
) -> Result<String, RunStopped> {
    let mut cmd = tokio::process::Command::new("bash");
    cmd.arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    // Stopped with all it started when its time is up or the run goes.
    let mut running =
        Running::spawn(&mut cmd).map_err(|e| failed(format!("its precheck failed: {e}")))?;
    let stdout = running.stdout.take();
    let stderr = running.stderr.take();
    let ran = tokio::time::timeout(limit, async {
        let out = async {
            match stdout {
                Some(s) => collect(s).await,
                None => String::new(),
            }
        };
        let err = async {
            match stderr {
                Some(s) => collect(s).await,
                None => String::new(),
            }
        };
        tokio::join!(out, err, running.wait())
    })
    .await;
    let Ok((stdout, stderr, status)) = ran else {
        running.stop().await;
        return Err(failed(format!(
            "its precheck failed: it was still running after {}",
            effect_duration(limit)
        )));
    };
    running.ended();
    let status = status.map_err(|e| failed(format!("its precheck failed ({e})")))?;
    let Some(code) = status.code() else {
        return Err(failed("its precheck failed (it was killed by a signal)"));
    };
    let stdout = huntaway_prompts::js::trim(&stdout).to_owned();
    let stderr = huntaway_prompts::js::trim(&stderr).to_owned();
    match code {
        0 => Ok(cut(&stdout, MAX_PRECHECK_CHARS)),
        1 => {
            let said = [&stdout, &stderr].into_iter().find(|x| !x.is_empty());
            Err(skipped(format!(
                "Skipped: its precheck found nothing to do (exit 1){}",
                said.map(|s| format!(": {}", tail(s))).unwrap_or_default()
            )))
        }
        _ => {
            let said = if stderr.is_empty() {
                tail(&stdout)
            } else {
                tail(&stderr)
            };
            Err(failed(format!(
                "its precheck failed (exit status: {code}){}",
                if said.is_empty() {
                    String::new()
                } else {
                    format!(": {said}")
                }
            )))
        }
    }
}

/// Effect's `Duration.format` of whole seconds and minutes: `2m`, `30s`.
fn effect_duration(d: Duration) -> String {
    let s = d.as_secs();
    let (m, s) = (s / 60, s % 60);
    match (m, s) {
        (0, s) => format!("{s}s"),
        (m, 0) => format!("{m}m"),
        (m, s) => format!("{m}m {s}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a precheck started goes with it, when its run goes (its task aborted) and when its time is up.
    #[tokio::test]
    async fn what_a_precheck_started_goes_with_it() {
        for limit in [PRECHECK_LIMIT, Duration::from_secs(1)] {
            let dir = tempfile::tempdir().unwrap();
            let cwd = dir.path().to_str().unwrap().to_owned();
            // Its `sleep` holds a connection open, whose other end sees it close once that has gone.
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let command =
                format!("exec 3<>/dev/tcp/127.0.0.1/{port}; sleep 1000 & echo up >&3; wait");
            let run =
                tokio::spawn(async move { run_precheck_for(&[], &command, &cwd, limit).await });
            let (mut held, _) = listener.accept().await.unwrap();
            held.read_exact(&mut [0u8; 3]).await.unwrap();
            if limit == PRECHECK_LIMIT {
                run.abort();
            } else {
                let stopped = run.await.unwrap().unwrap_err();
                assert_eq!(
                    stopped.detail,
                    "its precheck failed: it was still running after 1s"
                );
            }
            let mut rest = vec![];
            tokio::time::timeout(Duration::from_secs(30), held.read_to_end(&mut rest))
                .await
                .expect("it ran on")
                .unwrap();
        }
    }
}
