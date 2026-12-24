//! A run's folder (docs/plan/07-runs.md): what its agent is started with, what it writes, and how it ended. `ia-shim`
//! writes some of it, so its files' names and shapes are as `rust/shim` has them.

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::OnceLock;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::app::Inner;
use crate::error::{Res, defect};
use crate::platform::changes::RunExit;
use crate::platform::text::some;

/// What this server writes, and the oldest it can follow.
pub const FORMAT: i64 = 6;
const OLDEST: i64 = 5;
const CHUNK: usize = 1 << 20;
const ERROR_TAIL: u64 = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Supported,
    Newer,
    Older,
}
pub fn support(header: Option<&Value>) -> Support {
    let format = header.and_then(|h| h["format"].as_i64()).filter(|f| *f >= 0).unwrap_or(1);
    if format > FORMAT {
        Support::Newer
    } else if format < OLDEST {
        Support::Older
    } else {
        Support::Supported
    }
}

/// This start of the computer: an agent of an earlier one isn't there any more, whatever has its number now.
pub fn boot() -> Option<&'static str> {
    static BOOT: OnceLock<Option<String>> = OnceLock::new();
    BOOT.get_or_init(|| {
        let linux = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok();
        let mac = || std::process::Command::new("sysctl").args(["-n", "kern.bootsessionuuid"]).output().ok();
        linux.or_else(|| mac().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())).and_then(|t| some(&t))
    })
    .as_deref()
}

/// What an agent's process is started with.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, Option<String>)>,
    pub cwd: String,
    pub config_dir: Option<String>,
    pub prompt: String,
    /// Whether it is written to while it runs.
    pub input: bool,
    /// What the agent says its prompt back with, which it has taken in then.
    pub prompt_id: Option<String>,
    pub mcp_run: Option<McpRun>,
    pub mcp_servers: Option<Value>,
    pub system_prompt: Option<String>,
    pub codex: Option<Value>,
    pub acp: Option<Value>,
}

/// What the board's MCP servers need to know of the run that calls them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpRun {
    pub cwd: String,
    pub github_account: Option<String>,
    pub review: bool,
    pub in_process: bool,
    pub desktop: bool,
    pub spaces: bool,
    pub browser: bool,
    pub learning: bool,
    pub assistant: bool,
    pub settings: bool,
}

/// Whole lines of an agent's output, each with where it ends.
#[derive(Debug, Default, PartialEq)]
pub struct Chunk {
    pub lines: Vec<(String, u64)>,
    pub end: u64,
    pub exit: Option<RunExit>,
    /// Whether that is all there will be.
    pub drained: bool,
}

#[derive(Clone, Debug)]
pub struct Dir {
    pub run: String,
    pub path: PathBuf,
}

impl Inner {
    pub fn run_dir(&self, run: &str) -> Dir {
        Dir { run: run.to_owned(), path: self.dir.run(run) }
    }
    /// The runs that have a folder.
    pub fn run_dirs(&self) -> Vec<String> {
        fs::read_dir(self.dir.runs()).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    }
}

/// With its keys in order, so that the same servers are the same file.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Array(list) => list.iter().map(sorted).collect(),
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            keys.into_iter().map(|k| (k.clone(), sorted(&map[k]))).collect::<Map<_, _>>().into()
        }
        other => other.clone(),
    }
}

