//! Starts a login's next five hours of usage as soon as its last ones end, with a word to a small model, for the configs
//! that ask for it.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;

use super::codex;
use super::titles::claude_call;
use super::tokens::counts::Spent;
use super::tokens::record_call;
use crate::app::{App, Inner};
use crate::contract::types::{Agent, AgentConfig};
use crate::error::Res;
use crate::platform::json;
use crate::platform::time;
use crate::profiles::configs;
use crate::profiles::limits::shows_five_hour;
use crate::profiles::usage::{self, Reset};

const TICK: Duration = Duration::from_secs(30);
const GRACE_MS: i64 = 60_000;
const RETRY_MS: i64 = 5 * 60_000;
const SYSTEM: &str = "Reply with only the word OK.";
const PROMPT: &str = "OK";

/// What is known of a config's windows since the server started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Watch {
    asked: bool,
    /// It was seen to have windows, though one that has ended may not be told of.
    has_window: bool,
    /// Its plan hasn't any.
    no_window: bool,
    failures: u32,
    retry_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Window {
    None,
    Open(i64),
    Ended,
}
impl Watch {
    fn window(&mut self, reset: Reset, now: i64) -> Window {
        self.has_window |= reset != Reset::None;
        match reset {
            _ if !self.has_window || self.no_window => Window::None,
            Reset::At(at) if at + GRACE_MS > now => Window::Open(at),
            _ => Window::Ended,
        }
    }
    /// Notes that a word didn't start one, and gives how many minutes it is until the next.
    fn failed(&mut self, now: i64) -> i64 {
        let wait = (RETRY_MS << self.failures.min(4)).min(60 * 60_000);
        self.failures += 1;
        self.retry_at = Some(now + wait);
        wait / 60_000
    }
}

/// Reads Claude Code's word on its limits, and whether it told of a window of five hours, if it told of any.
fn read_limits(app: &Inner, config: &str, stdout: &str) -> Res<Option<bool>> {
    let mut told = None;
    let events = stdout.lines().filter_map(|l| json::from_str::<Value>(l).ok()).filter(|v| v["type"] == "rate_limit_event");
    for event in events {
        let info = &event["rate_limit_info"];
        usage::on_rate_limit(app, config, info)?;
        told = shows_five_hour(info).map(|shows| shows || told == Some(true)).or(told);
    }
    Ok(told)
}
/// Has a small model say a word. Gives whether the login was told to have a window, if that was said.
async fn say(app: &Inner, c: &AgentConfig) -> Result<Option<bool>, String> {
    let keep = |spent: Option<Spent>| spent.iter().for_each(|spent| record_call(app, "window", None, Some(&c.id), spent));
    if c.agent == Agent::Codex {
        let (reply, spent) = codex::queries::title(app, c, SYSTEM, PROMPT).await;
        keep(spent);
        return reply.map(|_| None);
    }
    let args = ["-p", "--model", "haiku", "--output-format", "stream-json", "--verbose", "--tools", "", "--strict-mcp-config"];
    let more = ["--no-session-persistence", "--disable-slash-commands", "--system-prompt", SYSTEM];
    let out = claude_call(app, Some(c), &[&args[..], &more].concat(), PROMPT).await?;
    keep(Spent::claude_stream(&out.stdout));
    let told = read_limits(app, &c.id, &out.stdout).map_err(|e| e.text())?;
    if out.ok() { Ok(told) } else { Err(format!("claude exited with exit status: {}: {}", out.code, out.stderr.trim())) }
}

async fn check(app: &Inner, c: &AgentConfig, w: &mut Watch) -> Res<()> {
    let now = time::now_ms();
    if w.retry_at.is_some_and(|at| at > now) {
        return Ok(());
    }
    if !std::mem::replace(&mut w.asked, true) {
        usage::refresh(app, &c.id).await?;
    }
    if w.window(usage::session_reset(app, &c.id), now) != Window::Ended || usage::out_until(app, &c.id).is_some() {
        return Ok(());
    }
    usage::refresh(app, &c.id).await?;
    if w.window(usage::session_reset(app, &c.id), now) != Window::Ended {
        return Ok(());
    }
    let said = say(app, c).await;
    let known = usage::refresh(app, &c.id).await?;
    let reset = usage::session_reset(app, &c.id);
    let shown = known.then_some(reset != Reset::None);
    if has_none(&said, shown, c.agent) {
        crate::info!("window", "config={} not restarting its 5-hour window: its plan doesn't have one", c.name);
        w.no_window = true;
        return Ok(());
    }
    let why = match (said, w.window(reset, now)) {
        (Ok(_), Window::Open(until)) => {
            crate::info!("window", "config={} started the next 5-hour window, until {}", c.name, time::iso(until));
            (w.failures, w.retry_at) = (0, None);
            return Ok(());
        }
        (Err(why), _) => why,
        _ => "no window is running after it".into(),
    };
    let minutes = w.failed(now);
    crate::warn!("window", "config={} restarting the 5-hour window failed ({why}); trying again in {minutes} minutes", c.name);
    Ok(())
}
/// Whether a word was answered by a login without windows.
fn has_none(said: &Result<Option<bool>, String>, shown: Option<bool>, agent: Agent) -> bool {
    match said {
        Err(_) => false,
        Ok(Some(told)) => !told && shown != Some(true),
        Ok(None) => agent == Agent::Codex && shown == Some(false),
    }
}

