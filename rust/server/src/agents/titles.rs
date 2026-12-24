//! Titles written by a small model (docs/plan/06-agents.md): a task's from its description, and again as the user's
//! messages change what it is about.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use super::tokens::{counts::Spent, record_call};
use super::{acp, codex};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::platform::changes::Actor;
use crate::platform::json;
use crate::platform::proc::proc;
use crate::platform::row::Rows;
use crate::platform::text::{some, uuid};
use crate::profiles::configs;
use crate::prompts::titles::{TITLE_FROM_DESCRIPTION, TITLE_REFRESH, title_input};
use crate::runs::launch::{api_env, config_of};
use crate::tasks::repo::{self, Edit, put};
use crate::tasks::{self, unless_gone};
use crate::threads::readers::{UserReplies, user_replies};
use crate::warn;

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_WORDS: usize = 10;
const MESSAGE_CHARS: usize = 1500;
const AGENT_CHARS: usize = 300;
const DESCRIPTION_CHARS: usize = 3000;
const MESSAGES: usize = 30;

/// The start of a text, saying where it was cut.
pub fn head(s: &str, n: usize) -> String {
    s.char_indices().nth(n).map_or_else(|| s.to_owned(), |(at, _)| format!("{}…", &s[..at]))
}
fn tail(s: &str, n: usize) -> String {
    let len = s.chars().count();
    if len <= n { s.to_owned() } else { format!("…{}", s.chars().skip(len - n).collect::<String>()) }
}

/// A model's reply as a title: its first line, without what models put around one.
pub fn clean(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let line = line.trim_start_matches('#').trim();
    let line = line.strip_prefix("Title:").unwrap_or(line).trim();
    let line = line.trim_matches(['"', '\'', '`', '*', '“', '”']).trim_end_matches(['.', '!', ':', ';']).trim();
    line.chars().take(120).collect()
}

