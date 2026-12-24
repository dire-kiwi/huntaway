//! What a task's agent left running (docs/plan/07-runs.md): a server started from its worktree, with its agents, and
//! programs of its temp folder. They are found by what they run and where, and never the board's own.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::platform::proc::{proc, signal};
use crate::platform::text::{head, trim_path};

const GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub group: u32,
    pub start: String,
    /// Its words, where they are known apart.
    pub argv: Option<Vec<String>>,
    pub cmd: String,
    pub exe: Option<String>,
}

/// Where a task's leftovers are looked for.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub tmp: Vec<String>,
    pub worktrees: Vec<String>,
    /// The board's own data folder, whose server and runs aren't leftovers.
    pub data_dir: String,
    /// The folder of all tasks' temp folders.
    pub tmp_roots: Vec<String>,
}

pub fn within(path: &str, bases: &[String]) -> bool {
    let path = trim_path(path);
    bases.iter().any(|b| path == *b || path.starts_with(&if b == "/" { b.clone() } else { format!("{b}/") }))
}
fn names(cmd: &str, bases: &[String]) -> bool {
    bases.iter().any(|b| cmd.starts_with(&format!("{b}/")) || cmd.contains(&format!(" {b}/")) || cmd.contains(&format!("={b}/")))
}
fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
fn resolve(cwd: &str, path: &str) -> String {
    let mut out = PathBuf::new();
    for part in Path::new(cwd).join(path).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}
/// A path, and where it really is.
pub fn variants(path: &str) -> Vec<String> {
    let mut out = vec![trim_path(path)];
    let real = std::fs::canonicalize(path).ok().map(|p| trim_path(&p.to_string_lossy()));
    out.extend(real.filter(|r| *r != trim_path(path)));
    out
}

impl Process {
    fn words(&self) -> Vec<&str> {
        self.argv.as_ref().map_or_else(|| self.cmd.split(' ').collect(), |a| a.iter().map(String::as_str).collect())
    }
    /// The program's words, when it is a server with a data folder of its own.
    fn server(&self) -> Option<Vec<String>> {
        let words = self.words();
        let at = words.iter().position(|w| *w == "serve").filter(|at| *at > 0)?;
        let is_server = |w: &&&str| matches!(base_name(w), "huntaway" | "issue-agent" | "main.ts" | "main.js");
        words[..at].iter().find(is_server)?;
        let given = words[at + 1..].iter().any(|w| *w == "--data-dir" || w.starts_with("--data-dir="));
        given.then(|| words[..at].iter().map(|w| (*w).to_owned()).collect())
    }
    fn data_dir(&self) -> Option<String> {
        static GIVEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" --data-dir[= ](.+?)(?: --?[A-Za-z]|$)").expect("a pattern"));
        let Some(argv) = &self.argv else { return Some(GIVEN.captures(&self.cmd)?[1].to_owned()) };
        let at = argv.iter().position(|w| w == "--data-dir" || w.starts_with("--data-dir="))?;
        argv[at].strip_prefix("--data-dir=").map(str::to_owned).or_else(|| argv.get(at + 1).cloned())
    }
    /// The supervisor and its run's folder, when it is one.
    fn shim(&self) -> Option<(String, String)> {
        static SHIM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*?/?ia-shim) (.+?) -- ").expect("a pattern"));
        if let Some(argv) = &self.argv {
            let at = argv.iter().position(|w| base_name(w) == "ia-shim").filter(|at| *at < 2)?;
            return Some((argv[at].clone(), argv.get(at + 1).filter(|r| !r.is_empty())?.clone()));
        }
        let m = SHIM.captures(&self.cmd)?;
        Some((m[1].to_owned(), m[2].to_owned()))
    }
    /// Whether it is a board's server, or the supervisor of a run.
    pub fn is_a_boards(&self) -> bool {
        self.server().is_some() || self.shim().is_some()
    }
    fn cwd(&self) -> Option<String> {
        Some(std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok()?.to_string_lossy().into_owned())
    }
    /// Whether a task's agent may be what started it, by its environment.
    fn may_be_an_agents(&self) -> bool {
        let Ok(raw) = std::fs::read(format!("/proc/{}/environ", self.pid)) else { return true };
        let vars = String::from_utf8_lossy(&raw).into_owned();
        let has = |name: &str| vars.split('\0').any(|v| v.starts_with(name));
        has("HUNTAWAY_TASK_ID=") || !(has("HOME=") || has("PATH="))
    }
}

