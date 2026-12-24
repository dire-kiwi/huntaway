//! What an agent left running while its turn is over: shells, subagents and monitors. A run's folder keeps which there are,
//! which of them a turn waits for, and which are to be left alone when the run ends.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::dir::Dir;
use super::run::{self, Kind, Run};
use crate::app::App;
use crate::contract::types::{BackgroundItem, BackgroundItemKind, BackgroundWork, Task};
use crate::error::Res;
use crate::platform::json;
use crate::platform::time;
use crate::tasks::repo::{self, Edit, Lost, put};
use crate::threads::store::text;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub description: Option<String>,
    pub since: Option<String>,
    pub command: Option<String>,
    /// The tool it was started with.
    pub tool: Option<String>,
}

/// Background tasks that ended while a turn went on, and those of them the agent has been told of.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ended {
    pub ended: Vec<Option<String>>,
    pub taken: Vec<String>,
}
impl Ended {
    pub fn all_taken(&self) -> bool {
        self.ended.iter().all(|id| id.as_ref().is_some_and(|id| self.taken.contains(id)))
    }
}

fn string(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}
fn job(value: &Value) -> Job {
    if !value.is_object() {
        return Job { id: value.as_str().map(str::to_owned), ..Job::default() };
    }
    let of = |key| string(value, key);
    Job { id: of("id"), kind: of("type"), description: of("description"), since: of("since"), command: of("command"), tool: of("tool") }
}

/// What a run's folder keeps of its agent's background work.
impl Dir {
    pub fn jobs(&self) -> Vec<Job> {
        let Some(text) = self.read("background") else { return vec![] };
        match json::from_str(&text) {
            Ok(Value::Array(list)) => list.iter().map(job).collect(),
            // Only how many there are, as an older server wrote it.
            _ => vec![Job::default(); text.trim().parse().unwrap_or(0)],
        }
    }
    pub fn set_jobs(&self, jobs: &[Job]) {
        self.keep("background", (!jobs.is_empty()).then(|| format!("{}\n", json!(jobs))));
    }
    fn some_jobs(&self, file: &str) -> Vec<Job> {
        self.read_json::<Vec<Value>>(file).unwrap_or_default().iter().filter(|v| v.is_object()).map(job).collect()
    }
    /// Those a command of the agent's waits for.
    pub fn waited(&self) -> Vec<String> {
        self.read_json::<Vec<Value>>("background-waited").unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
    }
    pub fn set_waited(&self, ids: &[String]) {
        self.keep("background-waited", (!ids.is_empty()).then(|| json!(ids).to_string()));
    }
    pub fn killed(&self) -> Vec<Job> {
        self.some_jobs("background-killed")
    }
    pub fn add_killed(&self, more: &[Job]) {
        let mut all = self.killed();
        let before = all.len();
        for job in more {
            if job.id.is_none() || !all[..before].iter().any(|k| k.id == job.id) {
                all.push(job.clone());
            }
        }
        if all.len() > before {
            self.keep("background-killed", Some(json!(all).to_string()));
        }
    }
    /// Notes what is lost when the agent is made to end now.
    pub fn keep_killed(&self) {
        self.add_killed(&self.jobs());
    }
    pub fn detached(&self) -> Vec<Job> {
        self.some_jobs("background-detached")
    }
    pub fn set_detached(&self, jobs: &[Job]) {
        self.keep("background-detached", (!jobs.is_empty()).then(|| json!(jobs).to_string()));
    }
    pub fn ended(&self) -> Option<Ended> {
        self.read("background-ended").map(|text| json::from_str(&text).unwrap_or(Ended { ended: vec![None], taken: vec![] }))
    }
    pub fn set_ended(&self, ended: Option<&Ended>) {
        self.keep("background-ended", ended.map(|e| json!(e).to_string()));
    }
    fn keep(&self, file: &str, text: Option<String>) {
        if let Err(e) = self.replace(file, text.as_deref()) {
            crate::error!("runs", "{e}");
        }
    }
}

/// Whether the task isn't done while this goes on.
pub fn holds(job: &Job, waited: &[String]) -> bool {
    job.kind.as_deref() != Some("local_bash") || job.id.as_ref().is_some_and(|id| waited.contains(id))
}
pub fn kind_of(job: &Job) -> BackgroundItemKind {
    match job.kind.as_deref() {
        Some("local_bash") => BackgroundItemKind::Shell,
        Some("local_agent" | "remote_agent" | "in_process_teammate") => BackgroundItemKind::Subagent,
        _ => BackgroundItemKind::Other,
    }
}

