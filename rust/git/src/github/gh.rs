//! Running the GitHub CLI (apps/server/src/github/Gh.ts; docs/plan/06-server.md, GitHub; docs/plan/inventory/03-mcp.md
//! 2.10): the gh tools' calls ([`Gh::run`]), the board's own gh calls ([`Gh::gh`]), a wait's command's gh
//! ([`Gh::shell_env`], through `gh-run`) and an authenticated fetch ([`Gh::fetch_env`]), each as one GitHub account and
//! no other when the task has one. Agents' gh runs outside their sandbox, so git's commands of the repository's
//! choosing are turned off or refused, and the calls that may merge ask the board first.
//!
//! The same commands, arguments, environment, timeouts (600 s a tool call, 60 s by default for the board's own, 30 s
//! `gh auth token` and a help read) and texts as the TypeScript. gh is the program `gh_bin` names: tests give it
//! `fake-gh` (src/bin/fake-gh.rs), never the real one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::proc::format_duration;
use huntaway_shared::gh::{
    ACCOUNT_ENV, Env, GH_BIN_ENV, GH_CONFIG_ROOT_ENV, GH_FIXED_ENV, GIT_TOKEN_ENV, GhAccount,
    STALE_CONFIG_MS, account_env, account_name, check_git_urls, check_targets, dash_c,
    extra_header_resets, git_credential_config, hosts_yml, no_repo_commands, not_signed_in,
    parse_account, repo_commands, repo_commands_refusal, shim_script, token_args, with_git_config,
    without_tokens,
};
use huntaway_shared::gh_targets::{CommandHelp, HELP_ENV, help_command, parse_help, url_host};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt};

use super::commands::{
    Command, Program, ToolArgs, clip, command, exit_status, merges, pr_from_url, signal_name,
    trimmed_arg,
};
use super::js;
use crate::git::Git;
use crate::github_access::BoxFut;

/// Why a gh tool call wasn't run, or a GitHub account can't be acted as (`GhRefused`): told to the agent as
/// `Error: <message>`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct GhRefused {
    pub message: String,
}

fn refused(message: impl Into<String>) -> GhRefused {
    GhRefused {
        message: message.into(),
    }
}

/// Why the board won't let a run merge now, if it won't (`MergeGate.blocked`), asked when a call may merge.
pub type MergeGateCheck = Arc<dyn Fn() -> BoxFut<'static, Option<String>> + Send + Sync>;

/// The run a gh tool call is for: where it runs, the account it acts as, and the board's say on merging.
#[derive(Clone)]
pub struct GhRun {
    /// The run's directory, where calls without a `dir` run.
    pub cwd: Option<String>,
    pub account: Option<GhAccount>,
    pub merge_gate: MergeGateCheck,
}

/// What a gh tool call printed (stdout, then stderr, clipped; "Done." for nothing), and whether it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhOutput {
    pub text: String,
    pub failed: bool,
}

/// How the board runs one of its own gh calls.
#[derive(Debug, Clone, Default)]
pub struct GhCallOptions {
    /// Where gh runs (default: the server's folder).
    pub cwd: Option<String>,
    /// The account it acts as (`login` or `HOST/login`); None for gh's active one.
    pub account: Option<String>,
    /// `GH_REPO`.
    pub repo: Option<String>,
    /// Default 60 seconds.
    pub timeout: Option<Duration>,
    /// Without `UNSANDBOXED_GIT`: the board's own clone and repository creation, whose git is the user's.
    pub plain: bool,
    /// More variables, over the rest.
    pub env: Vec<(String, String)>,
}

impl GhCallOptions {
    /// As `account`, within `timeout`.
    pub fn as_account(account: Option<String>, timeout: Duration) -> GhCallOptions {
        GhCallOptions {
            account,
            timeout: Some(timeout),
            ..Default::default()
        }
    }
}

/// How a board's own gh call ended. A non-zero exit is a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhResult {
    /// None when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// How often a stacked pull request's merge (GitHub's merge-async) is looked at, and for how long (`MergePoll`).
#[derive(Debug, Clone, Copy)]
pub struct MergePoll {
    pub every: Duration,
    pub for_: Duration,
}

