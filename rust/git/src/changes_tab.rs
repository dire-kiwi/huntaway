//! The Changes tab (apps/server/src/git/ChangesTab.ts; docs/plan/06-server.md, Git; inventory 04, section 2.8), a
//! lazygit-style view of a task's repository: the working tree's files, the commits on the task's branch and the
//! stashes, the diff of a file, commit or stash, and what can be done from there: staging and unstaging whole files or
//! chosen lines (a patch the web app makes from a file's diff, applied to the index), discarding, committing,
//! amending, stashing and resetting. Everything runs at the top of the folder [`TaskBase::changes_dir`] gives: the
//! task's worktree once it's ready, else its project's repository, with paths unquoted, no editor and no optional locks
//! (polling the status mustn't take the index lock an agent's git command may want).
//!
//! A project's folder may be only part of a repository (a subfolder of a monorepo, or of a home folder kept as a
//! dotfiles repository). Then the view is of that folder's files and the commits that touch them, staging and
//! discarding is of its files only, and what would act on the whole repository (committing what's staged outside it,
//! amending, stashing and resetting) is refused.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use huntaway_protocol::errors::ConflictReason;
use huntaway_protocol::rpc::git::{
    GitFileDiff, GitResetMode, GitShown, GitStashAction, GitStashMode, GitStatus, RepoState,
};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

use crate::changes::parse::{
    BASE_COMMITS, LOG_FORMAT, MAX_COMMITS, MAX_DIFF, REPO_STATES, SHOW_FORMAT, STASH_FORMAT,
    bad_path, bad_rev, listed, numstat_paths, outside_folder, parse_log, parse_shown,
    parse_stashes, parse_status, with_paths,
};
use crate::changes::{ChangesError, js_trim};
use crate::git::{Git, GitOptions, clear_location, text};
use crate::paths::{lines, truncate};
use crate::task_base::{ChangesDir, TaskBase};

/// What a stash call asks for (`StashRequest`).
#[derive(Debug, Clone)]
pub struct StashRequest {
    pub action: GitStashAction,
    pub mode: Option<GitStashMode>,
    pub message: Option<String>,
    pub index: Option<i64>,
    pub sha: Option<String>,
}

/// The task's changes: the top of the working tree they're in, the folder `changes_dir` gave, and where that is in it.
struct Repo {
    top: String,
    dir: String,
    /// Where `dir` is from `top` (`web/`, with its slash) when it isn't the top: the view is of it only.
    folder: Option<String>,
    task: TaskRow,
    project: ProjectRow,
}

/// What a git command did; `utf8` says whether its output was text a patch can be made from.
struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
    utf8: bool,
    /// Its output was longer than it was let be.
    truncated: bool,
}

