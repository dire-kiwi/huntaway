//! A run's background work (apps/server/src/runs/background.ts and BackgroundWork.ts; HA-405, HA-409, HE-95, HE-106;
//! inventory 01, section 2 "Background work and dev servers"; HE-141, R3.7).
//!
//! - The rules, plain functions over what the run's files say: the lenient readers of the `background*` files (older
//!   formats too), what holds a task, what a task shows ([`work_of`]), Claude Code's list merged with what was known
//!   ([`listed`]), what a run's end stopped ([`lost_at_end`], [`left_at_end`]), and which shells may outlive their turn
//!   ([`may_outlive_turn`], [`detachable`]).
//! - [`BackgroundWork`]: the files kept through the run's folder (so a restarted server reads them again) and the
//!   task's `background_work` column; what it means for the run's input (HA-187, the graces, the banner's Stop, the
//!   HA-409 detach) is [`crate::input::RunInput`]'s. It is the runs area's [`crate::hooks::Background`].

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use huntaway_agents::claude::lines::{AssistantBlock, AssistantLine, TaskLine};
use huntaway_agents::json::flat;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_platform::db::Db;
use huntaway_prompts::texts::common::LostWork;
use huntaway_protocol::contracts::{BackgroundItem, BackgroundItemKind, BackgroundWork as Work};
use huntaway_store::datadir::run::{BackgroundCall, BackgroundEnded, BackgroundTask, RunFile};
use huntaway_store::rows::run as run_rows;
use huntaway_store::rows::task as task_rows;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::Run;
use crate::dir::RunDir;
use crate::hooks::Background;

// ---- reading the files --------------------------------------------------------------------------------------------

fn str_of(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.get(key)
}

/// A task of Claude Code's own, as the files keep it: `command` and `tool` given (null when unknown).
pub fn task(
    id: Option<String>,
    kind: Option<String>,
    description: Option<String>,
    since: Option<String>,
    command: Option<String>,
    tool: Option<String>,
) -> BackgroundTask {
    BackgroundTask {
        id,
        kind,
        description,
        since,
        command: Some(command),
        tool: Some(tool),
    }
}

fn command_of(t: &BackgroundTask) -> Option<&str> {
    t.command.as_ref().and_then(Option::as_deref)
}

fn tool_of(t: &BackgroundTask) -> Option<&str> {
    t.tool.as_ref().and_then(Option::as_deref)
}

/// `parseInt(text, 10)`: the leading whole number, after whitespace and a sign.
fn parse_int(text: &str) -> Option<i64> {
    let t = huntaway_agents::json::js_trim_start(text);
    let (neg, rest) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let n: i64 = digits.parse().ok()?;
    Some(if neg { -n } else { n })
}

/// `background`: a JSON list of tasks, or (older builds) of their ids, or just their count.
pub fn parse_background(text: Option<&str>) -> Vec<BackgroundTask> {
    let Some(text) = text else { return vec![] };
    if let Ok(Value::Array(list)) = huntaway_store::json_text::from_str::<Value>(text) {
        return list
            .iter()
            .map(|t| match t {
                Value::Object(_) => task(
                    str_of(field(t, "id")),
                    str_of(field(t, "type")),
                    str_of(field(t, "description")),
                    str_of(field(t, "since")),
                    str_of(field(t, "command")),
                    str_of(field(t, "tool")),
                ),
                other => BackgroundTask {
                    id: other.as_str().map(str::to_owned),
                    kind: None,
                    description: None,
                    since: None,
                    command: None,
                    tool: None,
                },
            })
            .collect();
    }
    match parse_int(text) {
        Some(n) if n > 0 => (0..n)
            .map(|_| BackgroundTask {
                id: None,
                kind: None,
                description: None,
                since: None,
                command: None,
                tool: None,
            })
            .collect(),
        _ => vec![],
    }
}

/// A JSON list of strings (`background-waited`); anything else is none.
pub fn parse_ids(text: Option<&str>) -> Vec<String> {
    match text.and_then(|t| huntaway_store::json_text::from_str::<Value>(t).ok()) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => vec![],
    }
}

