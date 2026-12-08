//! Stopping what a task's agent left running (apps/server/src/tasks/Leftovers.ts; HA-186, HE-68): test servers it
//! started with `scripts/test-server.sh` (or by hand), the ia-shim runs those servers started, and their agents; and
//! other programs run from the task's temp folder or naming it. Test servers keep their data in the task's temp folder
//! (`TaskTmp`) and run its worktree's build, so once the folder or the worktree goes they would run on with nothing left
//! of them, holding memory and a port.
//!
//! A process is a task's when it is one of this user's and:
//! - a server (`… huntaway serve`, `… main.ts serve`, with a `--data-dir`) whose data dir is in the task's temp folder,
//!   or whose executable, script or working directory is in the task's worktree (and whose data dir isn't another
//!   task's temp folder);
//! - an ia-shim whose run folder is in one of those servers' data dirs or in the temp folder, or whose executable is in
//!   the worktree; or the agent under one of those shims, with its process group;
//! - or started by one of those servers;
//! - or any other program whose executable is in the task's temp folder or whose command line names a path in it, with
//!   what it started, if an agent may have started it ([`agent_may_have_started`]: its environment names a task, is
//!   wiped, as Chromium leaves it, or couldn't be read).
//!
//! Never the board itself or what runs its own agents: not this process or its parents, no server on the board's data
//! dir, and no shim with a run in the board's `runs` folder. Processes are found by what `/proc` says of them, or `ps`
//! and `lsof` where there is no `/proc` (macOS), and stopped by pid: TERM, then KILL if they are still there after
//! [`GRACE`], and still the same process (by when they started). Without `/proc` environments can't be read, so none of
//! the other programs is taken there.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use huntaway_platform::proc::{Proc, RunOptions};
use regex::Regex;

/// How long a process has to stop after TERM before it is killed.
pub const GRACE: Duration = Duration::from_millis(5000);

/// The variable naming the task in its agents' environment (`dev_servers::proc::TASK_ENV`).
const TASK_ENV: &str = "HUNTAWAY_TASK_ID";

/// A process, as `/proc` or `ps` tells of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftoverProc {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub uid: u32,
    /// When it started, as `/proc/<pid>/stat`'s field 22 or `ps -o lstart` tells it: with the pid, which process this is.
    pub start: String,
    /// Its arguments, where they are known one by one (`/proc`); None with `ps`, which only gives the command line.
    pub argv: Option<Vec<String>>,
    /// Its command line, its arguments joined with spaces.
    pub cmd: String,
    /// Its executable (`/proc/<pid>/exe`), if it can be read.
    pub exe: Option<String>,
}

/// What belongs to a task, and what must be left alone.
#[derive(Debug, Clone, Default)]
pub struct LeftoverScope {
    /// The task's temp folder, as the board names it and by its real path; none to go by the worktrees alone.
    pub tmp: Vec<String>,
    /// The task's worktrees.
    pub worktrees: Vec<String>,
    /// The board's data dir: its server and its runs' shims are never stopped.
    pub data_dir: String,
    /// The folder all of the board's tasks' temp folders are in: a server whose data dir is in another task's isn't
    /// this task's.
    pub tmp_root: Option<String>,
}

// ---- pure ---------------------------------------------------------------------------------------------------------