impl Dir {
    pub fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
    pub fn text(&self, name: &str) -> String {
        self.file(name).to_string_lossy().into_owned()
    }
    pub fn has(&self, name: &str) -> bool {
        self.file(name).exists()
    }
    pub fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.file(name)).ok()
    }
    pub fn read_json<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_str(&self.read(name)?).ok()
    }
    fn failed(&self, name: &str) -> impl Fn(std::io::Error) -> crate::error::Error {
        move |e| defect(format!("run {}: {name}: {e}", self.run))
    }
    pub fn write(&self, name: &str, text: &str) -> Res<()> {
        fs::write(self.file(name), text).map_err(self.failed(name))
    }
    fn write_pretty(&self, name: &str, value: &Value) -> Res<()> {
        self.write(name, &serde_json::to_string_pretty(value)?)
    }
    /// Writes a file at once, for whoever else reads it; none takes it away.
    pub fn replace(&self, name: &str, text: Option<&str>) -> Res<()> {
        let Some(text) = text else { return self.remove_file(name) };
        let next = format!(".{name}.tmp");
        self.write(&next, text)?;
        fs::rename(self.file(&next), self.file(name)).map_err(self.failed(name))
    }
    pub fn remove_file(&self, name: &str) -> Res<()> {
        match fs::remove_file(self.file(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(self.failed(name)(e)),
            _ => Ok(()),
        }
    }
    pub fn mark(&self, name: &str, on: bool) {
        if let Err(e) = if on { self.write(name, "") } else { self.remove_file(name) } {
            crate::warn!("runs", "{e}");
        }
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }
    pub fn remove(&self) -> Res<()> {
        match fs::remove_dir_all(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(self.failed(".")(e)),
            _ => Ok(()),
        }
    }
    pub fn make(&self) -> Res<()> {
        crate::platform::data_dir::private_dir(&self.path).map_err(self.failed("."))
    }

    pub fn header(&self) -> Option<Value> {
        self.read_json("run.json")
    }
    pub fn rebooted(&self) -> bool {
        let then = self.header().and_then(|h| h["boot"].as_str().map(str::to_owned));
        matches!((then, boot()), (Some(then), Some(now)) if then != now)
    }

    pub fn prepare(&self, version: &str, spec: &Spec) -> Res<()> {
        self.make()?;
        self.write("run.json", &json!({"boot": boot(), "format": FORMAT, "version": version}).to_string())?;
        self.write("prompt", &spec.prompt)?;
        if spec.input {
            self.write("input.jsonl", "")?;
        }
        if let Some(id) = &spec.prompt_id {
            self.write("awaited", id)?;
        }
        if let Some(run) = &spec.mcp_run {
            self.write("mcp-run.json", &serde_json::to_string(run)?)?;
        }
        if let Some(servers) = &spec.mcp_servers {
            self.write_mcp(servers)?;
        }
        if let Some(text) = &spec.system_prompt {
            self.write("system-prompt.md", text)?;
        }
        if let Some(codex) = &spec.codex {
            self.write_pretty("codex.json", codex)?;
        }
        if let Some(acp) = &spec.acp {
            self.write_pretty("acp.json", acp)?;
        }
        self.write_pretty("spec.json", &json!({"args": spec.args, "config_dir": spec.config_dir, "cwd": spec.cwd}))
    }
    pub fn write_mcp(&self, servers: &Value) -> Res<()> {
        self.write_pretty("mcp.json", &sorted(&json!({"mcpServers": servers})))
    }

    /// Whether its agent was started, as far as the folder says.
    pub fn started(&self) -> bool {
        self.has("out.jsonl") || self.has("exit")
    }
    pub fn accepts_input(&self) -> bool {
        self.has("input.jsonl") && !self.has("input.closed") && !self.has("exit")
    }
    /// Gives the agent a line, unless it no longer takes any.
    pub fn append_input(&self, line: &str) -> bool {
        if !self.accepts_input() {
            return false;
        }
        let write = || fs::OpenOptions::new().append(true).open(self.file("input.jsonl"))?.write_all(format!("{}\n", line.trim_end()).as_bytes());
        match write() {
            Ok(()) => true,
            Err(e) => {
                crate::warn!("runs", "run={} writing to the agent: {e}", self.run);
                false
            }
        }
    }
    pub fn close_input(&self) {
        if self.has("input.jsonl") && !self.has("input.closed") {
            self.mark("input.closed", true);
        }
    }

    pub fn exit(&self) -> Option<RunExit> {
        if !self.has("exit") {
            return None;
        }
        let exit: Value = self.read_json("exit").unwrap_or_default();
        let number = |name: &str| exit[name].as_i64().and_then(|n| i32::try_from(n).ok());
        Some(RunExit { code: number("code"), signal: number("signal"), error: exit["error"].as_str().map(str::to_owned) })
    }
    pub fn write_exit(&self, exit: &RunExit) -> Res<()> {
        let mut out = json!({"code": exit.code, "signal": exit.signal});
        if let Some(why) = &exit.error {
            out["error"] = json!(why);
        }
        self.write("exit", &out.to_string())
    }

    fn bytes(&self, name: &str, from: u64, most: usize) -> (Vec<u8>, u64) {
        let read = || -> std::io::Result<_> {
            let mut file = fs::File::open(self.file(name))?;
            let size = file.metadata()?.len();
            file.seek(SeekFrom::Start(from))?;
            let mut bytes = Vec::new();
            file.take(most as u64).read_to_end(&mut bytes)?;
            Ok((bytes, size))
        };
        read().unwrap_or_default()
    }
    /// Its output from `offset` on: whole lines, and what is left without an end once the agent is gone.
    pub fn output(&self, offset: u64) -> Chunk {
        let exit = self.exit();
        let mut want = CHUNK;
        loop {
            let (bytes, size) = self.bytes("out.jsonl", offset, want);
            let newline = bytes.iter().rposition(|b| *b == b'\n');
            if newline.is_none() && bytes.len() == want {
                want *= 2;
                continue;
            }
            let take = newline.map_or(if exit.is_some() { bytes.len() } else { 0 }, |at| at + 1);
            let mut end = offset;
            let lines = bytes[..take]
                .split_inclusive(|b| *b == b'\n')
                .map(|line| {
                    end += line.len() as u64;
                    let text = String::from_utf8_lossy(line);
                    (text.trim_end_matches('\n').trim_end_matches('\r').to_owned(), end)
                })
                .collect();
            return Chunk { lines, end, drained: exit.is_some() && end >= size, exit };
        }
    }
    pub fn error_tail(&self) -> String {
        let size = fs::metadata(self.file("err.log")).map_or(0, |m| m.len());
        String::from_utf8_lossy(&self.bytes("err.log", size.saturating_sub(ERROR_TAIL), 4000).0).into_owned()
    }

    /// The supervisor's process, and the agent's.
    pub fn shim_pid(&self) -> Option<u32> {
        self.pid("shim.pid")
    }
    pub fn agent_pid(&self) -> Option<u32> {
        self.pid("pid")
    }
    fn pid(&self, name: &str) -> Option<u32> {
        self.read(name)?.trim().parse().ok().filter(|pid| *pid > 1)
    }

    pub fn awaited(&self) -> Option<String> {
        some(&self.read("awaited")?)
    }
    pub fn mcp_run(&self) -> Option<McpRun> {
        self.read_json("mcp-run.json")
    }
    /// What its agent's program was started with.
    pub fn args(&self) -> Option<Vec<String>> {
        serde_json::from_value(self.read_json::<Value>("spec.json")?["args"].take()).ok()
    }
    pub fn is_codex(&self) -> bool {
        self.has("codex.json")
    }
    pub fn is_acp(&self) -> bool {
        self.has("acp.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(Dir);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = self.0.remove();
        }
    }
    impl std::ops::Deref for Temp {
        type Target = Dir;
        fn deref(&self) -> &Dir {
            &self.0
        }
    }
    fn dir() -> Temp {
        let run = crate::platform::text::uuid();
        let dir = Dir { path: std::env::temp_dir().join(format!("huntaway-run-{run}")), run };
        dir.make().unwrap();
        Temp(dir)
    }

    #[test]
    fn output_is_read_by_whole_lines() {
        let d = dir();
        assert_eq!(d.output(0), Chunk::default());
        d.write("out.jsonl", "one\r\ntwo\nhalf").unwrap();
        let first = d.output(0);
        assert_eq!((first.lines.clone(), first.end), (vec![("one".to_owned(), 5), ("two".to_owned(), 9)], 9));
        assert_eq!(d.output(9).lines, []);
        d.write_exit(&RunExit { code: Some(0), ..RunExit::default() }).unwrap();
        let last = d.output(9);
        assert_eq!((last.lines, last.end, last.drained), (vec![("half".to_owned(), 13)], 13, true));
        let long = format!("{}\nend\n", "x".repeat(CHUNK + 10));
        d.write("out.jsonl", &long).unwrap();
        assert_eq!(d.output(0).lines.len(), 2);
    }

    #[test]
    fn an_exit_that_cannot_be_read_is_an_exit() {
        let d = dir();
        assert_eq!(d.exit(), None);
        d.write("exit", "nonsense").unwrap();
        assert_eq!(d.exit(), Some(RunExit::default()));
        d.write("exit", r#"{"code":null,"signal":9,"error":"no"}"#).unwrap();
        assert_eq!(d.exit(), Some(RunExit { code: None, signal: Some(9), error: Some("no".into()) }));
    }

    #[test]
    fn input_is_taken_until_it_is_closed() {
        let d = dir();
        assert!(!d.append_input("x"));
        d.prepare("1", &Spec { input: true, prompt: "go".into(), prompt_id: Some("p1".into()), ..Spec::default() }).unwrap();
        assert_eq!(d.awaited().as_deref(), Some("p1"));
        assert!(d.append_input("{}\n"));
        assert_eq!(d.read("input.jsonl").as_deref(), Some("{}\n"));
        d.close_input();
        assert!(!d.append_input("{}"));
        assert!(!d.rebooted() && support(d.header().as_ref()) == Support::Supported);
        assert_eq!([json!({"format": 7}), json!({"format": 4}), json!({})].map(|h| support(Some(&h))), [Support::Newer, Support::Older, Support::Older]);
    }
}