/// The work as the task shows it; `resting` when the run is between turns with nothing sent to it.
fn work_of(run: &str, jobs: &[Job], waited: &[String], resting: bool) -> Option<BackgroundWork> {
    let item = |job: &Job| BackgroundItem {
        id: job.id.clone(),
        kind: kind_of(job),
        description: job.description.clone().or_else(|| job.command.clone()),
        command: job.command.clone(),
        since: job.since.clone().filter(|at| time::parse(at).is_some()),
        waited: job.id.as_ref().is_some_and(|id| waited.contains(id)),
    };
    let idle = resting && !jobs.iter().any(|j| holds(j, waited));
    (!jobs.is_empty()).then(|| BackgroundWork { run_id: run.to_owned(), idle, tasks: jobs.iter().map(item).collect() })
}

/// The agent's list of what runs, with what was known of it.
pub fn listed(before: &[Job], given: &[Value], now: &str) -> Vec<Job> {
    given
        .iter()
        .map(|t| {
            let id = string(t, "task_id");
            let old = before.iter().find(|b| id.is_some() && b.id == id).cloned().unwrap_or_default();
            Job {
                id,
                kind: string(t, "task_type").or(old.kind),
                description: string(t, "description").or(old.description),
                since: old.since.or_else(|| Some(now.to_owned())),
                command: old.command,
                tool: old.tool,
            }
        })
        .collect()
}

pub fn label_of(job: &Job) -> String {
    let what = match (&job.command, &job.description) {
        (Some(c), Some(d)) if c != d => format!("{c} ({d})"),
        (Some(one), _) | (None, Some(one)) => one.clone(),
        (None, None) => "(no description)".to_owned(),
    };
    crate::platform::text::clip(&what.split_whitespace().collect::<Vec<_>>().join(" "), 160)
}

/// What a run's end stopped, and what it left running.
pub fn at_end(killed: &[Job], left: &[Job], detached: &[Job]) -> (Vec<Job>, Vec<Job>) {
    let among = |all: &[Job], job: &Job| all.iter().any(|x| x.id == job.id);
    let rest = left.iter().filter(|j| j.id.is_none() || !(among(killed, j) || among(detached, j)));
    let lost = killed.iter().chain(rest).cloned().collect();
    (lost, detached.iter().filter(|d| !among(killed, d)).cloned().collect())
}

const SERVER_WORDS: &[&str] = &["dev", "serve", "server", "preview", "storybook", "runserver", "http.server"];
const PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
const START_TOOLS: &[&str] = &["expo", "next", "react-native"];
const LAUNCHERS: &[&str] = &["exec", "nohup", "setsid", "env", "command"];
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
const WAITED_COMMANDS: &[&str] = &["timeout", "until", "while", "for", "sleep", "wait"];
const SETUP_COMMANDS: &[&str] = &["cd", "pushd", "export", "source", ".", "echo", "printf"];
const INTERPRETERS: &[&str] = &["node", "tsx", "bun", "deno", "bash", "sh", "zsh", "python", "python3"];