async fn tick(app: &Inner, watches: &mut HashMap<String, Watch>) -> Res<()> {
    let mut all = app.read(|t| configs::rows(t))?;
    all.retain(|c| c.restart_window && c.agent != Agent::Acp && usage::proxy(app, c).is_none());
    watches.retain(|id, _| all.iter().any(|c| c.id == *id));
    for c in all {
        check(app, &c, watches.entry(c.id.clone()).or_default()).await?;
    }
    Ok(())
}
pub async fn restarting(app: App) -> Res<()> {
    let mut watches = HashMap::new();
    loop {
        if let Err(e) = tick(&app, &mut watches).await {
            crate::warn!("window", "restarting 5-hour windows failed: {e}");
        }
        tokio::time::sleep(TICK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * 60_000;
    const NOW: i64 = 1_794_441_600_000;

    #[test]
    fn a_window_that_was_seen_ends_when_it_is_not_told_of() {
        let mut w = Watch::default();
        assert_eq!(w.window(Reset::None, NOW), Window::None);
        assert_eq!(w.window(Reset::At(NOW + HOUR), NOW), Window::Open(NOW + HOUR));
        assert_eq!((w.window(Reset::At(NOW - 30_000), NOW), w.window(Reset::At(NOW - HOUR), NOW)), (Window::Open(NOW - 30_000), Window::Ended));
        assert_eq!((w.window(Reset::None, NOW), Watch::default().window(Reset::Unknown, NOW)), (Window::Ended, Window::Ended));
        w.no_window = true;
        assert_eq!(w.window(Reset::At(NOW - HOUR), NOW), Window::None);
        let mut w = Watch::default();
        assert_eq!([(); 6].map(|()| w.failed(NOW)), [5, 10, 20, 40, 60, 60]);
        assert_eq!(w.retry_at, Some(NOW + HOUR));
    }

    #[tokio::test]
    async fn a_word_starts_the_next_window() {
        let b = crate::testing::board().await;
        let dir = b.dir.text();
        let config = |id: &str| {
            let cols = crate::platform::row::Cols::new().set("id", id).set("name", id).set("config_dir", format!("{dir}/none")).set("created_at", time::now());
            b.tx(|t| crate::platform::row::Rows::insert(&**t, "agent_configs", &cols.set("restart_window", true))).unwrap();
            b.read(|t| configs::get(t, id)).unwrap().unwrap()
        };
        let soon = time::now_ms().div_euclid(1000) + 5 * 3600;
        let say = |windows: Value| {
            let event = serde_json::json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "unifiedWindows": windows}});
            let script = format!("#!/bin/sh\ncat > /dev/null\necho '{event}'\n");
            crate::testing::script(&b.config.claude_bin, &script);
        };
        let ended = |id: &str| {
            let limits = [crate::contract::types::UsageLimit { id: "session".into(), resets_at: Some(time::iso(time::now_ms() - HOUR)), ..Default::default() }];
            usage::set_limits(&b, id, &limits, None);
        };

        let (c, mut w) = (config("c1"), Watch::default());
        ended("c1");
        say(serde_json::json!({"five_hour": {"utilization": 0.01, "resetsAt": soon}}));
        check(&b, &c, &mut w).await.unwrap();
        assert_eq!((usage::session_reset(&b, "c1"), w.failures), (Reset::At(soon * 1000), 0));

        let (c, mut w) = (config("c2"), Watch::default());
        ended("c2");
        say(serde_json::json!({"seven_day": {"utilization": 0.3, "resetsAt": soon}}));
        check(&b, &c, &mut w).await.unwrap();
        assert_eq!((w.no_window, w.failures), (true, 0));

        let (c, mut w) = (config("c3"), Watch::default());
        ended("c3");
        crate::testing::script(&b.config.claude_bin, "#!/bin/sh\nexit 1\n");
        check(&b, &c, &mut w).await.unwrap();
        assert_eq!((w.no_window, w.failures, w.retry_at.is_some()), (false, 1, true));
    }
}
