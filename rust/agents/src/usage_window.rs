//! Restarting 5-hour windows (agents/UsageWindow.ts and WindowPrompt.ts; huntaway's agent/window.ts). A plan's
//! session limit runs for five hours from the first message after the last window ended, so a window that ends while
//! nothing is running leaves the next one to start whenever work does. For each config with `restart_window` on whose
//! plan has the window, the board sends one short prompt just after it ends ([`GRACE_MS`] late), with no session kept.
//!
//! What it knows of the window is the config's usage (`huntaway_board::usage::Usages`): fetched when the config is
//! first seen with the setting on, again before and after each prompt, and kept up to date by runs' `rate_limit_event`s,
//! the prompt's own included. A plan whose usage has never shown a session limit is sent nothing, nor is a config
//! that's out of usage; a prompt whose own rate limits show no 5-hour window, with usage that doesn't show one either,
//! stops the restarts until the setting is turned on again (or the server restarts). A prompt that fails, or that
//! doesn't leave a window running, is tried again later, backing off from [`RETRY_MS`] up to [`MAX_RETRY_MS`]. Not
//! through a proxy, nor for an ACP config. A Codex config's window is started by a low-effort turn of its cheapest model
//! (`CodexQueries::title`, R6.1, given with [`UsageWindow::set_codex`]), and only its usage says whether it did.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_board::usage::limits::field;
use huntaway_board::usage::{SessionReset, Usages};
use huntaway_platform::db::Db;
use huntaway_platform::proc::{Proc, RunOptions};
use huntaway_prompts::texts::side_calls::{WINDOW_PROMPT, WINDOW_SYSTEM_PROMPT};
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent;
use serde_json::Value;

use crate::config_env::claude_call_env;
use crate::titles::BoxFuture;
use crate::tokens::calls::spent_from_claude_stream;
use crate::tokens::side_calls::{Purpose, SideCalls};

/// How often the loop looks at the windows.
pub const TICK: Duration = Duration::from_secs(30);
/// How long after a window's reset the prompt is sent, for clocks that disagree.
pub const GRACE_MS: i64 = 60_000;
/// How long after a failed prompt the next is tried, doubling each time up to `MAX_RETRY_MS`.
pub const RETRY_MS: i64 = 5 * 60_000;
pub const MAX_RETRY_MS: i64 = 60 * 60_000;

/// What `claude` printed (stream-json lines), and why it failed if it exited badly: its output is read either way.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptOutput {
    pub stdout: String,
    pub error: Option<String>,
}

/// The throwaway prompt that starts a config's next window (`WindowPrompt`): a trait so tests give its output.
pub trait WindowPrompt: Send + Sync + 'static {
    /// Fails with why it couldn't be sent.
    fn send<'a>(
        &'a self,
        config: &'a AgentConfigRow,
    ) -> BoxFuture<'a, Result<PromptOutput, String>>;
}

/// `claude -p --model haiku --output-format stream-json --verbose --tools "" --strict-mcp-config
/// --no-session-persistence --disable-slash-commands --system-prompt "Reply with only the word OK."`, `OK` on its
/// input, with the config's folder, in the data folder, for up to 60 seconds.
pub struct ClaudeWindowPrompt {
    proc: Proc,
    claude_bin: String,
    data_dir: PathBuf,
    home: PathBuf,
    agent_env: Vec<(String, Option<String>)>,
}

impl ClaudeWindowPrompt {
    pub fn new(
        claude_bin: impl Into<String>,
        data_dir: PathBuf,
        home: PathBuf,
        agent_env: Vec<(String, Option<String>)>,
    ) -> ClaudeWindowPrompt {
        ClaudeWindowPrompt {
            proc: Proc::new(),
            claude_bin: claude_bin.into(),
            data_dir,
            home,
            agent_env,
        }
    }
}

impl WindowPrompt for ClaudeWindowPrompt {
    fn send<'a>(
        &'a self,
        config: &'a AgentConfigRow,
    ) -> BoxFuture<'a, Result<PromptOutput, String>> {
        Box::pin(async move {
            let mut env = self.agent_env.clone();
            // The window's prompt goes on the config's own login, never its proxy's key (the TypeScript's `null` key).
            let mut own = config.clone();
            own.api_key = None;
            env.extend(
                claude_call_env(&own, &self.home)
                    .into_iter()
                    .map(|(k, v)| (k, Some(v))),
            );
            let args = [
                "-p",
                "--model",
                "haiku",
                "--output-format",
                "stream-json",
                "--verbose",
                "--tools",
                "",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--disable-slash-commands",
                "--system-prompt",
                WINDOW_SYSTEM_PROMPT,
            ];
            let out = self
                .proc
                .run(
                    &self.claude_bin,
                    &args,
                    RunOptions {
                        cwd: Some(self.data_dir.clone()),
                        timeout: Some(Duration::from_secs(60)),
                        env,
                        stdin: Some(WINDOW_PROMPT.to_owned()),
                    },
                )
                .await
                .map_err(|e| format!("failed to run claude: {}", e.reason))?;
            let error = (out.code != 0).then(|| {
                format!(
                    "claude exited with exit status: {}: {}",
                    out.code,
                    crate::json::js_trim(&out.stderr)
                )
            });
            Ok(PromptOutput {
                stdout: out.stdout,
                error,
            })
        })
    }
}