macro_rules! pattern {
    ($name:ident = $text:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).expect("a pattern"));
    };
}
pattern!(REDIRECTS = r#"\d*(?:&>>?|>>?\|?|<)&?\s*(?:"[^"]*"|'[^']*'|[^\s;&|]+)"#);
pattern!(SETS = r"^[A-Za-z_]\w*=");
pattern!(ENDING = r"\.[a-z0-9]+$");

fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}
fn names_server(word: &str) -> bool {
    word.ends_with("-server") || word.ends_with("_server")
}
fn waited_name(word: &str) -> bool {
    let name = ENDING.replace(base(word), "");
    !names_server(&name) && name.split(['-', '_', '.']).any(|p| WAITED_WORDS.contains(&p) || WAITED_COMMANDS.contains(&p))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Server,
    Waited,
}
/// Whether a command starts a server, or is one whose end is waited for.
fn command_kind(command: Option<&str>) -> Option<Command> {
    let text = REDIRECTS.replace_all(command?, " ");
    let mut server = false;
    for segment in text.split([';', '|', '&', '\n', '(', ')']) {
        let words: Vec<&str> = segment.split_whitespace().map(|w| w.trim_matches(['"', '\''])).filter(|w| !w.is_empty()).collect();
        let set_up = words.iter().take_while(|w| SETS.is_match(w) || LAUNCHERS.contains(w)).count();
        let words = &words[set_up..];
        let Some(first) = words.first().filter(|w| !SETUP_COMMANDS.contains(w)) else { continue };
        if WAITED_COMMANDS.contains(&first.to_lowercase().as_str()) {
            return Some(Command::Waited);
        }
        let interpreted = INTERPRETERS.contains(&base(&first.to_lowercase()));
        let script = if interpreted { words.iter().skip(1).position(|w| !w.starts_with('-')).map(|at| at + 1) } else { None };
        for (i, word) in words.iter().enumerate() {
            let raw = word.to_lowercase();
            let names = i == 0 || Some(i) == script || (i == 1 && raw.contains('-') && !raw.starts_with('-') && !raw.contains('/'));
            if names && waited_name(&raw) {
                return Some(Command::Waited);
            }
            if raw.contains('/') && i > 0 {
                continue;
            }
            let w = base(&raw);
            let head = w.split(':').next().unwrap_or(w);
            if WAITED_WORDS.contains(&head) || WAITED_WORDS.contains(&w) {
                return Some(Command::Waited);
            }
            let word_at = |at: usize| words.get(at).copied();
            server |= SERVER_WORDS.contains(&w) || (w.contains(':') && SERVER_WORDS.contains(&head)) || names_server(w);
            server |= w == "vite" && word_at(i + 1) != Some("build");
            let before = i.checked_sub(1).and_then(word_at).and_then(|p| if p == "run" { i.checked_sub(2).and_then(word_at) } else { Some(p) });
            let before = before.map(|p| base(&p.to_lowercase()).to_owned());
            server |= w == "start" && before.is_some_and(|b| PACKAGE_MANAGERS.contains(&b.as_str()) || START_TOOLS.contains(&b.as_str()));
        }
    }
    server.then_some(Command::Server)
}

/// Whether what a turn leaves behind are only servers, which may go on without their agent.
pub fn detachable(jobs: &[Job], waited: &[String]) -> bool {
    !jobs.is_empty()
        && jobs.iter().all(|j| {
            let shell = j.id.is_some() && j.kind.as_deref() == Some("local_bash") && j.tool.as_deref() == Some("Bash");
            shell && command_kind(j.command.as_deref()).or_else(|| command_kind(j.description.as_deref())) != Some(Command::Waited) && !holds(j, waited)
        })
}

/// Tells the task what its latest run left going.
pub fn sync(app: &App, run_id: &str) -> Res<()> {
    let dir = app.run_dir(run_id);
    let (jobs, waited) = (dir.jobs(), dir.waited());
    app.tx(|t| {
        let Some(run) = run::get(t, run_id)? else { return Ok(()) };
        let Some(before) = repo::get(t, &run.task_id)?.filter(|_| !run::later_than(t, &run).unwrap_or(true)) else { return Ok(()) };
        let resting = run.between_turns && repo::steers(t, &run.task_id, Some(run_id))?.is_empty();
        tell(t, &before, if run.is_live() { work_of(run_id, &jobs, &waited, resting) } else { None })
    })
}
fn tell(t: &crate::platform::db::Tx<'_>, task: &Task, work: Option<BackgroundWork>) -> Res<()> {
    if task.background_work == work {
        return Ok(());
    }
    let mut edit = Edit::of(task);
    put!(edit.background_work = work);
    repo::commit(t, &task.id, &edit, &time::now()).map(drop)
}

/// Remembers which calls start something in the background, for what the agent says of it later.
pub fn on_assistant(dir: &Dir, line: &Value) {
    if !line["parent_tool_use_id"].is_null() {
        return;
    }
    let blocks = line["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use");
    let starts = blocks.filter(|b| b["name"] == "Monitor" || (b["name"] == "Bash" && b["input"]["run_in_background"] == true));
    let calls: Vec<(String, Value)> =
        starts.filter_map(|b| Some((string(b, "id")?, json!({"tool": b["name"], "command": b["input"]["command"].as_str()})))).collect();
    if calls.is_empty() {
        return;
    }
    let mut kept: Map<String, Value> = dir.read_json("background-calls").unwrap_or_default();
    kept.extend(calls);
    dir.keep("background-calls", Some(json!(kept).to_string()));
}
/// Notes the command of a shell that started.
pub fn started(app: &App, run: &Run, line: &Value) -> Res<()> {
    let (Some(id), Some(call)) = (string(line, "task_id"), line["tool_use_id"].as_str()) else { return Ok(()) };
    if line["task_type"] != "local_bash" {
        return Ok(());
    }
    let dir = app.run_dir(&run.id);
    let calls: Map<String, Value> = dir.read_json("background-calls").unwrap_or_default();
    let mut jobs = dir.jobs();
    let (Some(call), Some(job)) = (calls.get(call).filter(|c| c["tool"].is_string()), jobs.iter_mut().find(|j| j.id.as_ref() == Some(&id))) else {
        return Ok(());
    };
    (job.command, job.tool) = (string(call, "command"), Some(text(call, "tool").to_owned()));
    dir.set_jobs(&jobs);
    sync(app, &run.id)
}

