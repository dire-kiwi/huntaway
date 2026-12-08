//! A run's folder, `<data dir>/runs/<run id>/` (apps/server/src/runs/RunDir.ts; docs/plan/07-agents.md, The run
//! folder): the interface between the server and the run's ia-shim (rust/shim/src/main.rs). The format is stable, as
//! shims and agents an older build started keep running after an upgrade: a change must be additive, and one older
//! readers can't follow needs a new [`RUN_FORMAT`].
//!
//! The server writes `run.json`, `prompt`, `input.jsonl` (+ `input.closed`), `awaited`, `mcp-run.json`, `mcp.json`,
//! `system-prompt.md`, `codex.json`, `acp.json` and `spec.json` (last: once it's there the shim may start), the markers
//! `reap` and `orphan`, the `background*` files, and `exit` for a shim that vanished. The shim writes `shim.pid`, `pid`
//! and `exit` (each through `.<name>.tmp` and a rename) and appends the agent's output to `out.jsonl` and `err.log`.
//! The shim reads only `prompt`, `input.jsonl` and whether `input.closed` is there.
//!
//! JSON is written as `JSON.stringify` writes it: compact, or with two spaces (`pretty`), never with a newline at the
//! end unless said.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{read_text, write_atomic};
use crate::Result;

/// The format of the folders this build writes: 6, the first of the TypeScript code base.
pub const RUN_FORMAT: i64 = 6;
/// The oldest format this build follows: 5, the old server's last.
pub const OLDEST_RUN_FORMAT: i64 = 5;
/// How much of a run's output is read at a time, unless a line is longer.
pub const OUTPUT_CHUNK: usize = 1 << 20;
/// How much of the end of `err.log` a failure quotes.
pub const ERROR_TAIL: u64 = 4000;

/// This boot's id, which `run.json` records so a run from before a reboot is known to be gone: Linux's
/// `/proc/sys/kernel/random/boot_id`, else macOS's `sysctl -n kern.bootsessionuuid`, trimmed; None if neither says.
pub fn boot_id() -> Option<String> {
    if let Some(text) = read_text(Path::new("/proc/sys/kernel/random/boot_id")) {
        let t = text.trim();
        return (!t.is_empty()).then(|| t.to_owned());
    }
    let out = std::process::Command::new("sysctl")
        .args(["-n", "kern.bootsessionuuid"])
        .output()
        .ok()?;
    let t = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !t.is_empty()).then_some(t)
}

/// `run.json`, read leniently. Missing is format 1.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct RunHeader {
    #[serde(default)]
    pub boot: Option<String>,
    #[serde(default)]
    pub format: Option<Value>,
    #[serde(default)]
    pub version: Option<String>,
}

impl RunHeader {
    /// The format it says: a missing or odd one (not a whole number at least 0) is 1.
    pub fn format(header: Option<&RunHeader>) -> i64 {
        match header.and_then(|h| h.format.as_ref()) {
            Some(Value::Number(n)) => match (n.as_i64(), n.as_f64()) {
                (Some(i), _) if i >= 0 => i,
                (None, Some(f)) if f >= 0.0 && f.fract() == 0.0 && f < 9.0e15 => f as i64,
                _ => 1,
            },
            _ => 1,
        }
    }
}

/// Whether this build follows a run of a header's format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatSupport {
    Supported,
    /// Started by a newer huntaway.
    Newer,
    Older,
}

pub fn format_support(header: Option<&RunHeader>) -> FormatSupport {
    let format = RunHeader::format(header);
    if format > RUN_FORMAT {
        FormatSupport::Newer
    } else if format < OLDEST_RUN_FORMAT {
        FormatSupport::Older
    } else {
        FormatSupport::Supported
    }
}

/// `exit`: `{"code":N|null,"signal":N|null[,"error":"…"]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunExit {
    pub code: Option<i64>,
    pub signal: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `spec.json`: what the shim was, or is about to be, started with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSpec {
    pub args: Vec<String>,
    pub config_dir: Option<String>,
    pub cwd: String,
}