/// `background-killed`: the tasks the board stopped.
pub fn parse_killed(text: Option<&str>) -> Vec<BackgroundTask> {
    match text.and_then(|t| huntaway_store::json_text::from_str::<Value>(t).ok()) {
        Some(Value::Array(a)) => parse_background(text)
            .into_iter()
            .zip(a.iter())
            .filter(|(_, v)| v.is_object())
            .map(|(t, _)| t)
            .collect(),
        _ => vec![],
    }
}

/// `background-ended`; an unreadable one (an older build's empty file) says some ended, none known taken in.
pub fn parse_ended(text: Option<&str>) -> Option<BackgroundEnded> {
    let text = text?;
    let v: Value = huntaway_store::json_text::from_str(text).unwrap_or(Value::Null);
    if let (Some(Value::Array(ended)), Some(Value::Array(taken))) =
        (field(&v, "ended"), field(&v, "taken"))
    {
        return Some(BackgroundEnded {
            ended: ended
                .iter()
                .map(|e| e.as_str().map(str::to_owned))
                .collect(),
            taken: taken
                .iter()
                .filter_map(|t| t.as_str().map(str::to_owned))
                .collect(),
        });
    }
    Some(BackgroundEnded {
        ended: vec![None],
        taken: vec![],
    })
}

/// `background-calls`, in the file's order.
pub fn parse_calls(text: Option<&str>) -> Vec<(String, BackgroundCall)> {
    let Some(Value::Object(m)) =
        text.and_then(|t| huntaway_store::json_text::from_str::<Value>(t).ok())
    else {
        return vec![];
    };
    m.iter()
        .filter_map(|(id, call)| {
            let tool = str_of(field(call, "tool"))?;
            Some((
                id.clone(),
                BackgroundCall {
                    tool,
                    command: str_of(field(call, "command")),
                },
            ))
        })
        .collect()
}

// ---- the rules ---------------------------------------------------------------------------------------------------

/// The tasks in `e` whose outcome Claude Code hasn't given the agent yet.
pub fn not_taken_in(e: &BackgroundEnded) -> Vec<Option<String>> {
    e.ended
        .iter()
        .filter(|id| id.as_ref().is_none_or(|id| !e.taken.contains(id)))
        .cloned()
        .collect()
}

/// Whether a background task keeps its run's task working once the turn that started it has ended: a subagent does,
/// but a shell only if the agent said it waits on it (`background_wait`).
pub fn holds(t: &BackgroundTask, waited: &[String]) -> bool {
    t.kind.as_deref() != Some("local_bash") || t.id.as_ref().is_some_and(|id| waited.contains(id))
}

/// What a background task is, for the board.
pub fn kind_of(t: &BackgroundTask) -> BackgroundItemKind {
    match t.kind.as_deref() {
        Some("local_bash") => BackgroundItemKind::Shell,
        Some("local_agent" | "remote_agent" | "in_process_teammate") => {
            BackgroundItemKind::Subagent
        }
        _ => BackgroundItemKind::Other,
    }
}

fn kind_name(k: BackgroundItemKind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "other".into())
}

/// What the run's state says of it for [`work_of`].
#[derive(Debug, Clone, Copy)]
pub struct WorkFacts {
    pub between_turns: bool,
    pub live: bool,
    pub sent: bool,
}

/// The run's background work as its task shows it; None without any. Idle: its turn has ended, no message sent to it
/// waits to start the next, and nothing left holds it.
pub fn work_of(
    run: &str,
    list: &[BackgroundTask],
    waited: &[String],
    facts: WorkFacts,
) -> Option<Work> {
    if list.is_empty() {
        return None;
    }
    Some(Work {
        run_id: run.into(),
        idle: facts.between_turns
            && facts.live
            && !facts.sent
            && !list.iter().any(|t| holds(t, waited)),
        tasks: list
            .iter()
            .map(|t| BackgroundItem {
                id: t.id.clone(),
                kind: kind_of(t),
                description: t
                    .description
                    .clone()
                    .or_else(|| command_of(t).map(str::to_owned)),
                command: command_of(t).map(str::to_owned),
                since: t.since.clone(),
                waited: t.id.as_ref().is_some_and(|id| waited.contains(id)),
            })
            .collect(),
    })
}