/// The folders under these that the processes are of, by their names.
pub fn folders_in(procs: &[Process], roots: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for root in roots {
        let root = format!("{root}/");
        for text in procs.iter().flat_map(|p| [p.cmd.as_str(), p.exe.as_deref().unwrap_or_default()]) {
            for (at, _) in text.match_indices(&root) {
                let rest = &text[at + root.len()..];
                let name: String = rest.chars().take_while(|c| matches!(c, '0'..='9' | 'a'..='f')).collect();
                if name.len() == 12 && matches!(rest[12..].chars().next(), None | Some('/' | ' ')) {
                    out.insert(name);
                }
            }
        }
    }
    out
}

fn read(pid: u32) -> Option<Process> {
    use std::os::unix::fs::MetadataExt;
    let dir = format!("/proc/{pid}");
    // SAFETY: geteuid has no conditions and can't fail.
    if std::fs::metadata(&dir).ok()?.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    let stat = std::fs::read_to_string(format!("{dir}/stat")).ok()?;
    let fields: Vec<&str> = stat[stat.rfind(')')? + 2..].split(' ').collect();
    let raw = std::fs::read(format!("{dir}/cmdline")).ok().filter(|r| !r.is_empty())?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let argv: Vec<String> = text.strip_suffix('\0').unwrap_or(&text).split('\0').map(str::to_owned).collect();
    let exe = std::fs::read_link(format!("{dir}/exe")).ok().map(|e| e.to_string_lossy().trim_end_matches(" (deleted)").to_owned());
    let start = (*fields.get(19)?).to_owned();
    Some(Process { pid, parent: fields.get(1)?.parse().ok()?, group: fields.get(2)?.parse().ok()?, start, cmd: argv.join(" "), argv: Some(argv), exe })
}
fn from_ps(text: &str) -> Vec<Process> {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\S{3} \S{3} [ \d]\d \d\d:\d\d:\d\d \d{4})\s(.*)$").expect("a pattern"));
    // SAFETY: geteuid has no conditions and can't fail.
    let me = unsafe { libc::geteuid() }.to_string();
    let made = text.lines().filter_map(|line| LINE.captures(line)).filter(|m| m[4] == me);
    let made = made.filter_map(|m| {
        let of = |i: usize| m[i].parse().ok();
        Some(Process { pid: of(1)?, parent: of(2)?, group: of(3)?, start: m[5].to_owned(), cmd: m[6].trim().to_owned(), argv: None, exe: None })
    });
    made.collect()
}
/// This user's processes.
pub async fn list() -> Result<Vec<Process>, String> {
    if cfg!(target_os = "linux") {
        let entries = std::fs::read_dir("/proc").map_err(|e| e.to_string())?;
        let mut pids: Vec<u32> = entries.flatten().filter_map(|e| e.file_name().to_string_lossy().parse().ok()).collect();
        pids.sort_unstable();
        return Ok(pids.into_iter().filter_map(read).collect());
    }
    let ps = proc("ps").args(["-axww", "-o", "pid=,ppid=,pgid=,uid=,lstart=,command="]).env("LC_ALL", "C").limit(Duration::from_secs(20));
    let out = ps.run().await?;
    if out.ok() { Ok(from_ps(&out.stdout)) } else { Err(format!("ps: {}", out.why())) }
}

fn ancestors(pid: u32, by_pid: &HashMap<u32, &Process>) -> HashSet<u32> {
    let mut out = HashSet::new();
    let mut at = pid;
    while let Some(p) = by_pid.get(&at).filter(|p| p.parent > 1 && !out.contains(&p.parent)) {
        out.insert(p.parent);
        at = p.parent;
    }
    out
}