/// No window prompts (a test board): every prompt fails, and no model runs.
pub struct NoWindowPrompt;

impl WindowPrompt for NoWindowPrompt {
    fn send<'a>(
        &'a self,
        _config: &'a AgentConfigRow,
    ) -> BoxFuture<'a, Result<PromptOutput, String>> {
        Box::pin(async { Err("no window prompts in tests".into()) })
    }
}

/// What the loop knows of one config, while its setting is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Watch {
    /// Its usage has been fetched since the setting was seen on.
    pub fetched: bool,
    /// Its plan has shown a session limit.
    pub has_window: bool,
    /// A prompt's own rate limits showed no 5-hour window.
    pub no_window: bool,
    pub failures: u32,
    /// When to try again (ms since the epoch).
    pub retry_at: Option<i64>,
}

/// The plan has no 5-hour window (or none has been seen yet), it runs until `at`, or it ended (`GRACE_MS` ago) and
/// has not started again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    None,
    Open(i64),
    Ended,
}

/// The window as `reset` shows it at `now`, and the watch with what that taught it (a session limit seen).
pub fn window_of(reset: &SessionReset, w: &Watch, now: i64) -> (Window, Watch) {
    let mut watch = *w;
    if !matches!(reset, SessionReset::None) {
        watch.has_window = true;
    }
    if !watch.has_window || watch.no_window {
        return (Window::None, watch);
    }
    if let SessionReset::At(at) = reset
        && at + GRACE_MS > now
    {
        return (Window::Open(*at), watch);
    }
    (Window::Ended, watch)
}

/// Whether a `rate_limit_event` showed a 5-hour window, if it showed any rate limits at all (`showsFiveHour`): the
/// first request after a window ends reports it as its `rateLimitType` but leaves it out of `unifiedWindows`.
pub fn shows_five_hour(v: &Value) -> Option<bool> {
    let info = field(Some(v), "rate_limit_info");
    let windows = field(info, "unifiedWindows").filter(|w| w.is_object());
    let ty = field(info, "rateLimitType").and_then(Value::as_str);
    if windows.is_none() && ty.is_none() {
        return None;
    }
    Some(field(windows, "five_hour").is_some_and(Value::is_object) || ty == Some("five_hour"))
}

/// The throwaway prompt a Codex config's window is started with (the Claude one's is [`WindowPrompt`]'s).
const CODEX_WINDOW_SYSTEM: &str = "Reply with only the word OK.";
const CODEX_WINDOW_PROMPT: &str = "OK";

pub struct UsageWindow {
    db: Arc<Db>,
    usage: Arc<Usages>,
    prompt: Arc<dyn WindowPrompt>,
    side_calls: SideCalls,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    watches: Mutex<HashMap<String, Watch>>,
    /// Codex, and the folder its window's turn runs in (the data folder).
    codex: std::sync::OnceLock<(Arc<crate::codex::queries::CodexQueries>, String)>,
}

impl UsageWindow {
    /// Over the board's database and usage, with the real clock.
    pub fn new(db: Arc<Db>, usage: Arc<Usages>, prompt: Arc<dyn WindowPrompt>) -> Arc<UsageWindow> {
        UsageWindow::with_clock(
            db,
            usage,
            prompt,
            Arc::new(|| chrono::Utc::now().timestamp_millis()),
        )
    }

    /// Codex's window turns from now on (`CodexQueries::title`), in `cwd` (the data folder).
    pub fn set_codex(&self, codex: Arc<crate::codex::queries::CodexQueries>, cwd: String) {
        let _ = self.codex.set((codex, cwd));
    }