/// Claude Code's list (`tasks` of its `background_tasks_changed`), with what was known of each before: its type and
/// description, when it was first seen (`now` for a new one), and what started it.
pub fn listed(before: &[BackgroundTask], tasks: &[Value], now: &str) -> Vec<BackgroundTask> {
    tasks
        .iter()
        .map(|t| {
            let id = str_of(field(t, "task_id"));
            let old = id
                .as_ref()
                .and_then(|id| before.iter().find(|b| b.id.as_ref() == Some(id)));
            task(
                id.clone(),
                str_of(field(t, "task_type")).or_else(|| old.and_then(|o| o.kind.clone())),
                str_of(field(t, "description")).or_else(|| old.and_then(|o| o.description.clone())),
                Some(
                    old.and_then(|o| o.since.clone())
                        .unwrap_or_else(|| now.into()),
                ),
                old.and_then(|o| command_of(o).map(str::to_owned)),
                old.and_then(|o| tool_of(o).map(str::to_owned)),
            )
        })
        .collect()
}

/// Most lines the lost-work note keeps, each at most this long (in UTF-16 units, as JavaScript counts).
pub const NOTE_ITEMS: usize = 10;
const NOTE_LABEL: usize = 160;

static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("a regex"));

/// A stopped task's line in the note.
pub fn label_of(t: &BackgroundTask) -> String {
    let what = match (command_of(t), t.description.as_deref()) {
        (Some(c), Some(d)) if c != d => format!("{c} ({d})"),
        (Some(c), _) => c.to_owned(),
        (None, Some(d)) => d.to_owned(),
        (None, None) => "(no description)".to_owned(),
    };
    let one = SPACES.replace_all(&what, " ");
    let one = huntaway_agents::json::js_trim(&one);
    if one.encode_utf16().count() > NOTE_LABEL {
        let mut out = String::new();
        let mut n = 0;
        for c in one.chars() {
            if n + c.len_utf16() > NOTE_LABEL - 1 {
                break;
            }
            n += c.len_utf16();
            out.push(c);
        }
        format!("{out}…")
    } else {
        one.to_owned()
    }
}

fn same_id(a: &BackgroundTask, b: &BackgroundTask) -> bool {
    a.id == b.id
}

/// What the end of a run stopped of its background work: what the board stopped, then what was left going, but not
/// what the board left running as it ended the run (`detached`, HA-409) unless it stopped that after all.
pub fn lost_at_end(
    killed: &[BackgroundTask],
    left: &[BackgroundTask],
    detached: &[BackgroundTask],
) -> Vec<BackgroundTask> {
    killed
        .iter()
        .cloned()
        .chain(
            left.iter()
                .filter(|t| t.id.is_none() || !killed.iter().any(|k| same_id(k, t)))
                .cloned(),
        )
        .filter(|t| {
            t.id.is_none()
                || killed.iter().any(|k| same_id(k, t))
                || !detached.iter().any(|d| same_id(d, t))
        })
        .collect()
}

/// What the board left running as it ended the run (`detached`), unless it stopped that after all.
pub fn left_at_end(killed: &[BackgroundTask], detached: &[BackgroundTask]) -> Vec<BackgroundTask> {
    detached
        .iter()
        .filter(|d| !killed.iter().any(|k| same_id(k, d)))
        .cloned()
        .collect()
}

// ---- dev servers left running (HA-409) ----------------------------------------------------------------------------