impl Default for MergePoll {
    fn default() -> Self {
        MergePoll {
            every: Duration::from_secs(2),
            for_: Duration::from_secs(600),
        }
    }
}

/// A gh tool call's limit.
pub const TIMEOUT: Duration = Duration::from_secs(600);

/// What is kept of a command's output, per stream.
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Where gh runs and with what (`ServerConfig`'s part of it).
#[derive(Debug, Clone)]
pub struct GhConfig {
    /// `--gh-bin` (`gh`; tests the fake).
    pub gh_bin: String,
    /// The server's `PATH`.
    pub path: String,
    /// `<cache>/huntaway/gh-account` holds the private config folders.
    pub cache_dir: PathBuf,
    /// The data folder: `<data>/gh-shim/gh` is a wait's shim.
    pub data_dir: PathBuf,
    /// `HUNTAWAY_EXE` (bin/huntaway), which the shim runs; None for a server not started by it.
    pub exe: Option<String>,
    /// The home `~` stands for.
    pub home: String,
    /// The agents' environment over the server's (`agentEnv`): what the server's children don't inherit.
    pub agent_env: Vec<(String, Option<String>)>,
}

impl GhConfig {
    /// From the server's configuration.
    pub fn of(config: &huntaway_platform::config::ServerConfig) -> GhConfig {
        GhConfig {
            gh_bin: config.gh_bin.clone(),
            path: config.path.clone(),
            cache_dir: config.cache_dir.clone(),
            data_dir: config.data_dir.clone(),
            exe: config
                .exe
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            home: config.home.to_string_lossy().into_owned(),
            agent_env: config.agent_env(),
        }
    }
}

/// How a process ended.
struct Ran {
    code: Option<i32>,
    signal: Option<String>,
    stdout: String,
    stderr: String,
}

/// Sends a process group SIGTERM when dropped before it ended (its caller stopped waiting, or its time was up), and
/// SIGKILL a little later: the fake gh, holding its state's lock, finishes on SIGTERM.
struct Group(Option<i32>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pgid) = self.0 {
            // SAFETY: kill(2) on a negative pid signals the group; one that's gone gives ESRCH, ignored.
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                // SAFETY: as above.
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            });
        }
    }
}

async fn collect(mut stream: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return kept,
            Ok(n) => {
                if kept.len() < MAX_BYTES {
                    kept.extend_from_slice(&buf[..n]);
                }
            }
        }
    }
}

/// Run `program` to its end within `timeout`: how it ended, or None when its time was up. Fails when it couldn't
/// start.
async fn execute(
    program: &str,
    args: &[String],
    cwd: Option<&str>,
    env: &Env,
    timeout: Duration,
) -> Result<Option<Ran>, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut group = Group(child.id().map(|id| id as i32));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let finished = async {
        let out = async {
            match stdout {
                Some(s) => collect(s).await,
                None => vec![],
            }
        };
        let err = async {
            match stderr {
                Some(s) => collect(s).await,
                None => vec![],
            }
        };
        tokio::join!(out, err, child.wait())
    };
    let Ok((out, err, status)) = tokio::time::timeout(timeout, finished).await else {
        return Ok(None);
    };
    group.0 = None;
    let status = status.map_err(|e| e.to_string())?;
    use std::os::unix::process::ExitStatusExt;
    Ok(Some(Ran {
        code: status.code(),
        signal: status.signal().map(signal_name),
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    }))
}

/// `{...a, ...b}`.
fn over(mut a: Env, b: Env) -> Env {
    a.extend(b);
    a
}

fn fixed() -> Env {
    GH_FIXED_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect()
}

/// A private gh config folder, removed when the call that made it ends.
struct ConfigDir(PathBuf);

impl Drop for ConfigDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `String(v)` of a JSON value, as JavaScript writes it.
fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => js::number(n),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// A merge-async answer, read leniently: its status and details, or None when it isn't one.
type MergeAsync<'a> = (Option<&'a Value>, Option<&'a Map<String, Value>>);

fn merge_async(v: &Value) -> Option<MergeAsync<'_>> {
    let o = v.as_object()?;
    let details = match o.get("details") {
        None => None,
        Some(Value::Object(d)) => Some(d),
        Some(_) => return None,
    };
    Some((o.get("status"), details))
}