/// `mcp-run.json`: what a run's board tools need to know of it (`McpRunSettings`). The last three are written only when
/// true.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpRunSettings {
    pub cwd: String,
    pub github_account: Option<String>,
    pub review: bool,
    pub in_process: bool,
    pub desktop: bool,
    pub spaces: bool,
    pub browser: bool,
    pub learning: bool,
}

/// A kill to carry on after a restart: of a launch given up on (`reap`), of a vanished shim's agent (`orphan`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Reap,
    Orphan,
}

impl Marker {
    pub fn file(self) -> &'static str {
        match self {
            Marker::Reap => "reap",
            Marker::Orphan => "orphan",
        }
    }
}

/// The `background*` files, written whole through a temp file (`RunDir.writeFile`) but for `background-waited`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunFile {
    Background,
    BackgroundWaited,
    BackgroundKilled,
    BackgroundEnded,
    BackgroundCalls,
    BackgroundDetached,
}

impl RunFile {
    pub fn file(self) -> &'static str {
        match self {
            RunFile::Background => "background",
            RunFile::BackgroundWaited => "background-waited",
            RunFile::BackgroundKilled => "background-killed",
            RunFile::BackgroundEnded => "background-ended",
            RunFile::BackgroundCalls => "background-calls",
            RunFile::BackgroundDetached => "background-detached",
        }
    }
}

/// One of the agent's background tasks as the `background`, `background-killed` and `background-detached` files list
/// them (`BackgroundTask`). `command` and `tool` are left out when unset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundTask {
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub description: Option<String>,
    pub since: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::rows::double_option"
    )]
    pub command: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::rows::double_option"
    )]
    pub tool: Option<Option<String>>,
}

/// `background-ended`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundEnded {
    pub ended: Vec<Option<String>>,
    pub taken: Vec<String>,
}

/// A call that may start a background shell, as `background-calls` keeps them by tool use id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundCall {
    pub tool: String,
    pub command: Option<String>,
}

/// What [`RunFolder::read_output`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputChunk {
    /// Whole lines (and, once the run has exited, a last line without its newline), without their newlines (and a `\r`
    /// before one).
    pub lines: Vec<String>,
    /// The byte offset after each line, its newline included.
    pub ends: Vec<u64>,
    /// The byte offset after them.
    pub end: u64,
    /// The `exit` file, if it was there before the output was read.
    pub exit: Option<RunExit>,
    /// It has exited and everything it wrote has been read.
    pub drained: bool,
}

/// What [`RunFolder::prepare`] writes for a launch (`LaunchSpec`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Launch {
    pub prompt: String,
    /// It takes input: `input.jsonl` is made, and the shim relays it.
    pub input: bool,
    /// The stream-json prompt's id, kept in `awaited` until its echo.
    pub prompt_id: Option<String>,
    pub mcp_run: Option<McpRunSettings>,
    /// `mcp.json`'s `mcpServers`.
    pub mcp_servers: Option<Map<String, Value>>,
    pub system_prompt: Option<String>,
    /// `codex.json` (a Codex run's), written pretty in its keys' order.
    pub codex: Option<Value>,
    /// `acp.json` (an ACP agent's run's), likewise.
    pub acp: Option<Value>,
    pub args: Vec<String>,
    pub config_dir: Option<String>,
    pub cwd: String,
}

/// `JSON.stringify(value, null, 2)`.
pub fn pretty(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into())
}

/// `value` with its objects' keys sorted, as `mcp.json` is written (`sortKeys`).
pub fn sort_keys(value: &Value) -> Value {
    match value {
        Value::Array(a) => Value::Array(a.iter().map(sort_keys).collect()),
        Value::Object(o) => {
            let mut entries: Vec<(&String, &Value)> = o.iter().collect();
            // JavaScript compares UTF-16 code units; the same as bytes but for characters past U+FFFF.
            entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k.clone(), sort_keys(v)))
                    .collect(),
            )
        }
        v => v.clone(),
    }
}

