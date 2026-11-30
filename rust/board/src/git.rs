//! The little of git the projects area runs, through the system `git` as the TypeScript does (`Projects.ts`'s `git`,
//! `gitFacts`, `fingerprint`, `initRepository` and `checkBaseBranch`; `git/worktree/start.ts`'s `branches`;
//! `git/worktree/changes.ts`'s `forgetStart`).
//!
//! **This module moves to `huntaway-git`** (written in parallel, R5): it is the minimal local helper the projects area
//! needs until then, and should be replaced by that crate's `Git` once it lands.

use std::path::Path;
use std::time::Duration;

use huntaway_platform::proc::{Proc, ProcFailed, RunOptions};
use huntaway_protocol::rpc::projects::Branch;

/// How a git command ended; a git that can't run is code -1 with no output (`Projects.git`'s `orElseSucceed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOut {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// What git says of a project's folder: cached on the row, refreshed on create and update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GitFacts {
    /// The folder is a repository's top (it has `.git`).
    pub is_git: bool,
    /// It has a commit checked out, which a worktree branches from.
    pub has_commits: bool,
}

/// `git -C dir args…` within `timeout`, as `Projects.git` (20 seconds) and `Git.run` (60, `GIT_TERMINAL_PROMPT=0`).
pub async fn run_for(proc: &Proc, dir: &str, args: &[&str], timeout: Duration) -> GitOut {
    let mut all = vec!["-C", dir];
    all.extend_from_slice(args);
    let options = RunOptions {
        timeout: Some(timeout),
        env: vec![("GIT_TERMINAL_PROMPT".into(), Some("0".into()))],
        ..Default::default()
    };
    match proc.run("git", &all, options).await {
        Ok(r) => GitOut {
            code: r.code,
            stdout: r.stdout,
            stderr: r.stderr,
        },
        Err(_) => GitOut {
            code: -1,
            stdout: String::new(),
            stderr: String::new(),
        },
    }
}

/// `Projects.git`: twenty seconds.
pub async fn run(proc: &Proc, dir: &str, args: &[&str]) -> GitOut {
    run_for(proc, dir, args, Duration::from_secs(20)).await
}

/// Whether `dir` is a repository's top, and has a commit checked out.
pub async fn facts(proc: &Proc, dir: &str) -> GitFacts {
    if !Path::new(dir).join(".git").exists() {
        return GitFacts::default();
    }
    let head = run(
        proc,
        dir,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
    .await;
    GitFacts {
        is_git: true,
        has_commits: head.code == 0,
    }
}

/// What tells the repository apart after a move: its root commits sorted, `git` for one without commits, "" for a
/// folder that isn't one.
pub async fn fingerprint(proc: &Proc, dir: &str, known: Option<GitFacts>) -> String {
    let facts = match known {
        Some(f) => f,
        None => facts(proc, dir).await,
    };
    if !facts.is_git {
        return String::new();
    }
    let roots = run(proc, dir, &["rev-list", "--max-parents=0", "HEAD"]).await;
    let mut list: Vec<&str> = roots.stdout.split_whitespace().collect();
    list.sort_unstable();
    if roots.code == 0 && !list.is_empty() {
        list.join(" ")
    } else {
        "git".into()
    }
}

/// The branch checked out in `dir`, if git names one.
pub async fn current_branch(proc: &Proc, dir: &str) -> Option<String> {
    let out = run(proc, dir, &["symbolic-ref", "--short", "HEAD"]).await;
    let name = out.stdout.trim();
    (out.code == 0 && !name.is_empty()).then(|| name.to_owned())
}

/// Whether git takes `name` for a branch (`git check-ref-format --branch`, run in `/`); not `@{…}`. A git that can't
/// run is a failure (the TypeScript dies).
pub async fn valid_branch(proc: &Proc, name: &str) -> Result<bool, ProcFailed> {
    if name.contains("@{") {
        return Ok(false);
    }
    let options = RunOptions {
        cwd: Some("/".into()),
        ..Default::default()
    };
    Ok(proc
        .run("git", &["check-ref-format", "--branch", name], options)
        .await?
        .code
        == 0)
}

/// HE-94: a folder made for a new project becomes a repository on `branch`, with a placeholder README as its first
/// commit. Best effort: what fails is logged and the folder left as it is.
pub async fn init_repository(proc: &Proc, dir: &str, name: &str, branch: &str) {
    let step = |args: Vec<String>| async move {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = run(proc, dir, &refs).await;
        if out.code == 0 {
            Ok(())
        } else {
            let why = out.stderr.trim();
            Err(format!(
                "git {}: {}",
                args.join(" "),
                if why.is_empty() {
                    format!("exit {}", out.code)
                } else {
                    why.to_owned()
                }
            ))
        }
    };
    let steps = async {
        step(vec!["init".into(), "-q".into(), "-b".into(), branch.into()]).await?;
        std::fs::write(Path::new(dir).join("README.md"), format!("# {name}\n"))
            .map_err(|e| format!("writing README.md: {e}"))?;
        step(vec!["add".into(), "README.md".into()]).await?;
        // Who git says made it, else the board: a host without a git identity still gets its first commit.
        let mut commit = vec![];
        for (key, default) in [
            ("user.name", "Huntaway"),
            ("user.email", "huntaway@localhost"),
        ] {
            let out = run(proc, dir, &["config", key]).await;
            if out.code != 0 || out.stdout.trim().is_empty() {
                commit.extend(["-c".to_owned(), format!("{key}={default}")]);
            }
        }
        commit.extend(["commit", "-q", "-m", "Initial commit"].map(String::from));
        step(commit).await
    };
    if let Err(why) = steps.await {
        tracing::warn!(
            module = "projects",
            "couldn't make {dir} a git repository: {why}"
        );
    }
}

/// The branches of `repo`, newest commits first, up to 200; those only on a remote named with it (`origin/feature`).
pub async fn branches(proc: &Proc, repo: &str) -> Vec<Branch> {
    let out = run_for(
        proc,
        repo,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--count=400",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
        ],
        Duration::from_secs(60),
    )
    .await;
    if out.code != 0 {
        return vec![];
    }
    let refs: Vec<&str> = lines(&out.stdout).into_iter().map(str::trim).collect();
    let local: std::collections::HashSet<&str> = refs
        .iter()
        .filter_map(|r| r.strip_prefix("refs/heads/"))
        .collect();
    let mut list = vec![];
    for r in refs {
        if list.len() >= 200 {
            break;
        }
        if let Some(name) = r.strip_prefix("refs/heads/") {
            list.push(Branch {
                name: name.into(),
                remote: false,
            });
        } else if let Some(name) = r.strip_prefix("refs/remotes/") {
            // Not a remote's HEAD, nor a branch that's here too.
            let Some(i) = name.find('/') else { continue };
            let b = &name[i + 1..];
            if b != "HEAD" && !local.contains(b) {
                list.push(Branch {
                    name: name.into(),
                    remote: true,
                });
            }
        }
    }
    list
}