fn status_of(v: &Value) -> Option<&Value> {
    merge_async(v).and_then(|(s, _)| s)
}

fn detail_of<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    merge_async(v).and_then(|(_, d)| d).and_then(|d| d.get(k))
}

fn done(text: impl Into<String>, failed: bool) -> GhOutput {
    GhOutput {
        text: text.into(),
        failed,
    }
}

/// Runs gh (and git_push's git) as one account and no other. Cheap to share behind an `Arc`.
pub struct Gh {
    pub config: GhConfig,
    git: Git,
    help: Mutex<HashMap<String, Option<CommandHelp>>>,
    merge_poll: Mutex<MergePoll>,
    linux: bool,
}

impl Gh {
    pub fn new(config: GhConfig, git: Git) -> Gh {
        Gh {
            config,
            git,
            help: Mutex::new(HashMap::new()),
            merge_poll: Mutex::new(MergePoll::default()),
            linux: cfg!(target_os = "linux"),
        }
    }

    /// For tests: how often a stacked merge is looked at, and for how long.
    pub fn set_merge_poll(&self, poll: MergePoll) {
        *self.merge_poll.lock().unwrap_or_else(|e| e.into_inner()) = poll;
    }

    /// Where the private gh config folders are made.
    pub fn config_root(&self) -> PathBuf {
        self.config.cache_dir.join("huntaway/gh-account")
    }

    fn shim_dir(&self) -> PathBuf {
        self.config.data_dir.join("gh-shim")
    }

    fn expand(&self, path: &str) -> String {
        if path == "~" {
            self.config.home.clone()
        } else if let Some(rest) = path.strip_prefix("~/") {
            format!("{}/{rest}", self.config.home)
        } else {
            path.to_owned()
        }
    }

    /// The environment everything here runs in: the agents' and `extra`.
    fn env_with(&self, extra: Env) -> Env {
        over(self.config.agent_env.iter().cloned().collect(), extra)
    }

    /// The account's token from gh's logins on its host.
    pub async fn token(&self, a: &GhAccount) -> Result<String, GhRefused> {
        let name = account_name(a);
        // Its own token, not one in the environment.
        let out = execute(
            &self.config.gh_bin,
            &token_args(a),
            None,
            &self.env_with(without_tokens()),
            Duration::from_secs(30),
        )
        .await
        .map_err(|e| {
            refused(format!(
                "couldn't get a token for the GitHub account {name}: couldn't run gh ({e})"
            ))
        })?;
        let Some(out) = out else {
            return Err(refused(format!(
                "couldn't get a token for the GitHub account {name}: gh auth token timed out"
            )));
        };
        let tok = js::js_trim(&out.stdout);
        if out.code != Some(0) || tok.is_empty() {
            return Err(refused(not_signed_in(a, &out.stderr)));
        }
        Ok(tok.to_owned())
    }