    /// With `clock` (ms since the epoch), for tests: the usage's own clock should be the same.
    pub fn with_clock(
        db: Arc<Db>,
        usage: Arc<Usages>,
        prompt: Arc<dyn WindowPrompt>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Arc<UsageWindow> {
        Arc::new(UsageWindow {
            side_calls: SideCalls::new(db.clone()),
            db,
            usage,
            prompt,
            clock,
            watches: Mutex::default(),
            codex: std::sync::OnceLock::new(),
        })
    }

    fn watches(&self) -> std::sync::MutexGuard<'_, HashMap<String, Watch>> {
        self.watches.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What it knows of a config, while its setting is on.
    pub fn watch(&self, config: &str) -> Option<Watch> {
        self.watches().get(config).copied()
    }

    /// Take in the `rate_limit_event`s in Claude's stream-json output, as a run's are: whether they showed a 5-hour
    /// window, if they showed any rate limits.
    fn read_output(&self, config: &str, stdout: &str) -> Option<bool> {
        let mut reported = None;
        for l in stdout.split('\n') {
            let Ok(v) = huntaway_store::json_text::from_str::<Value>(l) else {
                continue;
            };
            if v.get("type").and_then(Value::as_str) != Some("rate_limit_event") {
                continue;
            }
            self.usage.on_rate_limit(config, &v);
            if let Some(shows) = shows_five_hour(&v) {
                reported = Some(reported == Some(true) || shows);
            }
        }
        reported
    }

    /// Send the prompt that starts a window: whether its rate limits showed a 5-hour window, if they said. Its tokens
    /// are kept.
    async fn ping(&self, c: &AgentConfigRow) -> Result<Option<bool>, String> {
        // Codex's: a low-effort turn of its cheapest model, away from any repository, as titles are. Its reply doesn't
        // say whether a window started; its usage does.
        if c.agent == Agent::Codex {
            let Some((codex, cwd)) = self.codex.get() else {
                return Err("this server asks Codex nothing".into());
            };
            let answer = codex
                .title(c, cwd, CODEX_WINDOW_SYSTEM, CODEX_WINDOW_PROMPT)
                .await;
            if let Some(spent) = &answer.spent {
                self.side_calls
                    .record(Purpose::Window, None, Some(&c.id), spent);
            }
            return answer.reply.map(|_| None);
        }
        let out = self.prompt.send(c).await?;
        if let Some(spent) = spent_from_claude_stream(&out.stdout) {
            self.side_calls
                .record(Purpose::Window, None, Some(&c.id), &spent);
        }
        let reported = self.read_output(&c.id, &out.stdout);
        if let Some(e) = out.error {
            return Err(e);
        }
        Ok(reported)
    }

    /// Send the prompt if the config's window has ended. What it knows after.
    async fn check(&self, c: &AgentConfigRow, start: Watch, now: i64) -> Watch {
        let mut w = start;
        let window = |w: &mut Watch| {
            let (win, next) = window_of(&self.usage.session_reset(&c.id), w, now);
            *w = next;
            win
        };
        if w.retry_at.is_some_and(|r| r > now) {
            return w;
        }
        if !w.fetched {
            w.fetched = true;
            self.usage.refresh(&c.id).await;
        }
        if window(&mut w) != Window::Ended || self.usage.out_until(&c.id).is_some() {
            return w;
        }
        // Someone may have started it since the numbers were last updated.
        self.usage.refresh(&c.id).await;
        if window(&mut w) != Window::Ended {
            return w;
        }
        let result = self.ping(c).await;
        // The first request after a window ends can still report the old one, or leave the 5-hour window out of its
        // rate limits, so the usage, asked again, says whether the next started.
        let shown = if self.usage.refresh(&c.id).await {
            Some(!matches!(
                self.usage.session_reset(&c.id),
                SessionReset::None
            ))
        } else {
            None
        };
        let no_window = match &result {
            Ok(Some(r)) => !r && shown != Some(true),
            Ok(None) => c.agent == Agent::Codex && shown == Some(false),
            Err(_) => false,
        };
        if no_window {
            tracing::info!(
                module = "window",
                "window: config={} not restarting its 5-hour window: its plan doesn't have one",
                c.name
            );
            return Watch {
                no_window: true,
                ..w
            };
        }
        let after = window(&mut w);
        if let (Ok(_), Window::Open(at)) = (&result, after) {
            tracing::info!(
                module = "window",
                "window: config={} started the next 5-hour window, until {}",
                c.name,
                huntaway_board::usage::limits::timestamp(at / 1000)
            );
            return Watch {
                failures: 0,
                retry_at: None,
                ..w
            };
        }
        let wait = (RETRY_MS * 2_i64.pow(w.failures.min(4))).min(MAX_RETRY_MS);
        let why = match &result {
            Err(e) => e.clone(),
            Ok(_) => "no window is running after it".into(),
        };
        tracing::warn!(
            module = "window",
            "window: config={} restarting the 5-hour window failed ({why}); trying again in {} minutes",
            c.name,
            wait / 60_000
        );
        Watch {
            failures: w.failures + 1,
            retry_at: Some(now + wait),
            ..w
        }
    }

    /// One look at every config with the setting on: a prompt to each whose window has ended.
    pub async fn tick(&self) {
        let all = match self.db.read(agent_config::list) {
            Ok(all) => all,
            Err(e) => {
                tracing::warn!(module = "window", "window: restarting 5-hour windows: {e}");
                return;
            }
        };
        let configs: Vec<AgentConfigRow> = all
            .into_iter()
            .filter(|c| {
                c.restart_window && c.agent != Agent::Acp && self.usage.proxy(&c.id).is_none()
            })
            .collect();
        // A setting turned off forgets what it knew, so turning it on again starts afresh.
        self.watches()
            .retain(|id, _| configs.iter().any(|c| &c.id == id));
        for c in &configs {
            let w = self.watch(&c.id).unwrap_or_default();
            let next = self.check(c, w, (self.clock)()).await;
            self.watches().insert(c.id.clone(), next);
        }
    }

    /// The loop: a look at once, then every `TICK` after each ends, for as long as the task runs.
    pub fn spawn_loop(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                me.tick().await;
                tokio::time::sleep(TICK).await;
            }
        })
    }
}