/// Notes what a run's end stopped, for the agent to be told when the task goes on.
pub fn run_ended(app: &App, run: &Run) -> Res<()> {
    let dir = app.run_dir(&run.id);
    let (lost, left) = at_end(&dir.killed(), &dir.jobs(), &dir.detached());
    let told = |job: &Job, running| Lost { kind: kind_of(job).as_str().to_owned(), label: label_of(job), running };
    app.tx(|t| {
        let Some(task) = repo::get(t, &run.task_id)? else { return Ok(()) };
        if !(lost.is_empty() && left.is_empty()) && run.kind != Kind::Compact {
            let mut all = repo::lost_background(t, &task.id)?;
            all.extend(lost.iter().map(|j| told(j, None)).chain(left.iter().map(|j| told(j, Some(true)))));
            repo::set_lost_background(t, &task.id, &all)?;
        }
        if task.background_work.as_ref().is_some_and(|w| w.run_id == run.id) { tell(t, &task, None) } else { Ok(()) }
    })
}
pub fn take_lost(app: &App, task: &str) -> Res<Vec<Lost>> {
    app.tx(|t| {
        let lost = repo::lost_background(t, task)?;
        if !lost.is_empty() {
            repo::set_lost_background(t, task, &[])?;
        }
        Ok(lost)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(id: &str, command: &str) -> Job {
        Job { id: Some(id.into()), kind: Some("local_bash".into()), command: Some(command.into()), tool: Some("Bash".into()), ..Job::default() }
    }

    #[test]
    fn servers_may_outlive_their_agent() {
        let may = |command: &str| detachable(&[shell("a", command)], &[]);
        for command in [
            "pnpm dev",
            "npm run start",
            "cd web && PORT=3000 vite --port 3000 > /tmp/dev.log 2>&1",
            "python3 -m http.server 8000",
            "nohup ./target/debug/test-server",
            "scripts/test-server.sh",
            "npx expo start",
            "tail -f log",
        ] {
            assert!(may(command), "{command}");
        }
        for command in ["pnpm test", "cargo build", "sleep 5; pnpm dev", "vite build", "node scripts/check.mjs", "timeout 60 pnpm dev", "npm run test:e2e"] {
            assert!(!may(command), "{command}");
        }
        assert!(!detachable(&[shell("a", "pnpm dev")], &["a".into()]));
        assert!(!detachable(&[Job { tool: Some("Monitor".into()), ..shell("a", "pnpm dev") }], &[]));
        assert!(!detachable(&[], &[]));
    }

    #[test]
    fn what_a_run_leaves() {
        let [a, b, c] = ["a", "b", "c"].map(|id| shell(id, id));
        let (lost, left) = at_end(std::slice::from_ref(&a), &[a.clone(), b.clone(), c.clone()], &[a.clone(), c.clone()]);
        assert_eq!((lost, left), (vec![a, b], vec![c]));
        let described = Job { description: Some("the  app\nserver".into()), ..shell("a", "pnpm dev") };
        assert_eq!(label_of(&described), "pnpm dev (the app server)");
    }

    #[test]
    fn the_agents_list_keeps_what_was_known() {
        let before = [Job { since: Some("then".into()), ..shell("a", "pnpm dev") }];
        let now = listed(&before, &[json!({"task_id": "a", "description": "Serve"}), json!({"task_id": "b", "task_type": "local_agent"})], "now");
        assert_eq!((now[0].command.as_deref(), now[0].since.as_deref(), now[0].description.as_deref()), (Some("pnpm dev"), Some("then"), Some("Serve")));
        assert_eq!((kind_of(&now[1]), now[1].since.as_deref()), (BackgroundItemKind::Subagent, Some("now")));
        let work = work_of("r", &now[..1], &[], true).unwrap();
        assert!(work.idle && work.tasks[0].since.is_none());
        assert!(!work_of("r", &now, &[], true).unwrap().idle);
    }
}