    /// The private config folders' root, with those over a day old (left by a process killed while gh ran) removed.
    fn swept_root(&self) -> Result<PathBuf, GhRefused> {
        let root = self.config_root();
        std::fs::create_dir_all(&root)
            .map_err(|e| refused(format!("couldn't create {}: {e}", root.display())))?;
        let stale = std::time::SystemTime::now() - Duration::from_millis(STALE_CONFIG_MS);
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Ok(m) = std::fs::metadata(&path).and_then(|m| m.modified())
                    && m < stale
                {
                    let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
                }
            }
        }
        Ok(root)
    }

    /// A gh config folder of the account's own (`hosts.yml` with its login only, readable by this user only) for
    /// the call, and the variables that make gh use it and nothing else.
    fn account_config(&self, a: &GhAccount, tok: &str) -> Result<(ConfigDir, Env), GhRefused> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let root = self.swept_root()?;
        let dir = root.join(uuid::Uuid::new_v4().to_string());
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| refused(format!("couldn't create {}: {e}", dir.display())))?;
        let held = ConfigDir(dir.clone());
        let hosts = dir.join("hosts.yml");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&hosts)
            .and_then(|mut f| f.write_all(hosts_yml(a, tok).as_bytes()))
            .map_err(|e| refused(format!("couldn't write {}: {e}", hosts.display())))?;
        let env = account_env(a, &dir.to_string_lossy(), self.linux);
        Ok((held, env))
    }

    /// gh's help for the command `args` run, read once and kept (None: gh has none, and the fallback heuristics hold).
    async fn help_for(&self, args: &[String]) -> Option<CommandHelp> {
        let c = help_command(args)?;
        if let Some(known) = self
            .help
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&c.key)
        {
            return known.clone();
        }
        let env = self.env_with(
            HELP_ENV
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
                .collect(),
        );
        let out = execute(
            &self.config.gh_bin,
            &c.argv,
            None,
            &env,
            Duration::from_secs(30),
        )
        .await;
        let parsed = match out {
            Ok(Some(ran)) if ran.code == Some(0) => parse_help(&ran.stdout),
            _ => None,
        };
        self.help
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(c.key, parsed.clone());
        parsed
    }

    /// Every URL `remote` (a remote's name) pushes to in `dir`, with git's rewrites applied; None if there's no such
    /// remote.
    async fn push_urls(&self, dir: &str, remote: &str) -> Option<Vec<String>> {
        let out = self
            .git
            .run(dir, &["remote", "get-url", "--push", "--all", "--", remote])
            .await
            .ok()?;
        if !out.ok {
            return None;
        }
        let urls: Vec<String> = out
            .stdout
            .split('\n')
            .map(|l| js::js_trim(l).to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        (!urls.is_empty()).then_some(urls)
    }

    /// `git -c` settings that empty every `http.extraHeader` configured in `dir`.
    async fn header_resets(&self, dir: &str) -> Vec<String> {
        match self
            .git
            .run(dir, &["config", "--get-regexp", "^http\\..*extraheader$"])
            .await
        {
            Ok(o) => extra_header_resets(&o.stdout),
            Err(_) => extra_header_resets(""),
        }
    }

    /// Where call `a` runs: its `dir`, or the run's directory.
    fn work_dir(&self, a: &ToolArgs, r: &GhRun) -> Option<String> {
        let given = a
            .get("dir")
            .and_then(Value::as_str)
            .filter(|d| !js::js_trim(d).is_empty());
        let d = given.map(str::to_owned).or_else(|| r.cwd.clone())?;
        Some(self.expand(&d))
    }

    /// Run a command where call `a` runs, as the run's account if it has one: its output, and whether it failed.
    async fn exec(&self, c: &Command, a: &ToolArgs, r: &GhRun) -> Result<GhOutput, GhRefused> {
        let program = match c.program {
            Program::Gh => self.config.gh_bin.clone(),
            Program::Git => "git".to_owned(),
        };
        let d = self.work_dir(a, r);
        let mut env = self.env_with(Env::new());
        let mut pre: Vec<String> = Vec::new();
        let mut _held: Option<ConfigDir> = None;
        if let Some(account) = &r.account {
            if c.program == Program::Git {
                // To another host, the push would go as whoever git's credentials (or SSH keys) there are. So it's to
                // a remote by name, all of whose push URLs (as git rewrites them) are checked.
                let remote = match c.args.iter().position(|x| x == "-u") {
                    Some(u) if u + 1 < c.args.len() => c.args[u + 1].clone(),
                    _ => "origin".to_owned(),
                };
                let here = d.as_deref().unwrap_or(".");
                let Some(urls) = self.push_urls(here, &remote).await else {
                    return Err(refused(format!(
                        "there's no remote named {remote}: with a GitHub account set, git_push takes a remote's name (add one with git remote add)"
                    )));
                };
                if let Some(elsewhere) = check_git_urls(account, &urls) {
                    return Err(refused(elsewhere));
                }
                let mut settings = self.header_resets(here).await;
                settings.extend(git_credential_config(account));
                pre.extend(dash_c(&settings));
                // Only for a push over HTTPS, whose credential helper is the only thing to read it.
                if urls.iter().any(|u| {
                    u.get(..8)
                        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
                }) {
                    env.insert(GIT_TOKEN_ENV.to_owned(), Some(self.token(account).await?));
                }
            } else {
                let help = self.help_for(&c.args).await;
                if let Some(elsewhere) =
                    check_targets(account, &c.args, c.repo.as_deref(), help.as_ref())
                {
                    return Err(refused(elsewhere));
                }
                let tok = self.token(account).await?;
                let (held, more) = self.account_config(account, &tok)?;
                _held = Some(held);
                env = over(env, more);
            }
        }
        let mut env = no_repo_commands(&over(env, fixed()));
        // Only the call's own repository, which was checked.
        env.insert("GH_REPO".to_owned(), c.repo.clone());
        if let Some(d) = &d {
            if !Path::new(d).is_dir() {
                return Err(refused(format!("{d} is not a directory")));
            }
            let list = match self.git.run(d, &["config", "--show-scope", "--list"]).await {
                Ok(o) => o.stdout,
                Err(_) => String::new(),
            };
            if let Some(why) = repo_commands_refusal(&repo_commands(&list)) {
                return Err(refused(why));
            }
        }
        let mut all = pre;
        all.extend(c.args.iter().cloned());
        let name = c.program.as_str();
        let out = execute(&program, &all, d.as_deref(), &env, TIMEOUT)
            .await
            .map_err(|e| refused(format!("couldn't run {name}: {e}")))?;
        let Some(out) = out else {
            return Err(refused(format!(
                "{name} timed out after {} seconds",
                TIMEOUT.as_secs()
            )));
        };
        let failed = out.code.is_none_or(|code| !c.ok_codes.contains(&code));
        let mut text = js::trim_end(&out.stdout).to_owned();
        if !js::js_trim(&out.stderr).is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(js::trim_end(&out.stderr));
        }
        if failed {
            text.push_str(&format!(
                "\n\n({name} exited with {})",
                exit_status(out.code, out.signal.as_deref())
            ));
        } else if text.is_empty() {
            text = "Done.".into();
        }
        Ok(GhOutput {
            text: clip(js::trim_start(&text)),
            failed,
        })
    }

    /// pr_merge's arguments with `pr` and `repo` resolved to the PR's number and repository.
    async fn resolve_pr(&self, a: &ToolArgs, r: &GhRun) -> Result<ToolArgs, GhRefused> {
        let mut args = vec!["pr".to_owned(), "view".to_owned()];
        let pr = a
            .get("pr")
            .and_then(Value::as_str)
            .map(|p| js::js_trim(p).to_owned())
            .unwrap_or_default();
        if !pr.is_empty() {
            if pr.starts_with('-') {
                return Err(refused(format!("bad pr: {pr}")));
            }
            args.push(pr);
        }
        args.push("--json=url".into());
        args.push("--jq=.url".into());
        let c = Command {
            program: Program::Gh,
            args,
            ok_codes: vec![0],
            repo: trimmed_arg(a, "repo"),
        };
        let out = self.exec(&c, a, r).await?;
        if out.failed {
            return Err(refused(format!(
                "couldn't find the pull request: {}",
                out.text
            )));
        }
        let Some((number, repo)) = pr_from_url(&out.text) else {
            return Err(refused(format!("unexpected pull request URL {}", out.text)));
        };
        let mut resolved = a.clone();
        resolved.insert("pr".into(), Value::String(number));
        resolved.insert("repo".into(), Value::String(repo));
        Ok(resolved)
    }

    /// A REST call of a stacked merge's: its answer (null for none), or why it failed.
    async fn api(
        &self,
        host: Option<&str>,
        args: &[String],
        a: &ToolArgs,
        r: &GhRun,
    ) -> Result<Result<Value, String>, GhRefused> {
        let mut all = vec!["api".to_owned()];
        if let Some(h) = host {
            all.push("--hostname".into());
            all.push(h.to_owned());
        }
        all.extend(args.iter().cloned());
        let c = Command {
            program: Program::Gh,
            args: all,
            ok_codes: vec![0],
            repo: None,
        };
        let out = self.exec(&c, a, r).await?;
        if out.failed {
            return Ok(Err(out.text));
        }
        if js::js_trim(&out.text).is_empty() || out.text == "Done." {
            return Ok(Ok(Value::Null));
        }
        Ok(huntaway_protocol::json_text::from_str::<Value>(&out.text)
            .map_err(|_| format!("unexpected answer from GitHub: {}", out.text)))
    }

    /// pr_merge of a pull request in a stack on GitHub (HA-336), which GitHub's legacy merge refuses: with its
    /// merge-async API, waiting for the result. Those below it in its stack are merged first. None for one that isn't
    /// in a stack.
    async fn merge_stacked(&self, a: &ToolArgs, r: &GhRun) -> Result<Option<GhOutput>, GhRefused> {
        let repo = a.get("repo").and_then(Value::as_str).unwrap_or("");
        let number = a.get("pr").and_then(Value::as_str).unwrap_or("").to_owned();
        let parts: Vec<&str> = repo.split('/').collect();
        let host = (parts.len() == 3).then(|| parts[0]);
        let path = format!("repos/{}", parts[parts.len().saturating_sub(2)..].join("/"));
        let pr = self
            .api(host, &[format!("{path}/pulls/{number}")], a, r)
            .await?;
        // `{stack?: null | {number: Finite}}`, read leniently.
        let stack = match &pr {
            Ok(Value::Object(o)) => match o.get("stack") {
                Some(Value::Object(s)) => s.get("number").and_then(Value::as_number).cloned(),
                _ => None,
            },
            _ => None,
        };
        // Unreadable: the legacy merge says what's wrong.
        let Some(stack) = stack else {
            return Ok(None);
        };
        let stack = js::number(&stack);
        if a.get("auto") == Some(&Value::Bool(true)) {
            return Ok(Some(done(
                format!(
                    "#{number} is in a stack on GitHub (#{stack}), and GitHub doesn't auto-merge those yet: merge it once its checks pass"
                ),
                true,
            )));
        }
        let whole = match self
            .api(host, &[format!("{path}/stacks/{stack}")], a, r)
            .await?
        {
            Ok(v) => v,
            Err(e) => {
                return Ok(Some(done(
                    format!("couldn't read #{number}'s stack on GitHub (#{stack}): {e}"),
                    true,
                )));
            }
        };
        let prs: Vec<&Map<String, Value>> = match whole.get("pull_requests") {
            Some(Value::Array(list)) if list.iter().all(Value::is_object) => {
                list.iter().filter_map(Value::as_object).collect()
            }
            _ => vec![],
        };
        let at = prs
            .iter()
            .position(|p| js_string(p.get("number")) == number)
            .unwrap_or(0);
        let open_below: Vec<&&Map<String, Value>> = prs[..at]
            .iter()
            .filter(|p| p.get("merged_at").is_none_or(Value::is_null))
            .collect();
        if !open_below.is_empty() {
            let which = open_below
                .iter()
                .map(|p| format!("#{}", js_string(p.get("number"))))
                .collect::<Vec<_>>()
                .join(", ");
            let one = open_below.len() == 1;
            return Ok(Some(done(
                format!(
                    "{which}, below #{number} in its stack on GitHub, {} merged yet, and GitHub would merge {} with it: merge {} first",
                    if one { "isn't" } else { "aren't" },
                    if one { "it" } else { "them" },
                    if one { "that" } else { "those" },
                ),
                true,
            )));
        }
        let method = a.get("method").and_then(Value::as_str).unwrap_or("merge");
        let sent = self
            .api(
                host,
                &[
                    "-X".into(),
                    "PUT".into(),
                    format!("{path}/pulls/{number}/merge-async"),
                    "-f".into(),
                    format!("merge_method={method}"),
                ],
                a,
                r,
            )
            .await?;
        let mut res = match sent {
            Ok(v) => v,
            Err(e) => {
                return Ok(Some(done(
                    format!(
                        "GitHub didn't take the merge of #{number} (in a stack there, #{stack}): {e}"
                    ),
                    true,
                )));
            }
        };
        // Without an id to look it up by, its answer is the last word.
        let polled = detail_of(&res, "uuid")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let poll = *self.merge_poll.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = tokio::time::Instant::now() + poll.for_;
        while let Some(polled) = &polled {
            if status_of(&res).and_then(Value::as_str) != Some("pending") {
                break;
            }
            if tokio::time::Instant::now() > deadline {
                return Ok(Some(done(
                    format!(
                        "#{number}'s merge (in a stack on GitHub, #{stack}) is still pending: look at it again later"
                    ),
                    true,
                )));
            }
            tokio::time::sleep(poll.every).await;
            match self
                .api(
                    host,
                    &[format!("{path}/pulls/{number}/merge-async/{polled}")],
                    a,
                    r,
                )
                .await?
            {
                Ok(v) => res = v,
                Err(e) => {
                    return Ok(Some(done(
                        format!("couldn't read how #{number}'s merge went: {e}"),
                        true,
                    )));
                }
            }
        }
        let kept = if a.get("delete_branch") == Some(&Value::Bool(true)) {
            " Its branch was kept: GitHub retargets the pull requests stacked on it."
        } else {
            ""
        };
        match status_of(&res).and_then(Value::as_str) {
            Some("merged") => Ok(Some(done(
                format!(
                    "Merged #{number} (in a stack on GitHub, #{stack}, with its merge-async API).{kept}"
                ),
                false,
            ))),
            Some("enqueued") => Ok(Some(done(
                format!(
                    "#{number} (in a stack on GitHub, #{stack}) was added to the merge queue.{kept}"
                ),
                false,
            ))),
            _ => {
                let message = match detail_of(&res, "message") {
                    Some(Value::String(m)) => m.clone(),
                    _ => js::stringify(&res),
                };
                Ok(Some(done(
                    format!(
                        "GitHub couldn't merge #{number} (in a stack there, #{stack}): {message}"
                    ),
                    true,
                )))
            }
        }
    }

    /// A gh tool's call (`tool` with its arguments) for run `r`: its output, and whether it failed.
    pub async fn run(&self, tool: &str, a: &ToolArgs, r: &GhRun) -> Result<GhOutput, GhRefused> {
        if merges(tool, a, &js::stringify(&Value::Object(a.clone())))
            && let Some(why) = (r.merge_gate)().await
        {
            return Ok(done(why, true));
        }
        let args = if tool == "pr_merge" {
            self.resolve_pr(a, r).await?
        } else {
            a.clone()
        };
        if tool == "pr_merge"
            && let Some(stacked) = self.merge_stacked(&args, r).await?
        {
            return Ok(stacked);
        }
        let c = command(tool, &args).map_err(refused)?;
        self.exec(&c, &args, r).await
    }

    /// gh as the board runs it for itself (pull requests' state, merges, stacks), as `options.account`. A non-zero
    /// exit is a result.
    pub async fn gh(
        &self,
        args: &[String],
        options: &GhCallOptions,
    ) -> Result<GhResult, GhRefused> {
        let mut env = self.env_with(fixed());
        let mut _held = None;
        if let Some(name) = &options.account {
            let a = account_of(name)?;
            let tok = self.token(&a).await?;
            let (held, more) = self.account_config(&a, &tok)?;
            _held = Some(held);
            env = over(env, more);
        }
        let extra: Env = options
            .env
            .iter()
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect();
        let mut env = if options.plain {
            over(env, extra)
        } else {
            no_repo_commands(&over(env, extra))
        };
        env.insert("GH_REPO".to_owned(), options.repo.clone());
        let timeout = options.timeout.unwrap_or(Duration::from_secs(60));
        let out = execute(
            &self.config.gh_bin,
            args,
            options.cwd.as_deref(),
            &env,
            timeout,
        )
        .await
        .map_err(|e| refused(format!("couldn't run gh: {e}")))?;
        let Some(out) = out else {
            return Err(refused(format!(
                "gh {} timed out after {}",
                args.iter().take(2).cloned().collect::<Vec<_>>().join(" "),
                format_duration(timeout)
            )));
        };
        Ok(GhResult {
            code: out.code,
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    /// The real gh a wait's shim runs: `gh_bin` as given if it's a path, else the first on PATH that isn't the shim.
    fn real_gh(&self) -> Result<String, GhRefused> {
        let bin = &self.config.gh_bin;
        if bin.contains('/') {
            return Ok(bin.clone());
        }
        let shim = self.shim_dir();
        for d in self.config.path.split(':') {
            if d.is_empty() || Path::new(d) == shim {
                continue;
            }
            let candidate = format!("{d}/{bin}");
            if std::fs::metadata(&candidate).is_ok_and(|m| m.is_file()) {
                return Ok(candidate);
            }
        }
        Err(refused("gh isn't installed"))
    }

    /// `<data dir>/gh-shim/gh`, written aside and renamed when it isn't the script already.
    fn write_shim(&self, exe: &str) -> Result<(), GhRefused> {
        let dir = self.shim_dir();
        let shim = dir.join("gh");
        let script = shim_script(exe);
        if std::fs::read_to_string(&shim).is_ok_and(|s| s == script) {
            return Ok(());
        }
        let tmp = dir.join(format!(".gh-{}", uuid::Uuid::new_v4()));
        (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&dir)?;
            // Not written by this process: a child forked meanwhile would hold it open, and running it fail.
            huntaway_platform::proc::write_executable(&tmp, &script)?;
            std::fs::rename(&tmp, &shim)
        })()
        .map_err(|e| refused(format!("couldn't write {}: {e}", shim.display())))
    }

    /// What a wait's command's environment gets for its gh to act as `account` (none: nothing): `gh` on its PATH is
    /// a script that runs `huntaway gh-run`, which checks each call as the gh tools do and runs gh with the token.
    /// Fails when the account isn't signed in to gh, so the command doesn't run as another one.
    pub async fn shell_env(&self, name: Option<&str>) -> Result<Vec<(String, String)>, GhRefused> {
        let Some(name) = name else {
            return Ok(vec![]);
        };
        let a = account_of(name)?;
        // It doesn't run as another account when this one isn't signed in.
        self.token(&a).await?;
        let real = self.real_gh()?;
        let Some(exe) = &self.config.exe else {
            return Err(refused(
                "gh can't be given to the command as the GitHub account: this server wasn't started by bin/huntaway",
            ));
        };
        self.write_shim(exe)?;
        let shim = self.shim_dir().to_string_lossy().into_owned();
        let mut path = vec![shim.clone()];
        path.extend(
            self.config
                .path
                .split(':')
                .filter(|d| *d != shim && !d.is_empty())
                .map(str::to_owned),
        );
        Ok(vec![
            ("PATH".into(), path.join(":")),
            (ACCOUNT_ENV.into(), account_name(&a)),
            (GH_BIN_ENV.into(), real),
            (
                GH_CONFIG_ROOT_ENV.into(),
                self.config_root().to_string_lossy().into_owned(),
            ),
        ])
    }

    /// `GitHubAccess.fetchEnv`: the environment for an HTTPS fetch from `remote_url` in `cwd` as `account`.
    pub async fn fetch_env(&self, cwd: &str, name: Option<&str>, remote_url: &str) -> Env {
        let a = name.and_then(parse_account);
        let url = js::js_trim(remote_url);
        let Some(a) = a else { return Env::new() };
        if !url.to_ascii_lowercase().starts_with("https://")
            || url_host(url).as_deref() != Some(&a.host)
        {
            return Env::new();
        }
        let key = format!("credential.https://{}.helper", a.host);
        // No helper at all: the fetch fails rather than go as another login.
        let mut none_settings = self.header_resets(cwd).await;
        none_settings.push(format!("{key}="));
        let none = with_git_config(&Env::new(), &none_settings);
        if let Some(elsewhere) = check_git_urls(&a, &[url]) {
            tracing::warn!(
                module = "github",
                "a fetch from {url} as {} gets no credentials: {elsewhere}",
                account_name(&a)
            );
            return none;
        }
        let tok = match self.token(&a).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(
                    module = "github",
                    "a fetch from {url} gets no credentials: {}",
                    e.message
                );
                return none;
            }
        };
        let mut settings = self.header_resets(cwd).await;
        settings.extend(git_credential_config(&a));
        let mut env = with_git_config(&Env::new(), &settings);
        env.insert(GIT_TOKEN_ENV.to_owned(), Some(tok));
        env
    }
}

/// An account as a profile or project names it, or why gh can't act as it.
pub fn account_of(name: &str) -> Result<GhAccount, GhRefused> {
    parse_account(name)
        .ok_or_else(|| refused(format!("the GitHub account {name} isn't one gh can use")))
}