fn words_of(s: &str) -> String {
    let plain: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// Whether a reply says, in whatever words, that the title stays.
fn is_keep(reply: &str, current: &str) -> bool {
    const FILLER: &str = "keep keeping kept the task s title current existing same original present its it this as is unchanged no change \
        changes changed needed still fits fine applies accurate stays remains nothing needs ok good";
    const SAYS: [&str; 11] = ["keep", "keeping", "kept", "unchanged", "change", "changes", "changed", "fits", "fine", "applies", "accurate"];
    if reply.trim().strip_prefix("KEEP").is_some_and(|rest| !rest.starts_with(char::is_alphanumeric)) {
        return true;
    }
    let (reply, title) = (format!(" {} ", words_of(reply)), words_of(current));
    let left = if title.is_empty() { reply } else { reply.replacen(&format!(" {title} "), " ", 1) };
    let words: Vec<&str> = left.split_whitespace().collect();
    !words.is_empty()
        && words.iter().all(|w| FILLER.split_whitespace().any(|f| f == *w))
        && words.iter().any(|w| SAYS.contains(w) || matches!(*w, "stays" | "remains"))
}
fn new_title(reply: &str, current: &str) -> Option<String> {
    let words = reply.split_whitespace().count();
    (!is_keep(reply, current) && (1..=MAX_WORDS).contains(&words)).then(|| reply.to_owned())
}

/// Whether a message may change what a task is about: it says more than which files and links it came with.
pub fn worth_asking(text: &str) -> bool {
    let mut attached = false;
    text.lines().map(str::trim).any(|line| {
        attached = line == "Attached files:" || (attached && line.starts_with("- "));
        !attached && line.split_whitespace().any(|w| !w.starts_with("http://") && !w.starts_with("https://"))
    })
}

fn refresh_input(task: &Task, said: UserReplies, queued: Option<String>) -> String {
    let mut all = said.replies;
    let mut since = said.since;
    let steers = task.steering.iter().filter(|s| !s.from_agent).map(|s| s.text.clone());
    for text in steers.chain(queued).filter(|t| !t.trim().is_empty()) {
        all.push((since.take(), text));
    }
    all.dedup_by(|m, prev| m.0.is_none() && prev.1.trim() == m.1.trim());
    let skip = all.len().saturating_sub(MESSAGES);
    let mut out = format!("<title>{}</title>\n\n<task>\n{}\n</task>\n", task.title.trim(), head(task.description.trim(), DESCRIPTION_CHARS));
    if skip + said.earlier > 0 {
        out += &format!("\n({} earlier messages left out)\n", skip + said.earlier);
    }
    for (before, text) in &all[skip..] {
        out += "\n<message>\n";
        if let Some(before) = before.as_deref().and_then(some) {
            out += &format!("<agent>{}</agent>\n", tail(&before, AGENT_CHARS));
        }
        out += &format!("{}\n</message>\n", head(text.trim(), MESSAGE_CHARS));
    }
    out
}

/// A config's Claude Code, called by the board itself: its answer, and what that used.
pub async fn claude_call(app: &Inner, config: Option<&AgentConfig>, args: &[&str], input: &str) -> Result<crate::platform::proc::Out, String> {
    let env = app.read(|t| api_env(t, config)).map_err(|e| e.text())?;
    let mut call = proc(&app.config.claude_bin).args(args.iter().copied()).cwd(app.dir.text()).envs(app.config.agent_env()).envs(env);
    if let Some(config) = config {
        call = call.env("CLAUDE_CONFIG_DIR", configs::claude_dir(&config.config_dir, &app.config.home));
    }
    call.stdin(input).limit(TIMEOUT).run().await
}
async fn ask_claude(app: &Inner, config: Option<&AgentConfig>, system: &str, input: &str) -> (Result<String, String>, Option<Spent>) {
    let args = ["-p", "--model", "haiku", "--output-format", "json", "--tools", "", "--strict-mcp-config"];
    let more = ["--no-session-persistence", "--disable-slash-commands", "--system-prompt", system];
    let out = match claude_call(app, config, &[&args[..], &more[..]].concat(), input).await {
        Ok(out) => out,
        Err(why) => return (Err(why), None),
    };
    let result = json::from_str::<Value>(&out.stdout).ok().filter(|v| v["type"] == "result");
    let spent = result.as_ref().map(Spent::claude);
    let reply = match result {
        _ if !out.ok() => Err(format!("claude exited with exit status: {}: {}", out.code, out.stderr.trim())),
        None => Err("claude's reply isn't a result".to_owned()),
        Some(r) if r["is_error"] == true => Err(format!("claude failed: {}", r["result"].as_str().unwrap_or_default())),
        Some(r) => Ok(r["result"].as_str().unwrap_or_default().to_owned()),
    };
    (reply, spent)
}
/// What a small model of the task's config answers.
pub async fn ask(app: &Inner, task: &Task, system: &str, input: &str) -> Result<String, String> {
    let config = app.read(|t| config_of(t, task)).map_err(|e| e.text())?;
    let (reply, spent) = match &config {
        Some(c) if c.agent == Agent::Codex => codex::queries::title(app, c, system, input).await,
        Some(c) if c.agent == Agent::Acp => acp::queries::title(app, c, system, input).await,
        _ => ask_claude(app, config.as_ref(), system, input).await,
    };
    if let Some(spent) = spent {
        record_call(app, "title", Some(&task.id), config.as_ref().map(|c| c.id.as_str()), &spent);
    }
    reply
}
async fn ask_title(app: &Inner, task: &Task, system: &str, input: &str) -> Result<String, String> {
    let title = clean(&ask(app, task, system, input).await?);
    if title.is_empty() { Err("the model returned no title".into()) } else { Ok(title) }
}

/// Gives the task a title, unless the user did, or it isn't `old` any more.
async fn save(app: &App, id: &str, old: Option<&str>, title: String) {
    let change = |t: &Task| {
        if t.title_pinned || old.is_some_and(|old| old != t.title) || t.title == title {
            return None;
        }
        let mut edit = Edit::of(t);
        put!(edit.title = title);
        Some(edit)
    };
    if let Err(e) = unless_gone(tasks::change(app, id, Actor::Board, change).await) {
        warn!("titles", "task {id}: {e}");
    }
}

/// Names a task by its description.
pub async fn generate(app: &App, id: &str) {
    let Ok(Some(task)) = app.read(|t| repo::get(t, id)) else { return };
    match ask_title(app, &task, TITLE_FROM_DESCRIPTION, &title_input(&task.description)).await {
        Ok(title) => save(app, id, Some(&task.title), title).await,
        Err(why) => warn!("titles", "task {id}: title generation failed: {why}"),
    }
}

async fn reconsider(app: &App, id: &str) -> Result<Option<String>, String> {
    let read = app.read(|t| {
        let Some(task) = repo::get(t, id)?.filter(|t| t.kind == TaskKind::Task && !t.title_pinned) else { return Ok(None) };
        let queued: Vec<String> = t.list("SELECT text FROM task_queue WHERE task_id = ? AND source = 'user' ORDER BY seq", [id])?;
        Ok(Some((task, user_replies(t, id, Some(MESSAGES))?, (!queued.is_empty()).then(|| queued.join("\n\n")))))
    });
    let Some((task, said, queued)) = read.map_err(|e| e.text())? else { return Ok(None) };
    if task.description.trim().is_empty() && said.replies.is_empty() && !task.steering.iter().any(|s| !s.from_agent) && queued.is_none() {
        return Ok(None);
    }
    let input = refresh_input(&task, said, queued);
    let mut reply = ask_title(app, &task, TITLE_REFRESH, &input).await?;
    if new_title(&reply, &task.title).is_none() && !is_keep(&reply, &task.title) {
        reply = ask_title(app, &task, TITLE_REFRESH, &input).await?;
    }
    Ok(new_title(&reply, &task.title).filter(|t| *t != task.title))
}

/// The last look asked for at each task's title: an earlier one that answers later is dropped.
static LATEST: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// Sees whether a task's title still fits what the user says.
pub fn refresh_later(app: &App, id: &str) {
    let latest = || LATEST.lock().unwrap_or_else(PoisonError::into_inner);
    let (app, id, n) = (app.clone(), id.to_owned(), uuid());
    latest().insert(id.clone(), n.clone());
    tokio::spawn(async move {
        let found = reconsider(&app, &id).await;
        let is_latest = {
            let mut all = latest();
            let is = all.get(&id) == Some(&n);
            if is {
                all.remove(&id);
            }
            is
        };
        match found {
            Ok(Some(title)) if is_latest => save(&app, &id, None, title).await,
            Ok(_) => {}
            Err(why) => warn!("titles", "task {id}: title refresh failed: {why}"),
        }
    });
}

/// A title and description, from a model's two lines; nothing when it names no title.
pub fn stack_reply(reply: &str) -> Option<(String, Option<String>)> {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[*#\s]*(title|description)[*\s]*:[*\s]*(.*)$").expect("a pattern"));
    let labelled = |line: &str, name: &str| LABEL.captures(line).filter(|m| m[1].eq_ignore_ascii_case(name)).map(|m| m[2].to_owned());
    let lines: Vec<&str> = reply.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let at = lines.iter().position(|l| labelled(l, "title").is_some()).unwrap_or(0);
    let first = lines.get(at)?;
    let title = clean(&labelled(first, "title").unwrap_or_else(|| (*first).to_owned()));
    if !(1..=12).contains(&title.split_whitespace().count()) {
        return None;
    }
    let others = |from: usize| lines.iter().enumerate().skip(from).filter(move |(i, _)| *i != at).map(|(_, l)| (*l).to_owned());
    let rest: Vec<String> = match lines.iter().position(|l| labelled(l, "description").is_some()) {
        Some(d) => labelled(lines[d], "description").into_iter().chain(others(d + 1)).collect(),
        None => others(0).collect(),
    };
    let plain = rest.join(" ").replace(['*', '`', '#'], "").split_whitespace().collect::<Vec<_>>().join(" ");
    let description = head(plain.trim_matches(['"', '“', '”']), 400);
    Some((title, some(&description)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_a_title_or_says_to_keep_it() {
        assert_eq!(clean("\n## Title: \"Fix the login.\"\nmore"), "Fix the login");
        assert!(is_keep("KEEP", "x") && is_keep("KEEP.", "x") && !is_keep("KEEPER list", "x"));
        assert!(is_keep("The title \"Fix the login\" still fits", "Fix the login") && !is_keep("The title", "x"));
        assert_eq!(new_title("Add a button", "Fix the login").as_deref(), Some("Add a button"));
        assert_eq!(new_title("one two three four five six seven eight nine ten eleven", "x"), None);
    }

    #[test]
    fn files_and_links_alone_are_not_worth_asking_about() {
        assert!(!worth_asking("https://a.b/c\nAttached files:\n- /tmp/a.png") && !worth_asking("  \n"));
        assert!(worth_asking("Attached files:\n- /tmp/a.png\n\nUse this one") && worth_asking("see https://a.b"));
    }

    #[test]
    fn what_a_refresh_is_asked_with() {
        let task = Task { title: "Fix it".into(), description: "Do".into(), ..Task::default() };
        let said = UserReplies { replies: vec![(None, "first".into()), (Some("done?".into()), "second".into())], since: Some("ok".into()), earlier: 2 };
        let text = refresh_input(&task, said, Some("third".into()));
        assert!(text.starts_with("<title>Fix it</title>\n\n<task>\nDo\n</task>\n\n(2 earlier messages left out)\n\n<message>\nfirst\n</message>\n"));
        assert!(text.ends_with("<message>\n<agent>ok</agent>\nthird\n</message>\n"));
    }

    #[test]
    fn a_stacks_title_and_description() {
        let of = |s: &str| stack_reply(s).map(|(t, d)| (t, d.unwrap_or_default()));
        assert_eq!(of("**Title:** Port it.\n**Description:** All of\nit."), Some(("Port it".into(), "All of it.".into())));
        assert_eq!(of("Port it\nAll of it."), Some(("Port it".into(), "All of it.".into())));
        assert_eq!(of("Title: Port it"), Some(("Port it".into(), String::new())));
        assert!(of("").is_none());
    }
}
