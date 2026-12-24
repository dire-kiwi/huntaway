//! What the terminals are kept in: a tmux server of the data folder's own.

use crate::app::Inner;
use crate::platform::proc::{Out, proc};
use crate::platform::text::secs;

/// What a socket's path may be at most, on any system.
const MAX_PATH: usize = 103;
/// Runs a tool in the user's shell, and lets them read why it failed.
pub const TOOL: &str = r#""${SHELL:-/bin/sh}" -lc "$IA_TOOL_COMMAND"; s=$?; [ "$s" -eq 0 ] || { printf '\n%s exited with status %d. Press Enter to close.' "$IA_TOOL_NAME" "$s"; read -r _; }"#;

pub fn socket(app: &Inner) -> String {
    app.dir.file("tmux.sock").to_string_lossy().into_owned()
}
/// Why there can't be terminals here.
pub fn problem(app: &Inner) -> Option<String> {
    let socket = socket(app);
    if socket.len() > MAX_PATH {
        return Some(format!("the data folder's path is too long for tmux's socket ({socket}): terminals need a shorter one"));
    }
    let is_there = crate::platform::proc::on_path(&app.config.path, "tmux");
    (!is_there).then(|| "tmux is not installed on this host".into())
}
pub fn env(app: &Inner) -> Vec<(String, Option<String>)> {
    let own = [("TMUX", None), ("TMUX_PANE", None), ("TERM", Some("xterm-256color")), ("COLORTERM", Some("truecolor")), ("TERM_PROGRAM", Some("huntaway"))];
    app.config.agent_env().into_iter().chain(own.map(|(k, v)| (k.to_owned(), v.map(str::to_owned)))).collect()
}
pub async fn run(app: &Inner, args: impl IntoIterator<Item = String>) -> Result<Out, String> {
    proc("tmux").args(["-S", &socket(app)]).args(args).envs(env(app)).limit(secs(30)).run().await
}

pub fn name(task: &str, tool: Option<&str>) -> String {
    tool.map_or_else(|| format!("ia-{task}"), |tool| format!("ia-{task}~{tool}"))
}
/// The task and the tool a session is of.
pub fn of(name: &str) -> Option<(&str, Option<&str>)> {
    let rest = name.strip_prefix("ia-")?;
    let (task, tool) = rest.split_once('~').map_or((rest, None), |(task, tool)| (task, Some(tool)));
    (!task.is_empty()).then_some((task, tool))
}
pub async fn exists(app: &Inner, name: &str) -> bool {
    run(app, ["has-session".into(), "-t".into(), format!("={name}")]).await.is_ok_and(|o| o.ok())
}
/// The sessions there are, and how many look at each.
pub async fn sessions(app: &Inner) -> Vec<(String, u32)> {
    let out = run(app, ["list-sessions", "-F", "#{session_name} #{session_attached}"].map(str::to_owned)).await;
    let text = out.ok().filter(Out::ok).map(|o| o.stdout).unwrap_or_default();
    text.lines().filter_map(|l| l.rsplit_once(' ')).map(|(name, n)| (name.to_owned(), n.parse().unwrap_or(0))).collect()
}
pub async fn kill(app: &Inner, name: &str) {
    let _ = run(app, ["kill-session".into(), "-t".into(), format!("={name}")]).await;
}