const SERVER_WORDS: &[&str] = &[
    "dev",
    "serve",
    "server",
    "preview",
    "storybook",
    "runserver",
    "http.server",
];
const PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
/// Tools whose `start` runs a server (HE-95).
const START_TOOLS: &[&str] = &["expo", "next", "react-native"];
/// Commands that only run the one after them (HE-95).
const LAUNCHERS: &[&str] = &["exec", "nohup", "setsid", "env", "command"];
/// Words of a command that ends by itself and that the agent waits on.
const WAITED_WORDS: &[&str] = &[
    "test",
    "tests",
    "build",
    "check",
    "typecheck",
    "lint",
    "install",
    "ci",
    "cargo",
    "make",
    "pytest",
    "jest",
    "vitest",
    "mocha",
    "tsc",
    "e2e",
    "gradle",
    "gradlew",
];
/// Commands that wait on something or end by themselves.
const WAITED_COMMANDS: &[&str] = &["timeout", "until", "while", "for", "sleep", "wait"];
/// Commands that only set up the next one or say something.
const SETUP_COMMANDS: &[&str] = &["cd", "pushd", "export", "source", ".", "echo", "printf"];
/// Programs that run the script after them, whose name says what it is.
const INTERPRETERS: &[&str] = &[
    "node", "tsx", "bun", "deno", "bash", "sh", "zsh", "python", "python3",
];

static REDIRECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\d*(?:&>>?|>>?\|?|<)&?\s*(?:"[^"]*"|'[^']*'|[^\s;&|]+)"#).expect("a regex")
});
static SEGMENTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&&|\|\||[;|&\n()]").expect("a regex"));
static QUOTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^["']+|["']+$"#).expect("a regex"));
static ASSIGNMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*=").expect("a regex"));
static EXTENSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.[a-z0-9]+$").expect("a regex"));
static SERVER_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[-_]server$").expect("a regex"));
static NAME_PARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[-_.]").expect("a regex"));

/// A word's last path part (`target/release/app-server` → `app-server`).
fn base_name(w: &str) -> &str {
    w.rfind('/').map_or(w, |i| &w[i + 1..])
}

/// Whether a script's or program's file name says it is waited on, but not a server's (`scripts/test-server.sh`).
fn waited_name(w: &str) -> bool {
    let name = EXTENSION.replace(base_name(w), "");
    !SERVER_NAME.is_match(&name)
        && NAME_PARTS
            .split(&name)
            .any(|part| WAITED_WORDS.contains(&part) || WAITED_COMMANDS.contains(&part))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandKind {
    Server,
    Waited,
}

/// What a command's words say it is: a server's, one the agent waits to hear the end of, or neither
/// (`background.ts`' `commandKind`, HE-106).
fn command_kind(command: Option<&str>) -> Option<CommandKind> {
    let command = command.filter(|c| !c.is_empty())?;
    let text = REDIRECT.replace_all(command, " ");
    let mut server = false;
    for segment in SEGMENTS.split(&text) {
        let mut words: Vec<String> = huntaway_agents::json::js_trim(segment)
            .split_whitespace()
            .map(|w| QUOTES.replace_all(w, "").into_owned())
            .filter(|w| !w.is_empty())
            .collect();
        while words
            .first()
            .is_some_and(|w| ASSIGNMENT.is_match(w) || LAUNCHERS.contains(&w.as_str()))
        {
            words.remove(0);
        }
        let Some(first) = words.first() else { continue };
        if SETUP_COMMANDS.contains(&first.as_str()) {
            continue;
        }
        if WAITED_COMMANDS.contains(&first.to_lowercase().as_str()) {
            return Some(CommandKind::Waited);
        }
        let script = if INTERPRETERS.contains(&base_name(&first.to_lowercase())) {
            words
                .iter()
                .enumerate()
                .position(|(i, w)| i > 0 && !w.starts_with('-'))
        } else {
            None
        };
        for i in 0..words.len() {
            let raw = words[i].to_lowercase();
            let run = i == 0
                || Some(i) == script
                || (i == 1 && raw.contains('-') && !raw.starts_with('-') && !raw.contains('/'));
            if run && waited_name(&raw) {
                return Some(CommandKind::Waited);
            }
            if raw.contains('/') && i > 0 {
                continue;
            }
            let w = base_name(&raw);
            let head = w.split(':').next().unwrap_or(w);
            if WAITED_WORDS.contains(&head) || WAITED_WORDS.contains(&w) {
                return Some(CommandKind::Waited);
            }
            if SERVER_WORDS.contains(&w)
                || (w.contains(':') && SERVER_WORDS.contains(&head))
                || SERVER_NAME.is_match(w)
            {
                server = true;
            }
            if w == "vite" && words.get(i + 1).map(String::as_str) != Some("build") {
                server = true;
            }
            let prev = if i >= 1 && words[i - 1] == "run" {
                i.checked_sub(2).and_then(|j| words.get(j))
            } else {
                i.checked_sub(1).and_then(|j| words.get(j))
            };
            let before = prev.map(|p| base_name(&p.to_lowercase()).to_owned());
            if w == "start"
                && before
                    .as_deref()
                    .is_some_and(|b| PACKAGE_MANAGERS.contains(&b) || START_TOOLS.contains(&b))
            {
                server = true;
            }
        }
    }
    server.then_some(CommandKind::Server)
}

/// Whether a background shell may be left running as its turn ends (HA-409, HE-106): not one the agent waits to hear
/// the end of, by its command, or (when that says neither) by its Bash call's description.
pub fn may_outlive_turn(command: Option<&str>, description: Option<&str>) -> bool {
    command_kind(command).or_else(|| command_kind(description)) != Some(CommandKind::Waited)
}

/// Whether a run's turn can end with what it has going in the background left running (HA-409): all of it is shells
/// the Bash tool started that [`may_outlive_turn`] lets go and the agent doesn't wait on.
pub fn detachable(list: &[BackgroundTask], waited: &[String]) -> bool {
    !list.is_empty()
        && list.iter().all(|t| {
            t.id.is_some()
                && t.kind.as_deref() == Some("local_bash")
                && tool_of(t) == Some("Bash")
                && may_outlive_turn(command_of(t), t.description.as_deref())
                && !holds(t, waited)
        })
}

/// `tasks` added to `before` (what the board stopped), each id once.
pub fn add_killed(before: &[BackgroundTask], tasks: &[BackgroundTask]) -> Vec<BackgroundTask> {
    before
        .iter()
        .cloned()
        .chain(
            tasks
                .iter()
                .filter(|t| t.id.is_none() || !before.iter().any(|b| same_id(b, t)))
                .cloned(),
        )
        .collect()
}

// ---- the service -------------------------------------------------------------------------------------------------

/// The files of a run's background work and the task's `background_work` column.
pub struct BackgroundWork {
    db: Arc<Db>,
    dir: Arc<RunDir>,
}

impl BackgroundWork {
    pub fn new(db: Arc<Db>, dir: Arc<RunDir>) -> Arc<BackgroundWork> {
        Arc::new(BackgroundWork { db, dir })
    }

    fn read(&self, run: &str, f: RunFile) -> Option<String> {
        self.dir.folder(run).read_file(f)
    }

    fn write(&self, run: &str, f: RunFile, text: Option<&str>) {
        if let Err(e) = self.dir.folder(run).write_file(f, text) {
            tracing::error!(module = "runs", "run={run} writing {}: {e}", f.file());
        }
    }

    fn write_json<T: serde::Serialize>(&self, run: &str, f: RunFile, value: &T, empty: bool) {
        let text = (!empty).then(|| huntaway_store::columns::to_json(value));
        self.write(run, f, text.as_deref());
    }

    /// The task's lost work, as its row keeps it.
    fn lost_of(c: &rusqlite::Connection, task: &str) -> rusqlite::Result<Vec<Value>> {
        let text: Option<Option<String>> = c
            .query_row(
                "SELECT lost_background FROM tasks WHERE id = ?1",
                [task],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        Ok(text
            .flatten()
            .and_then(|t| huntaway_store::json_text::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|v| {
                field(v, "kind").is_some_and(Value::is_string)
                    && field(v, "label").is_some_and(Value::is_string)
            })
            .collect())
    }

    fn set_lost(c: &rusqlite::Connection, task: &str, lost: &[Value]) -> rusqlite::Result<()> {
        let skip = lost.len().saturating_sub(NOTE_ITEMS);
        let text = (!lost.is_empty()).then(|| huntaway_store::columns::to_json(&lost[skip..]));
        c.execute(
            "UPDATE tasks SET lost_background = ?1 WHERE id = ?2",
            rusqlite::params![text, task],
        )?;
        Ok(())
    }

    /// Writes the task's `background_work` with a `task` event, if it changed (by its JSON).
    fn show(&self, task: &str, work: Option<Work>, only_run: Option<&str>) {
        let r = self.db.tx(|tx| -> Result<(), huntaway_board::Fail> {
            let Some(t) = huntaway_board::tasks::repo::get(tx, task)? else {
                return Ok(());
            };
            if let Some(run) = only_run
                && t.background_work.as_ref().map(|w| w.run_id.as_str()) != Some(run)
            {
                return Ok(());
            }
            if serde_json::to_value(&t.background_work).ok() == serde_json::to_value(&work).ok() {
                return Ok(());
            }
            huntaway_board::tasks::repo::write(
                tx,
                task,
                &TaskColumns {
                    background_work: Some(work),
                    ..TaskColumns::default()
                },
                &huntaway_board::now(),
            )?;
            crate::input::publish_in(tx, task)?;
            Ok(())
        });
        if let Err(e) = r {
            tracing::error!(
                module = "runs",
                "task={task} showing its background work: {e:?}"
            );
        }
    }
}

impl Background for BackgroundWork {
    fn tasks(&self, run: &str) -> Vec<BackgroundTask> {
        parse_background(self.read(run, RunFile::Background).as_deref())
    }

    fn set_tasks(&self, run: &str, all: &[BackgroundTask]) {
        let text =
            (!all.is_empty()).then(|| format!("{}\n", huntaway_store::columns::to_json(all)));
        self.write(run, RunFile::Background, text.as_deref());
    }

    fn waited(&self, run: &str) -> Vec<String> {
        parse_ids(self.read(run, RunFile::BackgroundWaited).as_deref())
    }

    fn killed(&self, run: &str) -> Vec<BackgroundTask> {
        parse_killed(self.read(run, RunFile::BackgroundKilled).as_deref())
    }

    fn add_killed(&self, run: &str, more: &[BackgroundTask]) {
        let before = self.killed(run);
        let after = add_killed(&before, more);
        if after.len() != before.len() {
            self.write_json(run, RunFile::BackgroundKilled, &after, false);
        }
    }

    fn keep_killed(&self, run: &str) {
        let all = self.tasks(run);
        self.add_killed(run, &all);
    }

    fn detached(&self, run: &str) -> Vec<BackgroundTask> {
        parse_killed(self.read(run, RunFile::BackgroundDetached).as_deref())
    }

    fn set_detached(&self, run: &str, all: &[BackgroundTask]) {
        self.write_json(run, RunFile::BackgroundDetached, &all, all.is_empty());
    }

    fn ended(&self, run: &str) -> Option<BackgroundEnded> {
        parse_ended(self.read(run, RunFile::BackgroundEnded).as_deref())
    }

    fn set_ended(&self, run: &str, ended: Option<&BackgroundEnded>) {
        self.write_json(run, RunFile::BackgroundEnded, &ended, ended.is_none());
    }

    fn on_assistant(&self, run: &Run, line: &AssistantLine) {
        if flat(&line.parent_tool_use_id).is_some() {
            return;
        }
        let calls: Vec<(String, BackgroundCall)> = line
            .message
            .content
            .iter()
            .filter_map(|b| {
                let AssistantBlock::ToolUse(u) = b else {
                    return None;
                };
                let input = &u.input;
                let background = field(input, "run_in_background") == Some(&Value::Bool(true));
                if !((u.name == "Bash" && background) || u.name == "Monitor") {
                    return None;
                }
                Some((
                    u.id.clone(),
                    BackgroundCall {
                        tool: u.name.clone(),
                        command: str_of(field(input, "command")),
                    },
                ))
            })
            .collect();
        if calls.is_empty() {
            return;
        }
        // `{ ...kept, ...new }`: a new call's id keeps the place it had.
        let mut kept: Map<String, Value> = Map::new();
        for (id, c) in parse_calls(self.read(&run.id, RunFile::BackgroundCalls).as_deref())
            .into_iter()
            .chain(calls)
        {
            kept.insert(id, json!({"tool": c.tool, "command": c.command}));
        }
        // The latest few: a call's task starts as it's made.
        let skip = kept.len().saturating_sub(20);
        let latest: Map<String, Value> = kept.into_iter().skip(skip).collect();
        self.write(
            &run.id,
            RunFile::BackgroundCalls,
            Some(&huntaway_store::columns::to_json(&latest)),
        );
    }

    fn started(&self, run: &Run, line: &TaskLine) {
        let (Some(task_id), Some(tool_use_id)) = (flat(&line.task_id), flat(&line.tool_use_id))
        else {
            return;
        };
        if line.subtype != "task_started"
            || flat(&line.task_type).map(String::as_str) != Some("local_bash")
        {
            return;
        }
        let calls = parse_calls(self.read(&run.id, RunFile::BackgroundCalls).as_deref());
        let Some((_, call)) = calls.iter().find(|(id, _)| id == tool_use_id) else {
            return;
        };
        let all = self.tasks(&run.id);
        if !all.iter().any(|t| t.id.as_deref() == Some(task_id)) {
            return;
        }
        let after: Vec<BackgroundTask> = all
            .into_iter()
            .map(|t| {
                if t.id.as_deref() == Some(task_id) {
                    task(
                        t.id,
                        t.kind,
                        t.description,
                        t.since,
                        call.command.clone(),
                        Some(call.tool.clone()),
                    )
                } else {
                    t
                }
            })
            .collect();
        self.set_tasks(&run.id, &after);
        self.sync(&run.id);
    }

    fn sync(&self, id: &str) {
        let Ok(Some(run)) = self.db.read(|c| run_rows::get(c, id)) else {
            return;
        };
        let latest = self
            .db
            .read(|c| run_rows::latest(c, &run.task_id, None))
            .ok()
            .flatten();
        if latest.as_ref().map(|l| l.id.as_str()) != Some(id) {
            return;
        }
        let sent = self
            .db
            .read(|c| task_rows::steers_of(c, &run.task_id, Some(id)))
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        let work = if run.is_live() {
            work_of(
                id,
                &self.tasks(id),
                &self.waited(id),
                WorkFacts {
                    between_turns: run.between_turns,
                    live: true,
                    sent,
                },
            )
        } else {
            None
        };
        self.show(&run.task_id, work, None);
    }

    fn run_ended(&self, run: &Run) {
        let stopped = self.killed(&run.id);
        let kept = self.detached(&run.id);
        let lost = lost_at_end(&stopped, &self.tasks(&run.id), &kept);
        let left = left_at_end(&stopped, &kept);
        let compact = run.kind == crate::RunKind::Compact;
        let r = self.db.tx(|tx| -> Result<(), huntaway_board::Fail> {
            if huntaway_board::tasks::repo::get(tx, &run.task_id)?.is_none() {
                return Ok(());
            }
            if lost.len() + left.len() > 0 && !compact {
                let mut all = BackgroundWork::lost_of(tx, &run.task_id)?;
                all.extend(lost.iter().map(|t| json!({"kind": kind_name(kind_of(t)), "label": label_of(t)})));
                all.extend(
                    left.iter()
                        .map(|t| json!({"kind": kind_name(kind_of(t)), "label": label_of(t), "running": true})),
                );
                BackgroundWork::set_lost(tx, &run.task_id, &all)?;
            }
            Ok(())
        });
        if let Err(e) = r {
            tracing::error!(
                module = "runs",
                "run={} noting what its end stopped: {e:?}",
                run.id
            );
        }
        self.show(&run.task_id, None, Some(&run.id));
    }

    fn take_lost(&self, task: &str) -> Vec<LostWork> {
        let taken = self.db.tx(|tx| -> rusqlite::Result<Vec<Value>> {
            let lost = BackgroundWork::lost_of(tx, task)?;
            if !lost.is_empty() {
                BackgroundWork::set_lost(tx, task, &[])?;
            }
            Ok(lost)
        });
        match taken {
            Ok(lost) => lost
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect(),
            Err(e) => {
                tracing::error!(
                    module = "runs",
                    "task={task} taking what its last run stopped: {e}"
                );
                vec![]
            }
        }
    }
}

/// The ids in `list`, as a set.
pub fn ids_of(list: &[BackgroundTask]) -> HashSet<Option<String>> {
    list.iter().map(|t| t.id.clone()).collect()
}