/// A pid file's number: trimmed, `[+-]digits`, in 32 bits.
pub fn parse_pid(text: &str) -> Option<i32> {
    let t = text.trim();
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse::<i64>().ok().and_then(|n| i32::try_from(n).ok())
}

/// One run's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFolder {
    pub path: PathBuf,
}

impl RunFolder {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        RunFolder { path: path.into() }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn has(&self, name: &str) -> bool {
        self.file(name).exists()
    }

    fn write(&self, name: &str, text: &str) -> Result<()> {
        std::fs::write(self.file(name), text)?;
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<()> {
        match std::fs::remove_file(self.file(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn read_json<T: serde::de::DeserializeOwned>(&self, name: &str) -> Option<T> {
        crate::json_text::from_str(&read_text(&self.file(name))?).ok()
    }

    /// Makes the folder (`mkdir -p`, the default mode).
    pub fn make(&self) -> Result<()> {
        std::fs::create_dir_all(&self.path)?;
        Ok(())
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// The shim has started: `out.jsonl` or `exit` is there.
    pub fn started(&self) -> bool {
        self.has("out.jsonl") || self.has("exit")
    }

    /// `run.json`: `{"boot":…,"format":6,"version":…}`.
    pub fn write_header(&self, boot: Option<&str>, version: &str) -> Result<()> {
        #[derive(Serialize)]
        struct Header<'a> {
            boot: Option<&'a str>,
            format: i64,
            version: &'a str,
        }
        self.write(
            "run.json",
            &serde_json::to_string(&Header {
                boot,
                format: RUN_FORMAT,
                version,
            })?,
        )
    }

    pub fn header(&self) -> Option<RunHeader> {
        self.read_json("run.json")
    }

    /// Whether the run was started before this boot (`boot` being this one's).
    pub fn rebooted(&self, boot: Option<&str>) -> bool {
        matches!((self.header().and_then(|h| h.boot), boot), (Some(then), Some(now)) if then != now)
    }

    pub fn write_prompt(&self, prompt: &str) -> Result<()> {
        self.write("prompt", prompt)
    }

    /// An empty `input.jsonl`: the shim relays what is appended to it.
    pub fn create_input(&self) -> Result<()> {
        self.write("input.jsonl", "")
    }

    /// It takes input: `input.jsonl` is there, and neither `input.closed` nor `exit`.
    pub fn accepts_input(&self) -> bool {
        self.has("input.jsonl") && !self.has("input.closed") && !self.has("exit")
    }

    pub fn input_closed(&self) -> bool {
        self.has("input.closed")
    }

    /// Sends the agent a line (trimmed at the end, and a newline) in one append, so the shim never relays half a line.
    /// False, writing nothing, when it takes none.
    pub fn append_input(&self, line: &str) -> Result<bool> {
        if !self.accepts_input() {
            return Ok(false);
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.file("input.jsonl"))?;
        file.write_all(format!("{}\n", line.trim_end()).as_bytes())?;
        Ok(true)
    }

    /// `input.closed` (empty), when there is an `input.jsonl`: the shim closes the agent's stdin once it has passed on
    /// what came before.
    pub fn close_input(&self) -> Result<()> {
        if self.has("input.jsonl") && !self.has("input.closed") {
            self.write("input.closed", "")?;
        }
        Ok(())
    }

    pub fn input(&self) -> String {
        read_text(&self.file("input.jsonl")).unwrap_or_default()
    }

    fn read_from(&self, name: &str, offset: u64, max: u64) -> (Vec<u8>, u64) {
        let Ok(mut file) = std::fs::File::open(self.file(name)) else {
            return (Vec::new(), 0);
        };
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let n = max.min(size.saturating_sub(offset));
        if n == 0 || file.seek(SeekFrom::Start(offset)).is_err() {
            return (Vec::new(), size);
        }
        let mut bytes = Vec::with_capacity(n as usize);
        let _ = file.take(n).read_to_end(&mut bytes);
        (bytes, size)
    }

    /// Output from `offset`: whole lines only unless the run has exited, up to `max` bytes (doubled while one line is
    /// longer). A file shorter than the offset reads as nothing new.
    pub fn read_output(&self, offset: u64, max: usize) -> OutputChunk {
        // Before the output, so everything written before the exit is in what is read.
        let exit = self.exit();
        let mut want = max.max(1) as u64;
        loop {
            let (bytes, size) = self.read_from("out.jsonl", offset, want);
            let newline = bytes.iter().rposition(|&b| b == b'\n');
            if newline.is_none() && bytes.len() as u64 == want {
                want *= 2;
                continue;
            }
            let take = match newline {
                Some(i) => i + 1,
                None if exit.is_some() => bytes.len(),
                None => 0,
            };
            let (lines, ends) = split_lines(&bytes[..take], offset);
            let end = offset + take as u64;
            return OutputChunk {
                lines,
                ends,
                end,
                drained: exit.is_some() && end >= size,
                exit,
            };
        }
    }

    /// The last [`ERROR_TAIL`] bytes of `err.log`.
    pub fn error_tail(&self) -> String {
        let size = std::fs::metadata(self.file("err.log"))
            .map(|m| m.len())
            .unwrap_or(0);
        let (bytes, _) = self.read_from("err.log", size.saturating_sub(ERROR_TAIL), ERROR_TAIL);
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// `shim.pid` and `pid` (the agent's, also its process group's).
    pub fn pids(&self) -> (Option<i32>, Option<i32>) {
        let pid = |name: &str| read_text(&self.file(name)).and_then(|t| parse_pid(&t));
        (pid("shim.pid"), pid("pid"))
    }

    /// `exit`, read leniently: a field that isn't a whole number (or a string, for `error`) isn't there, and a file that
    /// doesn't read is `{code: null, signal: null}`. None while there's no file.
    pub fn exit(&self) -> Option<RunExit> {
        if !self.has("exit") {
            return None;
        }
        let parsed: Option<Map<String, Value>> = self.read_json("exit");
        let Some(v) = parsed else {
            return Some(RunExit {
                code: None,
                signal: None,
                error: None,
            });
        };
        let int = |k: &str| {
            v.get(k).and_then(|n| {
                n.as_i64()
                    .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
            })
        };
        Some(RunExit {
            code: int("code"),
            signal: int("signal"),
            error: v.get("error").and_then(Value::as_str).map(str::to_owned),
        })
    }

    /// Writes `exit` as the server does for a vanished shim (compact; not through a temp file, as the TypeScript's).
    pub fn write_exit(&self, exit: &RunExit) -> Result<()> {
        self.write("exit", &serde_json::to_string(exit)?)
    }

    pub fn write_spec(&self, spec: &RunSpec) -> Result<()> {
        self.write("spec.json", &pretty(spec))
    }

    pub fn spec(&self) -> Option<RunSpec> {
        self.read_json("spec.json")
    }

    /// `mcp.json`: `{"mcpServers": servers}`, keys sorted all the way down, pretty.
    pub fn write_mcp_config(&self, servers: &Map<String, Value>) -> Result<()> {
        let mut root = Map::new();
        root.insert("mcpServers".into(), Value::Object(servers.clone()));
        self.write("mcp.json", &pretty(&sort_keys(&Value::Object(root))))
    }

    pub fn write_mcp_run(&self, s: &McpRunSettings) -> Result<()> {
        let mut o = Map::new();
        o.insert("cwd".into(), s.cwd.clone().into());
        o.insert("github_account".into(), s.github_account.clone().into());
        o.insert("review".into(), s.review.into());
        o.insert("in_process".into(), s.in_process.into());
        o.insert("desktop".into(), s.desktop.into());
        for (key, on) in [
            ("spaces", s.spaces),
            ("browser", s.browser),
            ("learning", s.learning),
        ] {
            if on {
                o.insert(key.into(), true.into());
            }
        }
        self.write("mcp-run.json", &Value::Object(o).to_string())
    }

    /// `mcp-run.json`, read leniently: a field of the wrong type is its default.
    pub fn mcp_run(&self) -> Option<McpRunSettings> {
        let v: Map<String, Value> = self.read_json("mcp-run.json")?;
        let yes = |k: &str| v.get(k) == Some(&Value::Bool(true));
        Some(McpRunSettings {
            cwd: v
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            github_account: v
                .get("github_account")
                .and_then(Value::as_str)
                .map(str::to_owned),
            review: yes("review"),
            in_process: yes("in_process"),
            desktop: yes("desktop"),
            spaces: yes("spaces"),
            browser: yes("browser"),
            learning: yes("learning"),
        })
    }

    pub fn write_system_prompt(&self, text: &str) -> Result<()> {
        self.write("system-prompt.md", text)
    }

    /// `awaited`: the stream-json prompt id whose echo is awaited, trimmed; None for none.
    pub fn awaited(&self) -> Option<String> {
        read_text(&self.file("awaited"))
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    }

    pub fn set_awaited(&self, id: Option<&str>) -> Result<()> {
        match id {
            Some(id) => self.write("awaited", id),
            None => self.remove("awaited"),
        }
    }

    pub fn marker(&self, m: Marker) -> bool {
        self.has(m.file())
    }

    pub fn set_marker(&self, m: Marker, on: bool) -> Result<()> {
        if on {
            self.write(m.file(), "")
        } else {
            self.remove(m.file())
        }
    }

    pub fn read_file(&self, f: RunFile) -> Option<String> {
        read_text(&self.file(f.file()))
    }

    /// Writes a `background*` file through `.<name>.tmp` and a rename; None removes it.
    pub fn write_file(&self, f: RunFile, text: Option<&str>) -> Result<()> {
        match text {
            Some(t) => Ok(write_atomic(&self.path, f.file(), t.as_bytes())?),
            None => self.remove(f.file()),
        }
    }

    /// `background`: the agent's background tasks, JSON and a newline; removed for none.
    pub fn write_background(&self, tasks: &[BackgroundTask]) -> Result<()> {
        let text = (!tasks.is_empty()).then(|| format!("{}\n", crate::columns::to_json(tasks)));
        self.write_file(RunFile::Background, text.as_deref())
    }

    /// `background-killed` or `background-detached`: compact JSON; removed for none.
    pub fn write_background_list(&self, f: RunFile, tasks: &[BackgroundTask]) -> Result<()> {
        let text = (!tasks.is_empty()).then(|| crate::columns::to_json(tasks));
        self.write_file(f, text.as_deref())
    }

    /// `background`, `background-killed` or `background-detached`; empty when it isn't there or doesn't read.
    pub fn background(&self, f: RunFile) -> Vec<BackgroundTask> {
        self.read_file(f)
            .and_then(|t| crate::json_text::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn background_ended(&self) -> Option<BackgroundEnded> {
        self.read_file(RunFile::BackgroundEnded)
            .and_then(|t| crate::json_text::from_str(&t).ok())
    }

    pub fn write_background_ended(&self, ended: Option<&BackgroundEnded>) -> Result<()> {
        let text = ended.map(crate::columns::to_json);
        self.write_file(RunFile::BackgroundEnded, text.as_deref())
    }

    /// `background-calls`, by tool use id, in the file's order.
    pub fn background_calls(&self) -> Vec<(String, BackgroundCall)> {
        let map: Option<Map<String, Value>> = self
            .read_file(RunFile::BackgroundCalls)
            .and_then(|t| crate::json_text::from_str(&t).ok());
        map.unwrap_or_default()
            .into_iter()
            .filter_map(|(k, v)| serde_json::from_value(v).ok().map(|c| (k, c)))
            .collect()
    }

    pub fn write_background_calls(&self, calls: &[(String, BackgroundCall)]) -> Result<()> {
        let map: Map<String, Value> = calls
            .iter()
            .map(|(k, c)| (k.clone(), serde_json::to_value(c).unwrap_or(Value::Null)))
            .collect();
        self.write_file(
            RunFile::BackgroundCalls,
            Some(&Value::Object(map).to_string()),
        )
    }

    /// `background-waited`: the ids of shells the agent said it waits on; the strings of the file's list.
    pub fn background_waited(&self) -> Vec<String> {
        let list: Option<Vec<Value>> = self.read_json(RunFile::BackgroundWaited.file());
        list.unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    }

    /// Writes `background-waited` (a plain write, as the TypeScript's); removed for none.
    pub fn set_background_waited(&self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            self.remove(RunFile::BackgroundWaited.file())
        } else {
            self.write(
                RunFile::BackgroundWaited.file(),
                &crate::columns::to_json(ids),
            )
        }
    }

    /// Everything the shim needs, in the TypeScript's order, `spec.json` last: the folder, `run.json`, `prompt`,
    /// `input.jsonl`, `awaited`, `mcp-run.json`, `mcp.json`, `system-prompt.md`, `codex.json`, `acp.json`, `spec.json`.
    pub fn prepare(&self, launch: &Launch, boot: Option<&str>, version: &str) -> Result<()> {
        self.make()?;
        self.write_header(boot, version)?;
        self.write_prompt(&launch.prompt)?;
        if launch.input {
            self.create_input()?;
        }
        if let Some(id) = &launch.prompt_id {
            self.set_awaited(Some(id))?;
        }
        if let Some(m) = &launch.mcp_run {
            self.write_mcp_run(m)?;
        }
        if let Some(servers) = &launch.mcp_servers {
            self.write_mcp_config(servers)?;
        }
        if let Some(text) = &launch.system_prompt {
            self.write_system_prompt(text)?;
        }
        if let Some(codex) = &launch.codex {
            self.write("codex.json", &pretty(codex))?;
        }
        if let Some(acp) = &launch.acp {
            self.write("acp.json", &pretty(acp))?;
        }
        self.write_spec(&RunSpec {
            args: launch.args.clone(),
            config_dir: launch.config_dir.clone(),
            cwd: launch.cwd.clone(),
        })
    }

    /// A Codex run: `codex.json` is there.
    pub fn is_codex(&self) -> bool {
        self.has("codex.json")
    }

    /// An ACP agent's run: `acp.json` is there.
    pub fn is_acp(&self) -> bool {
        self.has("acp.json")
    }

    /// An ACP agent's run's `acp.json` as it was launched (`acp::spec::spec_from_json` reads it); None for another's.
    pub fn acp(&self) -> Option<Value> {
        crate::json_text::from_str(&read_text(&self.file("acp.json"))?).ok()
    }
}

/// Lines of output as the TypeScript splits them (a `\r` before a newline dropped; bytes that aren't UTF-8 replaced),
/// each with the offset after it.
fn split_lines(bytes: &[u8], offset: u64) -> (Vec<String>, Vec<u64>) {
    let mut lines = Vec::new();
    let mut ends = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let stop = bytes[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| start + i);
        let line = String::from_utf8_lossy(&bytes[start..stop.unwrap_or(bytes.len())]);
        lines.push(line.strip_suffix('\r').unwrap_or(&line).to_owned());
        start = stop.map(|i| i + 1).unwrap_or(bytes.len());
        ends.push(offset + start as u64);
    }
    (lines, ends)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn folder() -> (tempfile::TempDir, RunFolder) {
        let dir = tempfile::tempdir().unwrap();
        let run = RunFolder::new(dir.path().join("runs/r1"));
        run.make().unwrap();
        (dir, run)
    }

    fn text(run: &RunFolder, name: &str) -> String {
        std::fs::read_to_string(run.file(name)).unwrap()
    }

    #[test]
    fn prepare_writes_the_typescripts_files() {
        let (_dir, run) = folder();
        let mut servers = Map::new();
        servers.insert(
            "huntaway".into(),
            json!({"url": "http://127.0.0.1:1/api/mcp/r1/huntaway", "type": "http", "timeout": 600000,
                   "headers": {"Authorization": "Bearer s"}}),
        );
        let launch = Launch {
            prompt: "hello".into(),
            input: true,
            prompt_id: Some("u1".into()),
            mcp_run: Some(McpRunSettings {
                cwd: "/w".into(),
                learning: true,
                ..Default::default()
            }),
            mcp_servers: Some(servers),
            system_prompt: Some("be good".into()),
            codex: None,
            acp: None,
            args: vec!["claude".into(), "-p".into()],
            config_dir: None,
            cwd: "/w".into(),
        };
        run.prepare(&launch, Some("b-1"), "0.1.0").unwrap();
        assert_eq!(
            text(&run, "run.json"),
            r#"{"boot":"b-1","format":6,"version":"0.1.0"}"#
        );
        assert_eq!(text(&run, "prompt"), "hello");
        assert_eq!(text(&run, "input.jsonl"), "");
        assert_eq!(text(&run, "awaited"), "u1");
        assert_eq!(
            text(&run, "mcp-run.json"),
            r#"{"cwd":"/w","github_account":null,"review":false,"in_process":false,"desktop":false,"learning":true}"#
        );
        assert_eq!(
            text(&run, "mcp.json"),
            "{\n  \"mcpServers\": {\n    \"huntaway\": {\n      \"headers\": {\n        \"Authorization\": \"Bearer s\"\n      },\n      \"timeout\": 600000,\n      \"type\": \"http\",\n      \"url\": \"http://127.0.0.1:1/api/mcp/r1/huntaway\"\n    }\n  }\n}"
        );
        assert_eq!(
            text(&run, "spec.json"),
            "{\n  \"args\": [\n    \"claude\",\n    \"-p\"\n  ],\n  \"config_dir\": null,\n  \"cwd\": \"/w\"\n}"
        );
        assert_eq!(run.spec().unwrap().args, ["claude", "-p"]);
        assert_eq!(run.mcp_run().unwrap(), launch.mcp_run.unwrap());
        assert_eq!(RunHeader::format(run.header().as_ref()), 6);
        assert_eq!(
            format_support(run.header().as_ref()),
            FormatSupport::Supported
        );
        assert!(run.rebooted(Some("b-2")));
        assert!(!run.rebooted(Some("b-1")));
        assert!(!run.is_codex());
    }

    #[test]
    fn a_missing_or_odd_header_is_format_one() {
        assert_eq!(RunHeader::format(None), 1);
        let odd: RunHeader = serde_json::from_str(r#"{"format":"6"}"#).unwrap();
        assert_eq!(RunHeader::format(Some(&odd)), 1);
        assert_eq!(format_support(Some(&odd)), FormatSupport::Older);
        let newer: RunHeader = serde_json::from_str(r#"{"format":7}"#).unwrap();
        assert_eq!(format_support(Some(&newer)), FormatSupport::Newer);
    }

    #[test]
    fn input_is_appended_by_line_until_closed() {
        let (_dir, run) = folder();
        assert!(!run.append_input("x").unwrap());
        run.create_input().unwrap();
        assert!(run.append_input("{\"a\":1}  \n").unwrap());
        assert!(run.append_input("{\"b\":2}").unwrap());
        assert_eq!(run.input(), "{\"a\":1}\n{\"b\":2}\n");
        run.close_input().unwrap();
        assert!(run.input_closed());
        assert!(!run.append_input("late").unwrap());
    }

    /// What ia-shim writes, byte for byte (rust/shim/src/main.rs).
    #[test]
    fn reads_what_the_shim_writes() {
        let (_dir, run) = folder();
        assert_eq!(run.exit(), None);
        std::fs::write(run.file("shim.pid"), "1234").unwrap();
        std::fs::write(run.file("pid"), " 99\n").unwrap();
        assert_eq!(run.pids(), (Some(1234), Some(99)));
        std::fs::write(run.file("pid"), "99999999999").unwrap();
        assert_eq!(run.pids().1, None);
        std::fs::write(run.file("out.jsonl"), "{\"a\":1}\r\n{\"b\":2}\n{\"c\"").unwrap();
        let chunk = run.read_output(0, OUTPUT_CHUNK);
        assert_eq!(chunk.lines, ["{\"a\":1}", "{\"b\":2}"]);
        assert_eq!(chunk.ends, [9, 17]);
        assert_eq!(chunk.end, 17);
        assert!(!chunk.drained);
        std::fs::write(run.file("exit"), r#"{"code":0,"signal":null}"#).unwrap();
        let rest = run.read_output(17, OUTPUT_CHUNK);
        assert_eq!(rest.lines, ["{\"c\""]);
        assert!(rest.drained);
        assert_eq!(
            rest.exit,
            Some(RunExit {
                code: Some(0),
                signal: None,
                error: None
            })
        );
        // A line longer than the chunk is read whole: the chunk doubles until it has a newline.
        let long = run.read_output(0, 4);
        assert_eq!(long.lines, ["{\"a\":1}"]);
        assert_eq!(long.end, 9);
        std::fs::write(
            run.file("exit"),
            r#"{"code":null,"signal":null,"error":"failed to start x: y"}"#,
        )
        .unwrap();
        assert_eq!(
            run.exit().unwrap().error.as_deref(),
            Some("failed to start x: y")
        );
        std::fs::write(run.file("exit"), "{").unwrap();
        assert_eq!(
            run.exit(),
            Some(RunExit {
                code: None,
                signal: None,
                error: None
            })
        );
        run.write_exit(&RunExit {
            code: None,
            signal: None,
            error: Some("the run's supervisor (ia-shim) disappeared".into()),
        })
        .unwrap();
        assert_eq!(
            text(&run, "exit"),
            r#"{"code":null,"signal":null,"error":"the run's supervisor (ia-shim) disappeared"}"#
        );
        std::fs::write(run.file("err.log"), "e".repeat(5000)).unwrap();
        assert_eq!(run.error_tail().len(), 4000);
    }

    #[test]
    fn background_files() {
        let (_dir, run) = folder();
        let task = BackgroundTask {
            id: Some("b1".into()),
            kind: Some("local_bash".into()),
            description: None,
            since: None,
            command: Some(Some("sleep 9".into())),
            tool: None,
        };
        run.write_background(std::slice::from_ref(&task)).unwrap();
        assert_eq!(
            text(&run, "background"),
            "[{\"id\":\"b1\",\"type\":\"local_bash\",\"description\":null,\"since\":null,\"command\":\"sleep 9\"}]\n"
        );
        assert_eq!(run.background(RunFile::Background), [task]);
        run.write_background(&[]).unwrap();
        assert!(!run.file("background").exists());
        run.write_background_ended(Some(&BackgroundEnded {
            ended: vec![None, Some("b1".into())],
            taken: vec![],
        }))
        .unwrap();
        assert_eq!(
            text(&run, "background-ended"),
            r#"{"ended":[null,"b1"],"taken":[]}"#
        );
        run.write_background_calls(&[(
            "t1".into(),
            BackgroundCall {
                tool: "Bash".into(),
                command: None,
            },
        )])
        .unwrap();
        assert_eq!(
            text(&run, "background-calls"),
            r#"{"t1":{"tool":"Bash","command":null}}"#
        );
        assert_eq!(run.background_calls().len(), 1);
        run.set_background_waited(&["b1".into()]).unwrap();
        assert_eq!(text(&run, "background-waited"), r#"["b1"]"#);
        assert_eq!(run.background_waited(), ["b1"]);
        run.set_marker(Marker::Reap, true).unwrap();
        assert!(run.marker(Marker::Reap));
        run.set_marker(Marker::Reap, false).unwrap();
        run.set_marker(Marker::Reap, false).unwrap();
        assert!(!run.marker(Marker::Reap));
        // No temp files left behind.
        let names: Vec<String> = std::fs::read_dir(&run.path)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    }
}