const DIFF_ARGS: [&str; 4] = [
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// Git's own message for a command that failed: the repository isn't in a state for it.
fn failed(o: &Out) -> ChangesError {
    let detail = [js_trim(&o.stderr), js_trim(&o.stdout)]
        .into_iter()
        .find(|m| !m.is_empty())
        .unwrap_or("git failed");
    ChangesError::refused(ConflictReason::GitRefused, detail)
}

/// Refuses what would act on the whole repository when the project's folder is only part of it.
fn whole_repo(repo: &Repo, what: &str) -> Result<(), ChangesError> {
    match &repo.folder {
        None => Ok(()),
        Some(folder) => Err(ChangesError::refused(
            ConflictReason::WholeRepository,
            format!(
                "{what} would act on the whole repository at {}, and the project's folder is only its {folder} folder: do it in a terminal there",
                repo.top
            ),
        )),
    }
}

/// Checks paths from the top of the repository: in it, and in the project's folder.
fn check_paths(repo: &Repo, paths: &[String]) -> Result<(), ChangesError> {
    for p in paths {
        let bad = bad_path(p).or_else(|| repo.folder.as_deref().and_then(|f| outside_folder(p, f)));
        if let Some(bad) = bad {
            return Err(ChangesError::invalid("paths", bad));
        }
    }
    Ok(())
}

/// The paths, or (none given) every file in the view.
fn or_all(repo: &Repo, paths: &[String]) -> Vec<String> {
    match &repo.folder {
        Some(f) if paths.is_empty() => vec![f.clone()],
        _ => paths.to_vec(),
    }
}

fn strs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

pub struct ChangesTab {
    git: Git,
    base: Arc<TaskBase>,
}

impl ChangesTab {
    pub fn new(base: Arc<TaskBase>) -> ChangesTab {
        ChangesTab {
            git: base.git.clone(),
            base,
        }
    }

    /// Runs git in `dir` with paths unquoted and no editor, with `stdin` on its stdin, keeping at most `max` bytes of
    /// its output.
    async fn run(
        &self,
        dir: &str,
        args: &[&str],
        stdin: Option<&str>,
        max: Option<usize>,
    ) -> Result<Out, ChangesError> {
        let mut all = vec!["-c", "core.quotePath=false"];
        all.extend_from_slice(args);
        let mut env = clear_location();
        env.push(("GIT_EDITOR".into(), Some("true".into())));
        let o = self
            .git
            .bytes(
                dir,
                &all,
                GitOptions {
                    no_locks: true,
                    env,
                    stdin: stdin.map(|s| s.as_bytes().to_vec()),
                    max_bytes: max,
                    ..Default::default()
                },
            )
            .await?;
        Ok(Out {
            ok: o.ok,
            utf8: std::str::from_utf8(&o.stdout).is_ok(),
            stdout: text(&o.stdout),
            stderr: o.stderr,
            truncated: o.truncated,
        })
    }

    /// `run`, failing with git's own message when git does.
    async fn run_ok(
        &self,
        dir: &str,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<String, ChangesError> {
        let o = self.run(dir, args, stdin, None).await?;
        if !o.ok {
            return Err(failed(&o));
        }
        Ok(o.stdout)
    }

    /// The task's working tree, if it's in one.
    async fn repo_of(&self, task: &str) -> Result<Option<Repo>, ChangesError> {
        let ChangesDir { dir, task, project } = self.base.changes_dir(task)?;
        let o = self
            .run(
                &dir,
                &["rev-parse", "--show-toplevel", "--show-prefix"],
                None,
                None,
            )
            .await?;
        if !o.ok {
            return Ok(None);
        }
        let ls = lines(&o.stdout);
        Ok(Some(Repo {
            top: ls.first().copied().unwrap_or("").to_owned(),
            folder: ls.get(1).filter(|p| !p.is_empty()).map(|p| (*p).to_owned()),
            dir,
            task,
            project,
        }))
    }

    async fn need(&self, task: &str) -> Result<Repo, ChangesError> {
        self.repo_of(task)
            .await?
            .ok_or_else(|| ChangesError::invalid("repository", "not a git repository"))
    }

    async fn has_head(&self, dir: &str) -> Result<bool, ChangesError> {
        Ok(self
            .run(
                dir,
                &["rev-parse", "-q", "--verify", "HEAD^{commit}"],
                None,
                None,
            )
            .await?
            .ok)
    }

    async fn log(
        &self,
        dir: &str,
        range: &str,
        n: usize,
        folder: Option<&str>,
    ) -> Result<String, ChangesError> {
        let n = n.to_string();
        let mut args = vec![
            "--literal-pathspecs",
            "log",
            "--no-show-signature",
            LOG_FORMAT,
            "-n",
            &n,
            range,
            "--",
        ];
        args.extend(folder);
        let o = self.run(dir, &args, None, None).await?;
        Ok(if o.ok { o.stdout } else { String::new() })
    }

    /// The commits on the branch since `merge_base`, then a few from before it; without one, the latest.
    async fn commits(
        &self,
        dir: &str,
        merge_base: Option<&str>,
        upstream: bool,
        folder: Option<&str>,
    ) -> Result<Vec<huntaway_protocol::rpc::git::GitCommit>, ChangesError> {
        let unpushed_out = if upstream {
            self.run(
                dir,
                &[
                    "rev-list",
                    "-n",
                    &MAX_COMMITS.to_string(),
                    "@{upstream}..HEAD",
                ],
                None,
                None,
            )
            .await?
            .stdout
        } else {
            String::new()
        };
        let unpushed: HashSet<String> = lines(&unpushed_out)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if let Some(mb) = merge_base {
            let mut on_branch = parse_log(
                &self
                    .log(dir, &format!("{mb}..HEAD"), MAX_COMMITS, folder)
                    .await?,
                true,
                &unpushed,
            );
            on_branch.extend(parse_log(
                &self.log(dir, mb, BASE_COMMITS, folder).await?,
                false,
                &unpushed,
            ));
            return Ok(on_branch);
        }
        Ok(parse_log(
            &self.log(dir, "HEAD", MAX_COMMITS, folder).await?,
            false,
            &unpushed,
        ))
    }

    /// What the repository is in the middle of, if anything.
    async fn repo_state(&self, dir: &str) -> Option<RepoState> {
        let o = self
            .run(dir, &["rev-parse", "--absolute-git-dir"], None, None)
            .await
            .ok()?;
        if !o.ok {
            return None;
        }
        let git_dir = js_trim(&o.stdout);
        REPO_STATES
            .iter()
            .find(|(file, _)| Path::new(&format!("{git_dir}/{file}")).exists())
            .map(|(_, s)| *s)
    }

    /// The files with changes, the branch, its commits and the stashes; `available: false` when it isn't a git
    /// repository.
    pub async fn status(&self, id: &str) -> Result<GitStatus, ChangesError> {
        let Some(repo) = self.repo_of(id).await? else {
            return Ok(GitStatus {
                available: false,
                reason: Some("not a git repository".into()),
                dir: None,
                folder: None,
                head: None,
                branch: None,
                upstream: None,
                ahead: None,
                behind: None,
                base: None,
                merge_base: None,
                state: None,
                files: None,
                truncated: None,
                commits: None,
                stashes: None,
            });
        };
        let top = repo.top.as_str();
        let folder = repo.folder.as_deref();
        let mut args = vec![
            "--literal-pathspecs",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--",
        ];
        args.extend(folder);
        let out = self.run_ok(top, &args, None).await?;
        let st = parse_status(&out);
        let cb = self
            .base
            .changes_base(&repo.dir, &repo.task, Some(&repo.project))
            .await;
        let list = if st.head.is_some() {
            self.commits(top, cb.start.as_deref(), st.upstream.is_some(), folder)
                .await?
        } else {
            vec![]
        };
        // The repository's stashes aren't the folder's, and can't be used from here.
        let stashes = if folder.is_some() {
            vec![]
        } else {
            let o = self
                .run(
                    top,
                    &["stash", "list", "--no-show-signature", STASH_FORMAT],
                    None,
                    None,
                )
                .await?;
            parse_stashes(&o.stdout)
        };
        Ok(GitStatus {
            available: true,
            reason: None,
            dir: Some(top.to_owned()),
            folder: Some(repo.folder.clone()),
            head: Some(st.head),
            branch: Some(st.branch),
            upstream: Some(st.upstream),
            ahead: Some(st.ahead),
            behind: Some(st.behind),
            base: Some(cb.base),
            merge_base: Some(cb.start),
            state: Some(self.repo_state(top).await),
            files: Some(st.files),
            truncated: Some(st.truncated),
            commits: Some(list),
            stashes: Some(stashes),
        })
    }

    /// A file's (or folder's) unstaged or `staged` changes, or an `untracked` file as if it were added, without rename
    /// detection, for the web app to make patches of chosen lines from.
    pub async fn diff(
        &self,
        id: &str,
        path: &str,
        staged: bool,
        untracked: bool,
    ) -> Result<GitFileDiff, ChangesError> {
        let repo = self.need(id).await?;
        check_paths(&repo, &[path.to_owned()])?;
        let mut args = vec!["--literal-pathspecs", "diff"];
        args.extend(DIFF_ARGS);
        if untracked {
            args.extend(["--no-index", "--", "/dev/null", path]);
        } else {
            args.push("--no-renames");
            if staged {
                args.push("--cached");
            }
            args.extend(["--", path]);
        }
        let o = self.run(&repo.top, &args, None, Some(MAX_DIFF + 1)).await?;
        // `--no-index` exits 1 when there's a difference.
        if !o.ok && !(untracked && !o.stdout.is_empty()) {
            return Err(failed(&o));
        }
        if o.truncated {
            return Ok(GitFileDiff {
                patch: String::new(),
                too_large: Some(true),
                not_utf8: None,
                preview: None,
            });
        }
        // A patch made from a lossily decoded diff would write U+FFFD where its other bytes were: such a file is only
        // staged or discarded whole.
        if !o.utf8 {
            return Ok(GitFileDiff {
                patch: String::new(),
                too_large: None,
                not_utf8: Some(true),
                preview: Some(o.stdout),
            });
        }
        Ok(GitFileDiff {
            patch: o.stdout,
            too_large: None,
            not_utf8: None,
            preview: None,
        })
    }

    /// A commit's message and changes (a merge's against its first parent), or with `stash` a stash's (with its
    /// untracked files).
    pub async fn show(&self, id: &str, rev: &str, stash: bool) -> Result<GitShown, ChangesError> {
        if let Some(bad) = bad_rev(rev) {
            return Err(ChangesError::invalid("rev", bad));
        }
        let t = self.need(id).await?.top;
        if stash {
            let mut args = vec!["stash", "show", "-p", "--include-untracked"];
            args.extend(DIFF_ARGS);
            args.push(rev);
            let mut o = self.run(&t, &args, None, None).await?;
            // `--include-untracked` is git 2.32's.
            if !o.ok {
                args.retain(|a| *a != "--include-untracked");
                o = self.run(&t, &args, None, None).await?;
            }
            if !o.ok {
                return Err(ChangesError::refused(
                    ConflictReason::GitRefused,
                    js_trim(&o.stderr),
                ));
            }
            return Ok(GitShown {
                sha: None,
                author: None,
                email: None,
                time: None,
                message: None,
                patch: truncate(&o.stdout, MAX_DIFF),
            });
        }
        let meta = parse_shown(
            &self
                .run_ok(
                    &t,
                    &["show", "-s", "--no-show-signature", SHOW_FORMAT, rev, "--"],
                    None,
                )
                .await?,
        )
        .ok_or_else(|| {
            ChangesError::refused(
                ConflictReason::GitRefused,
                format!("can't read commit {rev}"),
            )
        })?;
        let mut args = vec![
            "show",
            "--format=",
            "--no-show-signature",
            "-M",
            "-m",
            "--first-parent",
        ];
        args.extend(DIFF_ARGS);
        args.extend([rev, "--"]);
        let patch = self.run_ok(&t, &args, None).await?;
        Ok(GitShown {
            sha: Some(meta.sha),
            author: Some(meta.author),
            email: Some(meta.email),
            time: Some(meta.time),
            message: Some(meta.message),
            patch: truncate(&patch, MAX_DIFF),
        })
    }

    /// Stages the files as they are (removed ones too), or everything (no paths).
    pub async fn stage(&self, id: &str, paths: &[String]) -> Result<(), ChangesError> {
        let repo = self.need(id).await?;
        check_paths(&repo, paths)?;
        let args = with_paths(&["add", "-A"], &or_all(&repo, paths));
        self.run_ok(&repo.top, &strs(&args), None).await?;
        Ok(())
    }

    /// Puts the files (or everything) in the index back as they are in HEAD.
    pub async fn unstage(&self, id: &str, given: &[String]) -> Result<(), ChangesError> {
        let repo = self.need(id).await?;
        check_paths(&repo, given)?;
        let paths = or_all(&repo, given);
        let args = if self.has_head(&repo.top).await? {
            with_paths(&["reset", "-q", "HEAD"], &paths)
        } else {
            // Before the first commit, there's nothing to go back to: they're taken out of the index.
            let all = if paths.is_empty() {
                vec![".".to_owned()]
            } else {
                paths
            };
            with_paths(&["rm", "-r", "-q", "--cached", "--ignore-unmatch"], &all)
        };
        self.run_ok(&repo.top, &strs(&args), None).await?;
        Ok(())
    }

    /// Throws away the files' changes, deleting untracked ones (and, with `staged`, ones only in the index). With
    /// `staged`, staged changes go too, back to HEAD; otherwise just what isn't staged, back to the index.
    pub async fn discard(
        &self,
        id: &str,
        paths: &[String],
        staged: bool,
    ) -> Result<(), ChangesError> {
        if paths.is_empty() {
            return Err(ChangesError::invalid("paths", "no files to discard"));
        }
        let repo = self.need(id).await?;
        check_paths(&repo, paths)?;
        let t = repo.top.as_str();
        // HA-341: files, as the Changes tab lists them. A folder would have its untracked files cleaned but its
        // tracked ones left as they are, as it's in no list of files.
        for p in paths {
            if std::fs::metadata(format!("{t}/{p}")).is_ok_and(|m| m.is_dir()) {
                return Err(ChangesError::invalid(
                    "paths",
                    format!("{p} is a folder: discard its files"),
                ));
            }
        }
        let in_index = listed(
            &self
                .run_ok(t, &strs(&with_paths(&["ls-files", "-z"], paths)), None)
                .await?,
            paths,
        );
        let in_head = if staged && self.has_head(t).await? {
            listed(
                &self
                    .run_ok(
                        t,
                        &strs(&with_paths(
                            &["ls-tree", "-r", "-z", "--name-only", "HEAD"],
                            paths,
                        )),
                        None,
                    )
                    .await?,
                paths,
            )
        } else {
            vec![]
        };
        let untracked: Vec<String> = paths
            .iter()
            .filter(|p| !in_index.contains(p) && !in_head.contains(p))
            .cloned()
            .collect();
        if staged {
            let added: Vec<String> = in_index
                .iter()
                .filter(|p| !in_head.contains(p))
                .cloned()
                .collect();
            if !in_head.is_empty() {
                let args = with_paths(
                    &["restore", "--source=HEAD", "--staged", "--worktree"],
                    &in_head,
                );
                self.run_ok(t, &strs(&args), None).await?;
            }
            if !added.is_empty() {
                self.run_ok(t, &strs(&with_paths(&["rm", "-q", "-f"], &added)), None)
                    .await?;
            }
        } else if !in_index.is_empty() {
            self.run_ok(
                t,
                &strs(&with_paths(&["restore", "--worktree"], &in_index)),
                None,
            )
            .await?;
        }
        if !untracked.is_empty() {
            self.run_ok(
                t,
                &strs(&with_paths(&["clean", "-f", "-q"], &untracked)),
                None,
            )
            .await?;
        }
        Ok(())
    }

    /// Applies a patch of chosen lines to the index (`cached`: staging or unstaging lines) or the working tree
    /// (discarding them).
    pub async fn apply(
        &self,
        id: &str,
        patch: &str,
        cached: bool,
        reverse: bool,
    ) -> Result<(), ChangesError> {
        let repo = self.need(id).await?;
        if repo.folder.is_some() {
            // The files the patch is of, without applying it.
            let out = self
                .run_ok(&repo.top, &["apply", "--numstat", "-z", "-"], Some(patch))
                .await?;
            check_paths(&repo, &numstat_paths(&out))?;
        }
        let mut args = vec!["apply", "--whitespace=nowarn"];
        if cached {
            args.push("--cached");
        }
        if reverse {
            args.push("-R");
        }
        args.push("-");
        self.run_ok(&repo.top, &args, Some(patch)).await?;
        Ok(())
    }

    /// Commits what's staged. `amend`: into the last commit, with its message unless one is given. `reword`: just the
    /// last commit's message, leaving out what's staged. The new HEAD.
    pub async fn commit(
        &self,
        id: &str,
        given: &str,
        amend: bool,
        reword: bool,
    ) -> Result<String, ChangesError> {
        let repo = self.need(id).await?;
        let t = repo.top.as_str();
        if amend || reword {
            whole_repo(&repo, "Changing the last commit")?;
        }
        // What's staged outside the project's folder would go in the commit too.
        if let Some(f) = &repo.folder {
            let exclude = format!(":(exclude,top,literal){f}");
            let outside = self
                .run_ok(
                    t,
                    &[
                        "diff",
                        "--cached",
                        "--name-only",
                        "-z",
                        "--",
                        ":(top)",
                        &exclude,
                    ],
                    None,
                )
                .await?;
            if let Some(file) = outside.split('\0').find(|p| !p.is_empty()) {
                return Err(ChangesError::refused(
                    ConflictReason::GitRefused,
                    format!(
                        "{file} is staged too, and isn't in the project's folder ({f}): unstage what's outside it in a terminal at {t}, or commit it there"
                    ),
                ));
            }
        }
        let message = js_trim(given);
        if message.is_empty() && !(amend && !reword) {
            return Err(ChangesError::invalid(
                "message",
                "the commit needs a message",
            ));
        }
        let mut args = vec!["commit", "-q"];
        if reword {
            args.extend(["--amend", "--only", "--allow-empty"]);
        } else if amend {
            args.push("--amend");
        }
        if message.is_empty() {
            args.push("--no-edit");
        } else {
            args.extend(["-F", "-"]);
        }
        self.run_ok(t, &args, (!message.is_empty()).then_some(message))
            .await?;
        Ok(js_trim(&self.run_ok(t, &["rev-parse", "HEAD"], None).await?).to_owned())
    }

    /// Stashes changes (`push`: `mode` `all` with untracked files, `staged`, or `unstaged`, all but what's staged), or
    /// applies, pops or drops the stash at `index` whose commit is `sha`, so that a list that changed since doesn't
    /// pick another. What git said.
    pub async fn stash(&self, id: &str, request: &StashRequest) -> Result<String, ChangesError> {
        let repo = self.need(id).await?;
        whole_repo(&repo, "Stashing")?;
        let t = repo.top.as_str();
        let message = js_trim(request.message.as_deref().unwrap_or(""));
        let action = request.action;
        if action == GitStashAction::Push {
            let mut args = vec!["stash", "push"];
            match request.mode.unwrap_or(GitStashMode::All) {
                GitStashMode::All => args.push("--include-untracked"),
                GitStashMode::Staged => args.push("--staged"),
                GitStashMode::Unstaged => args.extend(["--keep-index", "--include-untracked"]),
            }
            if !message.is_empty() {
                args.extend(["-m", message]);
            }
            return Ok(js_trim(&self.run_ok(t, &args, None).await?).to_owned());
        }
        let (Some(index), Some(sha)) = (request.index, request.sha.as_deref()) else {
            return Err(ChangesError::invalid("index", "which stash?"));
        };
        if index < 0 {
            return Err(ChangesError::invalid(
                "index",
                format!("not a stash: {index}"),
            ));
        }
        let name = format!("stash@{{{index}}}");
        let at = self
            .run(t, &["rev-parse", "-q", "--verify", &name], None, None)
            .await?
            .stdout;
        if js_trim(&at) != sha {
            return Err(ChangesError::refused(
                ConflictReason::ChangedMeanwhile,
                "the stashes have changed: refresh and try again",
            ));
        }
        let verb = match action {
            GitStashAction::Apply => "apply",
            GitStashAction::Pop => "pop",
            GitStashAction::Drop => "drop",
            GitStashAction::Push => unreachable!("handled above"),
        };
        Ok(js_trim(&self.run_ok(t, &["stash", verb, "-q", &name], None).await?).to_owned())
    }

    /// Moves the branch to a commit.
    pub async fn reset(&self, id: &str, rev: &str, mode: GitResetMode) -> Result<(), ChangesError> {
        if let Some(bad) = bad_rev(rev) {
            return Err(ChangesError::invalid("rev", bad));
        }
        let repo = self.need(id).await?;
        whole_repo(&repo, "Resetting")?;
        let mode = format!("--{}", mode.as_str());
        let target = format!("{rev}^{{commit}}");
        self.run_ok(&repo.top, &["reset", "-q", &mode, &target], None)
            .await?;
        Ok(())
    }
}