/// The processes that are a task's leftovers, supervisors last.
pub fn find<'a>(procs: &'a [Process], scope: &Scope) -> Vec<&'a Process> {
    let all = |paths: &[String]| paths.iter().flat_map(|p| variants(p)).collect::<Vec<_>>();
    let (tmp, worktrees, board) = (all(&scope.tmp), all(&scope.worktrees), variants(&scope.data_dir));
    let roots: Vec<String> = scope.tmp_roots.iter().flat_map(|root| variants(root)).collect();
    let board_runs: Vec<String> = board.iter().map(|d| format!("{d}/runs")).collect();
    let by_pid: HashMap<u32, &Process> = procs.iter().map(|p| (p.pid, p)).collect();
    let me = std::process::id();
    let keep = ancestors(me, &by_pid);
    let candidates: Vec<&Process> = procs.iter().filter(|p| p.pid != me && !keep.contains(&p.pid)).collect();
    let exe_in = |p: &Process| p.exe.as_ref().is_some_and(|e| within(e, &worktrees));

    let (mut servers, mut dirs) = (vec![], vec![]);
    for p in &candidates {
        let (Some(words), Some(given)) = (p.server(), p.data_dir().filter(|d| !d.is_empty())) else { continue };
        let cwd = p.cwd();
        let dir = if given.starts_with('/') {
            trim_path(&given)
        } else {
            let Some(cwd) = &cwd else { continue };
            resolve(cwd, &given)
        };
        let own = variants(&dir);
        if own.iter().any(|d| board.contains(d)) {
            continue;
        }
        let from_worktree = || {
            let word_in = |w: &String| within(&cwd.as_deref().filter(|_| !w.starts_with('/')).map_or_else(|| w.clone(), |c| resolve(c, w)), &worktrees);
            exe_in(p) || words.iter().any(word_in) || names(&words.join(" "), &worktrees) || cwd.as_ref().is_some_and(|c| within(c, &worktrees))
        };
        if within(&dir, &tmp) || (!within(&dir, &roots) && from_worktree()) {
            servers.push(*p);
            dirs.extend(own);
        }
    }
    let mut shims = vec![];
    for p in &candidates {
        let Some((exe, run)) = p.shim().filter(|(_, run)| !within(run, &board_runs)) else { continue };
        let built = (within(&exe, &worktrees) || exe_in(p)) && !within(&run, &roots);
        if within(&run, &dirs) || within(&run, &tmp) || built {
            shims.push(*p);
        }
    }

    let is_shim = |pid: u32| shims.iter().any(|s| s.pid == pid);
    let mut taken: HashSet<u32> = servers.iter().chain(&shims).map(|p| p.pid).collect();
    let agents: HashSet<u32> = candidates.iter().filter(|p| is_shim(p.parent)).map(|p| if p.group == p.pid { p.group } else { p.pid }).collect();
    let is_under = |p: &&&Process| {
        let up = ancestors(p.pid, &by_pid);
        !taken.contains(&p.pid) && (agents.contains(&p.group) || servers.iter().chain(&shims).any(|s| up.contains(&s.pid)))
    };
    let under: Vec<&Process> = candidates.iter().filter(is_under).copied().collect();
    let others: HashSet<u32> = candidates.iter().filter(|p| !taken.contains(&p.pid) && (p.server().is_some() || p.shim().is_some())).map(|p| p.pid).collect();
    taken.extend(under.iter().map(|p| p.pid));

    // Programs of the task's own temp folder, with what they started; not another server's.
    let mut from_tmp = vec![];
    if !tmp.is_empty() && cfg!(target_os = "linux") {
        let up_in = |p: &Process, set: &HashSet<u32>| set.contains(&p.pid) || ancestors(p.pid, &by_pid).iter().any(|a| set.contains(a));
        let free: Vec<&Process> = candidates.iter().filter(|p| !taken.contains(&p.pid) && !up_in(p, &others)).copied().collect();
        let is_program = |p: &&&Process| (p.exe.as_ref().is_some_and(|e| within(e, &tmp)) || names(&p.cmd, &tmp)) && p.may_be_an_agents();
        let programs: HashSet<u32> = free.iter().filter(is_program).map(|p| p.pid).collect();
        from_tmp = free.into_iter().filter(|p| up_in(p, &programs)).collect();
    }
    servers.into_iter().chain(under).chain(from_tmp).chain(shims).collect()
}