/// `p` without doubled or trailing slashes.
pub fn trim_path(p: &str) -> String {
    let mut s = String::with_capacity(p.len());
    for c in p.chars() {
        if c == '/' && s.ends_with('/') {
            continue;
        }
        s.push(c);
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

/// Whether path `p` is `base` or inside it, for any of `bases` (by whole components).
pub fn within<S: AsRef<str>>(p: &str, bases: &[S]) -> bool {
    let a = trim_path(p);
    bases.iter().any(|b| {
        let b = b.as_ref();
        a == b
            || a.starts_with(&if b == "/" {
                "/".to_owned()
            } else {
                format!("{b}/")
            })
    })
}

/// Whether the joined command line `cmd` names a path in one of `bases`.
fn names<S: AsRef<str>>(cmd: &str, bases: &[S]) -> bool {
    bases.iter().any(|b| {
        let b = b.as_ref();
        cmd.starts_with(&format!("{b}/"))
            || cmd.contains(&format!(" {b}/"))
            || cmd.contains(&format!("={b}/"))
    })
}

fn base_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn words_of(p: &LeftoverProc) -> Vec<String> {
    match &p.argv {
        Some(a) => a.clone(),
        None => p.cmd.split(' ').map(str::to_owned).collect(),
    }
}

/// The words of `p`'s command line up to `serve`, if it's a huntaway server (`…/huntaway serve`, `…/main.ts serve`)
/// with a `--data-dir`.
pub fn server_words(p: &LeftoverProc) -> Option<Vec<String>> {
    let words = words_of(p);
    let i = words.iter().position(|w| w == "serve")?;
    if i < 1 {
        return None;
    }
    let named = words[..i].iter().any(|w| {
        matches!(
            base_name(w),
            "huntaway" | "issue-agent" | "main.js" | "main.ts"
        )
    });
    if !named {
        return None;
    }
    if !words[i + 1..]
        .iter()
        .any(|w| w == "--data-dir" || w.starts_with("--data-dir="))
    {
        return None;
    }
    Some(words[..i].to_vec())
}

/// A server's `--data-dir` as it was given (relative or not).
fn given_data_dir(p: &LeftoverProc) -> Option<String> {
    if let Some(argv) = &p.argv {
        let i = argv
            .iter()
            .position(|w| w == "--data-dir" || w.starts_with("--data-dir="))?;
        let w = &argv[i];
        return match w.strip_prefix("--data-dir=") {
            Some(rest) => Some(rest.to_owned()),
            None => argv.get(i + 1).cloned(),
        };
    }
    // ` --data-dir[= ](.+?)(?= --?[A-Za-z]|$)`: up to the next option.
    let at = p.cmd.find(" --data-dir")?;
    let rest = &p.cmd[at + " --data-dir".len()..];
    let rest = rest.strip_prefix(['=', ' '])?;
    let chars: Vec<(usize, char)> = rest.char_indices().collect();
    for (n, (i, _)) in chars.iter().enumerate().skip(1) {
        let tail = &rest[*i..];
        let option = |prefix: &str| {
            tail.strip_prefix(prefix)
                .and_then(|t| t.chars().next())
                .is_some_and(|c| c.is_ascii_alphabetic())
        };
        if option(" -") || option(" --") {
            return Some(rest[..chars[n].0].to_owned());
        }
    }
    (!rest.is_empty()).then(|| rest.to_owned())
}

/// An ia-shim's executable and run folder (`…/ia-shim <run dir> -- <agent…>`).
pub fn shim_of(p: &LeftoverProc) -> Option<(String, String)> {
    if let Some(argv) = &p.argv {
        let i = argv.iter().position(|w| base_name(w) == "ia-shim")?;
        let exe = argv.get(i)?;
        let run = argv.get(i + 1)?;
        return (i < 2 && !run.is_empty()).then(|| (exe.clone(), run.clone()));
    }
    static SHIM: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = SHIM.get_or_init(|| Regex::new(r"^(.*?/?ia-shim) (.+?) -- ").expect("the regex"));
    let m = re.captures(&p.cmd)?;
    Some((m[1].to_owned(), m[2].to_owned()))
}

/// `pid`'s ancestors' pids, by the parents in `by_pid`.
fn ancestors(pid: i32, by_pid: &HashMap<i32, &LeftoverProc>) -> HashSet<i32> {
    let mut out = HashSet::new();
    let mut p = by_pid.get(&pid).copied();
    while let Some(q) = p {
        if out.contains(&q.ppid) || q.ppid <= 1 {
            break;
        }
        out.insert(q.ppid);
        p = by_pid.get(&q.ppid).copied();
    }
    out
}

/// Whether a process with environment `environ` (`/proc/<pid>/environ`, None if reading it failed) may have been
/// started by an agent: its environment names a task, or isn't intact (no `HOME` or `PATH`, as Chromium leaves it), or
/// is unknown. One with an intact environment without `HUNTAWAY_TASK_ID` was started by the user.
pub fn agent_may_have_started(environ: Option<&str>) -> bool {
    let Some(environ) = environ else { return true };
    let vars: Vec<&str> = environ.split('\0').collect();
    if vars
        .iter()
        .any(|kv| kv.starts_with(&format!("{TASK_ENV}=")))
    {
        return true;
    }
    !vars
        .iter()
        .any(|kv| kv.starts_with("HOME=") || kv.starts_with("PATH="))
}

/// The task folders (named as `TaskTmp` names them: 12 hex digits) in `roots` that processes in `procs` name, or run
/// from.
pub fn folders_in<S: AsRef<str>>(procs: &[LeftoverProc], roots: &[S]) -> HashSet<String> {
    let mut out = HashSet::new();
    for p in procs {
        for r in roots {
            let prefix = format!("{}/", r.as_ref());
            for text in [p.cmd.as_str(), p.exe.as_deref().unwrap_or("")] {
                let mut from = 0;
                while let Some(at) = text[from..].find(&prefix) {
                    let start = from + at + prefix.len();
                    let name = text.get(start..start + 12);
                    let after = text[start..].chars().nth(12);
                    if let Some(name) = name
                        && name.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
                        && matches!(after, None | Some('/') | Some(' '))
                    {
                        out.insert(name.to_owned());
                        from = start + 12;
                    } else {
                        from = start;
                    }
                }
            }
        }
    }
    out
}

/// `p` resolved against `base` (Node's `path.resolve(base, p)`): absolute, without `.`, `..` or doubled slashes.
pub fn resolve(base: &str, p: &str) -> String {
    let joined = if p.starts_with('/') {
        PathBuf::from(p)
    } else {
        Path::new(base).join(p)
    };
    let mut out: Vec<String> = vec![];
    for c in joined.components() {
        match c {
            Component::Normal(n) => out.push(n.to_string_lossy().into_owned()),
            Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    format!("/{}", out.join("/"))
}

/// The processes of user `uid` in `ps -o pid=,ppid=,pgid=,uid=,lstart=,command=`'s output (`parsePs`). Its fixed-width
/// `lstart` (`Thu Nov  5 10:00:00 2026`) comes before the command line, which may hold anything.
pub fn parse_ps(stdout: &str, uid: u32) -> Vec<LeftoverProc> {
    static LINE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = LINE.get_or_init(|| {
        Regex::new(concat!(
            r"^\s*([0-9]+)\s+([0-9]+)\s+([0-9]+)\s+([0-9]+)\s+",
            r"(\S{3} \S{3} [ 0-9][0-9] [0-9]{2}:[0-9]{2}:[0-9]{2} [0-9]{4})\s(.*)$"
        ))
        .expect("the regex")
    });
    stdout
        .split('\n')
        .filter_map(|line| {
            let m = re.captures(line)?;
            let of = m[4].parse::<u32>().ok().filter(|u| *u == uid)?;
            Some(LeftoverProc {
                pid: m[1].parse().ok()?,
                ppid: m[2].parse().ok()?,
                pgid: m[3].parse().ok()?,
                uid: of,
                start: m[5].to_owned(),
                argv: None,
                cmd: m[6].trim().to_owned(),
                exe: None,
            })
        })
        .collect()
}

/// The folder in `lsof -a -p <pid> -d cwd -Fn`'s output: its first name (`n`) line.
pub fn parse_lsof_cwd(stdout: &str) -> Option<String> {
    stdout
        .split('\n')
        .find_map(|l| l.strip_prefix('n'))
        .map(str::to_owned)
}

// ---- /proc ----------------------------------------------------------------------------------------------------------

/// The text of a file, None if it can't be read.
fn read_text(path: &str) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn read_link(path: &str) -> Option<String> {
    std::fs::read_link(path)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// The effective user id of this process.
fn euid() -> u32 {
    // SAFETY: geteuid(2) can't fail.
    unsafe { libc::geteuid() }
}

/// One process from `/proc`, or None if it's gone or isn't this user's (or is a kernel thread or a zombie).
pub fn read_proc(pid: i32) -> Option<LeftoverProc> {
    use std::os::unix::fs::MetadataExt;
    let d = format!("/proc/{pid}");
    let me = euid();
    if std::fs::metadata(&d).ok()?.uid() != me {
        return None;
    }
    let stat = read_text(&format!("{d}/stat"))?;
    // `pid (comm) state ppid pgrp …`: comm may hold spaces and parentheses, so fields are counted from the last ')'.
    let f: Vec<&str> = stat
        .get(stat.rfind(')')? + 2..)
        .unwrap_or("")
        .split(' ')
        .collect();
    let raw = std::fs::read(format!("{d}/cmdline")).ok()?;
    if raw.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(&raw);
    let text = text.strip_suffix('\0').unwrap_or(&text);
    let argv: Vec<String> = text.split('\0').map(str::to_owned).collect();
    let exe = read_link(&format!("{d}/exe"))
        .map(|e| e.strip_suffix(" (deleted)").map(str::to_owned).unwrap_or(e));
    let num = |i: usize| f.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
    Some(LeftoverProc {
        pid,
        ppid: num(1),
        pgid: num(2),
        uid: me,
        start: f.get(19).copied().unwrap_or("").to_owned(),
        cmd: argv.join(" "),
        argv: Some(argv),
        exe,
    })
}

/// The pids in `/proc`, in order.
pub fn proc_pids() -> Vec<i32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    let mut pids: Vec<i32> = dir
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    pids.sort_unstable();
    pids
}

/// `kill(2)`, ignoring failures (a process that has gone, or isn't ours).
pub fn signal(pid: i32, sig: i32) {
    // SAFETY: kill(2) with any pid and signal is safe; a failure is ignored.
    unsafe {
        libc::kill(pid, sig);
    }
}

/// This user's processes from `ps`.
async fn list_ps() -> Result<Vec<LeftoverProc>, String> {
    let options = RunOptions {
        env: vec![("LC_ALL".into(), Some("C".into()))],
        timeout: Some(Duration::from_secs(20)),
        ..RunOptions::default()
    };
    let fields = "pid=,ppid=,pgid=,uid=,lstart=,command=";
    let o = Proc::new()
        .run("ps", &["-axww", "-o", fields], options)
        .await
        .map_err(|e| e.to_string())?;
    if o.code != 0 {
        let why = o.stderr.trim();
        return Err(if why.is_empty() {
            format!("ps: exit {}", o.code)
        } else {
            format!("ps: {why}")
        });
    }
    Ok(parse_ps(&o.stdout, euid()))
}

/// What finds and stops a task's leftovers (`Leftovers`). It keeps nothing.
#[derive(Debug, Clone)]
pub struct Leftovers {
    /// Whether `/proc` is read (Linux), or `ps` and `lsof` are run.
    proc_fs: bool,
}

impl Default for Leftovers {
    fn default() -> Leftovers {
        Leftovers::new()
    }
}

impl Leftovers {
    pub fn new() -> Leftovers {
        Leftovers {
            proc_fs: cfg!(target_os = "linux"),
        }
    }

    /// As where there is no `/proc` (macOS): for tests on Linux, whose `ps` and `lsof` say the same.
    pub fn with_ps() -> Leftovers {
        Leftovers { proc_fs: false }
    }

    /// All of this user's processes; None (logged) if they can't be listed.
    pub async fn list(&self) -> Option<Vec<LeftoverProc>> {
        if !self.proc_fs {
            return list_ps()
                .await
                .inspect_err(|e| tracing::warn!(module = "tasks", "listing processes: {e}"))
                .ok();
        }
        if std::fs::read_dir("/proc").is_err() {
            tracing::warn!(module = "tasks", "listing processes: /proc can't be read");
            return None;
        }
        Some(proc_pids().into_iter().filter_map(read_proc).collect())
    }

    /// `pid`'s working directory: `/proc/<pid>/cwd`, or `lsof`'s without `/proc`.
    async fn read_cwd(&self, pid: i32) -> Option<String> {
        if self.proc_fs {
            return read_link(&format!("/proc/{pid}/cwd"));
        }
        let options = RunOptions {
            timeout: Some(Duration::from_secs(10)),
            ..RunOptions::default()
        };
        let pid = pid.to_string();
        let o = Proc::new()
            .run("lsof", &["-a", "-p", &pid, "-d", "cwd", "-Fn"], options)
            .await
            .ok()?;
        parse_lsof_cwd(&o.stdout)
    }

    /// A path and, if it resolves to another, its real path: a process may name a folder either way.
    pub fn variants(&self, p: &str) -> Vec<String> {
        let mut out = vec![trim_path(p)];
        if let Ok(real) = std::fs::canonicalize(p) {
            let real = trim_path(&real.to_string_lossy());
            if !out.contains(&real) {
                out.push(real);
            }
        }
        out
    }

    fn all_variants(&self, ps: &[String]) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for p in ps {
            for v in self.variants(p) {
                if !out.contains(&v) {
                    out.push(v);
                }
            }
        }
        out
    }

    /// The processes of `procs` that belong to the task `scope` describes (see the top of this file), servers first.
    pub async fn find(&self, procs: &[LeftoverProc], s: &LeftoverScope) -> Vec<LeftoverProc> {
        let tmp = self.all_variants(&s.tmp);
        let wts = self.all_variants(&s.worktrees);
        let board = self.variants(&s.data_dir);
        let board_runs: Vec<String> = board.iter().map(|d| format!("{d}/runs")).collect();
        let roots = match &s.tmp_root {
            Some(r) => self.variants(r),
            None => vec![],
        };
        let by_pid: HashMap<i32, &LeftoverProc> = procs.iter().map(|p| (p.pid, p)).collect();
        // Never this server, or what started it.
        let me = std::process::id() as i32;
        let mut keep = ancestors(me, &by_pid);
        keep.insert(me);
        let candidates: Vec<&LeftoverProc> =
            procs.iter().filter(|p| !keep.contains(&p.pid)).collect();

        let mut servers: Vec<&LeftoverProc> = vec![];
        let mut data_dirs: Vec<String> = vec![];
        for p in &candidates {
            let Some(words) = server_words(p) else {
                continue;
            };
            let Some(given) = given_data_dir(p).filter(|g| !g.is_empty()) else {
                continue;
            };
            // Its working directory, read once, when it's needed.
            let mut cwd: Option<Option<String>> = None;
            let d = if given.starts_with('/') {
                trim_path(&given)
            } else {
                match cwd.insert(self.read_cwd(p.pid).await) {
                    Some(c) => resolve(c, &given),
                    None => continue,
                }
            };
            let dv = self.variants(&d);
            if dv.iter().any(|v| board.contains(v)) {
                continue;
            }
            let mut ours = !tmp.is_empty() && within(&d, &tmp);
            // Started from the worktree, with its data somewhere other than another task's temp folder.
            if !ours && !wts.is_empty() && !(!roots.is_empty() && within(&d, &roots)) {
                let c = match cwd {
                    Some(c) => c,
                    None => self.read_cwd(p.pid).await,
                };
                let exe_in = p.exe.as_deref().is_some_and(|e| within(e, &wts))
                    || words.iter().any(|w| {
                        let full = match &c {
                            Some(c) if !w.starts_with('/') => resolve(c, w),
                            _ => w.clone(),
                        };
                        within(&full, &wts)
                    });
                ours = exe_in
                    || names(&words.join(" "), &wts)
                    || c.as_deref().is_some_and(|c| within(c, &wts));
            }
            if ours {
                servers.push(p);
                data_dirs.extend(dv);
            }
        }

        let mut shims: Vec<&LeftoverProc> = vec![];
        for p in &candidates {
            let Some((exe, run)) = shim_of(p) else {
                continue;
            };
            if within(&run, &board_runs) {
                continue;
            }
            // One of the worktree's builds, running a run that isn't another task's.
            let built = !wts.is_empty()
                && (within(&exe, &wts) || p.exe.as_deref().is_some_and(|e| within(e, &wts)))
                && !(!roots.is_empty() && within(&run, &roots));
            if within(&run, &data_dirs) || (!tmp.is_empty() && within(&run, &tmp)) || built {
                shims.push(p);
            }
        }

        // What the servers started, and the shims' agents with their process groups.
        let picked: HashSet<i32> = servers.iter().chain(&shims).map(|p| p.pid).collect();
        let shim_pids: HashSet<i32> = shims.iter().map(|p| p.pid).collect();
        let mut agents = HashSet::new();
        for p in &candidates {
            if picked.contains(&p.ppid) && shim_pids.contains(&p.ppid) {
                agents.insert(if p.pgid == p.pid { p.pgid } else { p.pid });
            }
        }
        let mut under: Vec<&LeftoverProc> = vec![];
        for p in &candidates {
            if picked.contains(&p.pid) {
                continue;
            }
            let up = ancestors(p.pid, &by_pid);
            let from_server = servers.iter().any(|sv| up.contains(&sv.pid));
            let from_agent =
                agents.contains(&p.pgid) || shims.iter().any(|sh| up.contains(&sh.pid));
            if from_server || from_agent {
                under.push(p);
            }
        }

        let collect = |groups: &[&[&LeftoverProc]]| -> Vec<LeftoverProc> {
            groups
                .iter()
                .flat_map(|g| g.iter().map(|p| (*p).clone()))
                .collect()
        };
        // Other programs run from the temp folder or naming it, and what they started; never under a server or shim
        // that isn't the task's. Only where environments can be read (Linux).
        if tmp.is_empty() || !self.proc_fs {
            return collect(&[&servers, &under, &shims]);
        }
        let mut taken = picked.clone();
        taken.extend(under.iter().map(|p| p.pid));
        let others: HashSet<i32> = candidates
            .iter()
            .filter(|p| {
                !picked.contains(&p.pid) && (server_words(p).is_some() || shim_of(p).is_some())
            })
            .map(|p| p.pid)
            .collect();
        let free: Vec<&LeftoverProc> = candidates
            .iter()
            .copied()
            .filter(|p| {
                !taken.contains(&p.pid)
                    && !others.contains(&p.pid)
                    && !ancestors(p.pid, &by_pid).iter().any(|a| others.contains(a))
            })
            .collect();
        let programs: HashSet<i32> = free
            .iter()
            .filter(|p| p.exe.as_deref().is_some_and(|e| within(e, &tmp)) || names(&p.cmd, &tmp))
            .filter(|p| {
                agent_may_have_started(read_text(&format!("/proc/{}/environ", p.pid)).as_deref())
            })
            .map(|p| p.pid)
            .collect();
        let from_programs: Vec<&LeftoverProc> = free
            .iter()
            .copied()
            .filter(|p| {
                programs.contains(&p.pid)
                    || ancestors(p.pid, &by_pid)
                        .iter()
                        .any(|a| programs.contains(a))
            })
            .collect();
        collect(&[&servers, &under, &from_programs, &shims])
    }

    /// Those of `procs` that are still running as the same processes (not new ones given their pids).
    async fn running(&self, procs: &[LeftoverProc]) -> Vec<LeftoverProc> {
        let listed = match self.proc_fs {
            true => None,
            false => Some(list_ps().await.unwrap_or_default()),
        };
        let start = |pid: i32| match &listed {
            None => read_proc(pid).map(|now| now.start),
            Some(all) => all.iter().find(|q| q.pid == pid).map(|q| q.start.clone()),
        };
        procs
            .iter()
            .filter(|p| start(p.pid).as_ref() == Some(&p.start))
            .cloned()
            .collect()
    }

    /// Stop `procs` by pid: TERM, then KILL those still there after `grace` that are still the same processes.
    pub async fn stop(&self, procs: &[LeftoverProc], grace: Duration) {
        for p in procs {
            signal(p.pid, libc::SIGTERM);
        }
        let since = tokio::time::Instant::now();
        let mut left = procs.to_vec();
        loop {
            left = self.running(&left).await;
            if left.is_empty() {
                return;
            }
            if since.elapsed() >= grace {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        for p in &left {
            signal(p.pid, libc::SIGKILL);
        }
    }

    /// Stop the processes that belong to the task `scope` describes, of `procs` (else all of them, listed now), and
    /// return them. `what` says why, in the log.
    pub async fn stop_task(
        &self,
        scope: &LeftoverScope,
        what: &str,
        procs: Option<Vec<LeftoverProc>>,
    ) -> Vec<LeftoverProc> {
        let all = match procs {
            Some(all) => all,
            None => match self.list().await {
                Some(all) => all,
                None => return vec![],
            },
        };
        let found = self.find(&all, scope).await;
        if found.is_empty() {
            return found;
        }
        for p in &found {
            let cmd: String = p.cmd.chars().take(300).collect();
            tracing::info!(
                module = "tasks",
                "{what}: stopping pid {}, left running by the task: {cmd}",
                p.pid
            );
        }
        self.stop(&found, GRACE).await;
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(argv: Option<&[&str]>, cmd: &str) -> LeftoverProc {
        LeftoverProc {
            pid: 5,
            ppid: 1,
            pgid: 5,
            uid: 1000,
            start: "1".into(),
            argv: argv.map(|a| a.iter().map(|s| (*s).to_owned()).collect()),
            cmd: cmd.into(),
            exe: None,
        }
    }

    #[test]
    fn paths() {
        assert_eq!(trim_path("/a//b/"), "/a/b");
        assert_eq!(trim_path("/"), "/");
        assert!(within("/a/b/c", &["/a/b"]));
        assert!(within("/a/b", &["/a/b"]));
        assert!(!within("/a/bc", &["/a/b"]));
        assert!(within("/x", &["/"]));
        assert_eq!(resolve("/w/t", "../d/./e"), "/w/d/e");
        assert_eq!(resolve("/w", "/abs//x/"), "/abs/x");
    }

    #[test]
    fn servers_and_shims_by_their_words_or_command_line() {
        let s = proc(
            Some(&[
                "node",
                "/w/server-ts/src/main.js",
                "serve",
                "--data-dir",
                "/d",
            ]),
            "",
        );
        assert_eq!(
            server_words(&s),
            Some(vec![
                "node".to_owned(),
                "/w/server-ts/src/main.js".to_owned()
            ])
        );
        assert_eq!(given_data_dir(&s).as_deref(), Some("/d"));
        assert!(server_words(&proc(Some(&["/opt/huntaway", "serve"]), "")).is_none());
        assert!(server_words(&proc(Some(&["serve", "--data-dir", "/d"]), "")).is_none());
        let ps = proc(None, "/opt/huntaway serve --data-dir /a b/c --name x");
        assert_eq!(given_data_dir(&ps).as_deref(), Some("/a b/c"));
        assert_eq!(
            given_data_dir(&proc(None, "/opt/huntaway serve --data-dir=/d")).as_deref(),
            Some("/d")
        );
        assert_eq!(
            shim_of(&proc(
                Some(&["/x/ia-shim", "/d/runs/r", "--", "claude"]),
                ""
            )),
            Some(("/x/ia-shim".into(), "/d/runs/r".into()))
        );
        assert_eq!(
            shim_of(&proc(None, "/x/ia-shim /d/runs/r -- claude -p")),
            Some(("/x/ia-shim".into(), "/d/runs/r".into()))
        );
        assert!(shim_of(&proc(Some(&["a", "b", "/x/ia-shim", "/r"]), "")).is_none());
    }

    #[test]
    fn reads_what_ps_and_lsof_say() {
        // As macOS's `ps` pads its columns: another user's, the kernel's and a line that isn't a process's are left out.
        let out = "    1     0     1     0 Mon Nov  2 08:00:01 2026     /sbin/launchd\n\
            \x20 812     1   812   501 Thu Nov  5 10:00:00 2026     /w/a b/huntaway serve --data-dir /tmp/x y --name t \n\
            99999   812   812   501 Sat Nov 14 23:59:59 2026     node /w/main.ts serve 1 2 3 4 Thu Nov  5 10:00:00 2026 x\n\
            \x20 900   812   900   502 Thu Nov  5 10:00:00 2026     /w/huntaway serve\n\
            \x20 901   812   900   501 Thu Nov  5 10:00:02 2026     (sh)\n\
            ps: something else\n";
        let found = parse_ps(out, 501);
        let seen: Vec<_> = found
            .iter()
            .map(|p| {
                (
                    p.pid,
                    p.ppid,
                    p.pgid,
                    p.uid,
                    p.start.as_str(),
                    p.cmd.as_str(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (
                    812,
                    1,
                    812,
                    501,
                    "Thu Nov  5 10:00:00 2026",
                    "/w/a b/huntaway serve --data-dir /tmp/x y --name t"
                ),
                (
                    99999,
                    812,
                    812,
                    501,
                    "Sat Nov 14 23:59:59 2026",
                    "node /w/main.ts serve 1 2 3 4 Thu Nov  5 10:00:00 2026 x"
                ),
                (901, 812, 900, 501, "Thu Nov  5 10:00:02 2026", "(sh)"),
            ]
        );
        assert!(found.iter().all(|p| p.argv.is_none() && p.exe.is_none()));
        assert_eq!(given_data_dir(&found[0]).as_deref(), Some("/tmp/x y"));
        assert_eq!(
            parse_lsof_cwd("p812\nfcwd\nn/Users/me/a b\n").as_deref(),
            Some("/Users/me/a b")
        );
        assert_eq!(parse_lsof_cwd(""), None);
    }

    #[test]
    fn agent_may_have_started_goes_by_the_environment() {
        assert!(agent_may_have_started(None), "unknown");
        assert!(agent_may_have_started(Some(&"\0".repeat(64))), "zeroed");
        assert!(
            agent_may_have_started(Some("ess --enable-features=X\0\0\0")),
            "the tail of a command line, as Chromium leaves it"
        );
        assert!(
            agent_may_have_started(Some("HOME=/home/u\0PATH=/usr/bin\0HUNTAWAY_TASK_ID=t\0")),
            "an agent's"
        );
        assert!(
            !agent_may_have_started(Some("HOME=/home/u\0PATH=/usr/bin\0TERM=xterm\0")),
            "the user's"
        );
    }

    #[test]
    fn folders_named_in_the_root() {
        let mut a = proc(
            None,
            "node x --data-dir /t/aaaaaaaaaaaa/ia-test /t/bbbbbbbbbbbb",
        );
        a.exe = Some("/t/cccccccccccc/bin".into());
        let b = proc(None, "/t/dddddddddddd0 /t/eeeeeeeeeeee /t/ABCDEFABCDEF/x");
        let mut found: Vec<String> = folders_in(&[a, b], &["/t"]).into_iter().collect();
        found.sort();
        assert_eq!(
            found,
            [
                "aaaaaaaaaaaa",
                "bbbbbbbbbbbb",
                "cccccccccccc",
                "eeeeeeeeeeee"
            ]
        );
    }
}