/// Drops a deleted task's start ref (`refs/huntaway/start/<task>`) from `repo`, if it has one.
pub async fn forget_start(proc: &Proc, repo: &str, task: &str) {
    let r = format!("refs/huntaway/start/{task}");
    run_for(
        proc,
        repo,
        &["update-ref", "-d", &r],
        Duration::from_secs(60),
    )
    .await;
}

/// `paths.ts`'s `lines`: split on `\n`, a `\r` before it dropped, no last empty line.
fn lines(s: &str) -> Vec<&str> {
    let mut out: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if out.last() == Some(&"") {
        out.pop();
    }
    out
}

/// What a set across repositories reads of a project's repository (tasks/RepoBranches.ts `RepoFacts`): which
/// repository it is, and its branch names, local and remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFacts {
    /// The repository, as one path for every folder and worktree of it (its common git folder, canonical).
    pub repository: String,
    /// Its branch names, local and remote (without the remote).
    pub branches: Vec<String>,
}

/// The branch names in `refs` of a repository with remotes `remotes` (git/branchNames.ts `branchNamesOf`):
/// `refs/heads/<name>`, and `refs/remotes/<remote>/<name>` (the longest remote that fits; its `HEAD` left out).
pub fn branch_names_of(refs: &[&str], remotes: &[&str]) -> Vec<String> {
    let mut by_length: Vec<&str> = remotes.to_vec();
    by_length.sort_by_key(|r| std::cmp::Reverse(r.encode_utf16().count()));
    let mut out: Vec<String> = vec![];
    let mut add = |name: &str| {
        if !out.iter().any(|o| o == name) {
            out.push(name.to_owned());
        }
    };
    for r in refs {
        if let Some(name) = r.strip_prefix("refs/heads/") {
            add(name);
        } else if let Some(rest) = r.strip_prefix("refs/remotes/") {
            let remote = by_length
                .iter()
                .find(|x| rest.starts_with(&format!("{x}/")));
            let name = match remote {
                Some(x) => &rest[x.len() + 1..],
                None => match rest.find('/') {
                    Some(i) => &rest[i + 1..],
                    None => rest,
                },
            };
            if !name.is_empty() && name != "HEAD" && name != rest {
                add(name);
            }
        }
    }
    out
}

/// A project's repository and its branch names (git/branchNames.ts `branchReader`), or `Invalid("also_in")` saying
/// why they can't be read.
pub async fn repo_facts(areas: &crate::Areas, project_id: &str) -> Result<RepoFacts, crate::Fail> {
    use huntaway_protocol::errors::RpcError;
    let invalid = |reason: String| crate::Fail::Error(RpcError::invalid("also_in", reason));
    let Some(project) = areas
        .db
        .read(|c| huntaway_store::rows::project::get(c, project_id))?
    else {
        return Err(invalid(format!("project {project_id} isn't there")));
    };
    let dir = crate::projects::expand_tilde(&project.repo_path, &areas.home.to_string_lossy());
    let cant = |why: &str| {
        invalid(format!(
            "can't read the branches of {} ({}): {why}",
            project.name, project.repo_path
        ))
    };
    let proc = &areas.proc;
    let timeout = Duration::from_secs(60);
    if run_for(proc, &dir, &["rev-parse", "--git-dir"], timeout)
        .await
        .code
        != 0
    {
        return Err(cant("it isn't a git repository"));
    }
    let at: &str = &dir;
    let read = |args: &'static [&'static str]| async move {
        let out = run_for(proc, at, args, timeout).await;
        if out.code == 0 {
            Ok(out.stdout)
        } else {
            Err(out.stderr.trim().to_owned())
        }
    };
    let refs = read(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ])
    .await
    .map_err(|e| cant(&e))?;
    let common = read(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .await
        .map_err(|e| cant(&e))?;
    let common = common.trim().to_owned();
    let remotes = read(&["remote"]).await.map_err(|e| cant(&e))?;
    let repository = std::fs::canonicalize(&common)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or(common);
    Ok(RepoFacts {
        repository,
        branches: branch_names_of(&lines(&refs), &lines(&remotes)),
    })
}