async fn running(procs: Vec<&Process>) -> Vec<&Process> {
    let now: HashMap<u32, String> = if cfg!(target_os = "linux") {
        procs.iter().filter_map(|p| Some((p.pid, read(p.pid)?.start))).collect()
    } else {
        list().await.unwrap_or_default().into_iter().map(|p| (p.pid, p.start)).collect()
    };
    procs.into_iter().filter(|p| now.get(&p.pid) == Some(&p.start)).collect()
}
pub async fn stop(procs: Vec<&Process>) {
    for p in &procs {
        signal(p.pid, libc::SIGTERM);
    }
    let since = tokio::time::Instant::now();
    let mut left = running(procs).await;
    while !left.is_empty() && since.elapsed() < GRACE {
        tokio::time::sleep(Duration::from_millis(100)).await;
        left = running(left).await;
    }
    for p in left {
        signal(p.pid, libc::SIGKILL);
    }
}

/// Stops what a task left running; how many there were.
pub async fn stop_task(scope: &Scope, what: &str) -> usize {
    let all = match list().await {
        Ok(all) => all,
        Err(e) => {
            crate::warn!("leftovers", "listing processes: {e}");
            return 0;
        }
    };
    let found = find(&all, scope);
    for p in &found {
        crate::info!("leftovers", "{what}: stopping pid {}, left running by the task: {}", p.pid, head(&p.cmd, 300));
    }
    let n = found.len();
    if n > 0 {
        stop(found).await;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, cmd: &str) -> Process {
        let argv = Some(cmd.split(' ').map(str::to_owned).collect());
        Process { pid, parent, group: pid, start: "1".into(), argv, cmd: cmd.into(), exe: None }
    }
    /// Process numbers that no real process has.
    const N: u32 = 900_000_000;

    #[test]
    fn a_test_server_with_its_agents_is_a_leftover_and_the_boards_isnt() {
        let scope =
            Scope { tmp: vec!["/tmp/ha/aaaaaaaaaaaa".into()], worktrees: vec!["/w/12-a".into()], data_dir: "/data".into(), tmp_roots: vec!["/tmp/ha".into()] };
        let procs = [
            p(N + 1, 1, "node /opt/huntaway/main.js serve --data-dir /data"),
            p(N + 2, 1, "/w/12-a/target/debug/huntaway serve --port 0 --data-dir /tmp/ha/aaaaaaaaaaaa/d"),
            p(N + 3, N + 2, "gh api"),
            p(N + 4, 1, "/w/12-a/target/debug/ia-shim /tmp/ha/aaaaaaaaaaaa/d/runs/r1 -- claude -p"),
            p(N + 5, N + 4, "claude -p"),
            p(N + 6, 1, "/usr/bin/ia-shim /data/runs/r2 -- claude -p"),
            p(N + 7, N + 6, "claude -p"),
            p(N + 8, 1, "/w/12-a/bin/huntaway serve --data-dir /tmp/ha/bbbbbbbbbbbb/d"),
            p(N + 9, 1, "vim /etc/hosts"),
        ];
        let found: Vec<u32> = find(&procs, &scope).iter().map(|p| p.pid - N).collect();
        assert_eq!(found, [2, 3, 5, 4]);
        let folders = folders_in(&procs, &["/tmp/ha".into()]);
        assert_eq!(folders.into_iter().collect::<Vec<_>>(), ["aaaaaaaaaaaa", "bbbbbbbbbbbb"]);
    }

    #[test]
    fn programs_of_the_tasks_temp_folder_go_with_what_they_started() {
        let scope = Scope { tmp: vec!["/tmp/ha/aaaaaaaaaaaa".into()], data_dir: "/data".into(), ..Scope::default() };
        let procs = [p(N + 1, 1, "/tmp/ha/aaaaaaaaaaaa/bin/thing"), p(N + 2, N + 1, "sleep 100"), p(N + 3, 1, "sleep 100")];
        assert_eq!(find(&procs, &scope).iter().map(|p| p.pid - N).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn a_command_line_that_isnt_known_in_words() {
        let line = |cmd: &str| Process { cmd: cmd.into(), ..Process::default() };
        let server = line("node /x/main.js serve --data-dir /a b/c --port 1");
        assert_eq!(server.data_dir().as_deref(), Some("/a b/c"));
        assert!(server.server().is_some() && line("vim serve").server().is_none());
        assert_eq!(line("/x/ia-shim /r/1 -- claude").shim(), Some(("/x/ia-shim".into(), "/r/1".into())));
    }
}
