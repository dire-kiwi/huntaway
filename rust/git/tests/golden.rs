//! The Rust git area against the TypeScript one, live: the same board and repositories asked the same questions
//! (tests/golden/taskbase.ts runs apps/server/src/git's `TaskBase` and helpers under node), the answers compared. What
//! goes on the wire (`git.taskDiff`'s `DiffResult`, `git.mergeWork`'s `MergeWork`, `projects.branches`' `Branch`es) is
//! compared as text, field order included; the rest as JSON values.
//!
//! Skipped, saying so, where node or the workspace's `node_modules` (`pnpm install`) isn't there.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use common::*;
use huntaway_git::worktree::folder::folder_name;
use huntaway_git::worktree::remove::uncommitted;
use huntaway_store::rows::json::{StartFrom, Status};
use huntaway_store::rows::task::TaskRow;
use serde_json::{Value, json};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The TypeScript's answers to `ask` over the board's rows, or None when it can't be run here.
fn typescript(b: &TestBoard, ask: &[Value]) -> Option<Vec<Value>> {
    let root = root();
    if !root.join("apps/server/node_modules/effect").exists() {
        eprintln!("skipped: no apps/server/node_modules (pnpm install)");
        return None;
    }
    let rows = |sql: &str| -> Vec<Value> {
        b.db.read(|c| -> rusqlite::Result<Vec<Value>> {
            let ids: Vec<String> = c
                .prepare(sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(ids.into_iter().map(Value::String).collect())
        })
        .unwrap()
    };
    let tasks: Vec<Value> = rows("SELECT id FROM tasks")
        .iter()
        .map(|id| serde_json::to_value(b.get(id.as_str().unwrap())).unwrap())
        .collect();
    let projects: Vec<Value> = rows("SELECT id FROM projects")
        .iter()
        .map(|id| serde_json::to_value(b.reads.project(id.as_str().unwrap()).unwrap()).unwrap())
        .collect();
    let profiles: Vec<Value> = rows("SELECT id FROM profiles")
        .iter()
        .map(|id| serde_json::to_value(b.reads.profile(id.as_str().unwrap()).unwrap()).unwrap())
        .collect();
    let input = json!({ "home": b.data, "tasks": tasks, "projects": projects, "profiles": profiles, "ask": ask });
    let mut child = match Command::new("node")
        .arg(root.join("rust/git/tests/golden/taskbase.ts"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("skipped: node can't be run ({e})");
            return None;
        }
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "the TypeScript failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(serde_json::from_slice(&out.stdout).expect("JSON from the TypeScript"))
}

/// A board with tasks in the states the board shows: work committed and not, untracked files, a stacked task, a merged
/// one, a worktree deleted behind the board's back, a branch with no worktree, a task in the project's folder.
async fn board() -> (TestBoard, Vec<TaskRow>, String) {
    let b = TestBoard::new();
    let root = b.temp_dir();
    let repo = format!("{root}/repo");
    git(
        &root,
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "master",
            &format!("{root}/origin"),
        ],
    );
    git(&root, &["clone", "-q", &format!("{root}/origin"), &repo]);
    write(&format!("{repo}/.gitignore"), "target/\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    git(&repo, &["push", "-q", "-u", "origin", "master"]);
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@github.com:o/r.git",
        ],
    );
    let project = b.project_on(&repo, "X");

    // Work: committed, changed, new (one with a name git quotes), and an ignored file.
    let work = b.set_up(&b.task(&project, "Work").id).await.unwrap();
    let wt = work.worktree_path.clone().unwrap();
    commit_file(&wt, "a");
    commit_file(&wt, "b");
    write(&format!("{wt}/a"), "changed\n");
    write(&format!("{wt}/café.txt"), "new\n");
    write(&format!("{wt}/target/out"), "ignored\n");
    // Stacked on it, with work of its own.
    let id = work.id.clone();
    let stacked = b
        .set_up(
            &b.task_with(&project, "Stacked", |t| {
                t.start_from = Some(StartFrom::Task { task_id: id })
            })
            .id,
        )
        .await
        .unwrap();
    commit_file(stacked.worktree_path.as_deref().unwrap(), "s");
    // Merged and done.
    let merged = b.set_up(&b.task(&project, "Merged").id).await.unwrap();
    commit_file(merged.worktree_path.as_deref().unwrap(), "m");
    git(
        &repo,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            merged.branch.as_deref().unwrap(),
        ],
    );
    b.done(&merged.id).await;
    // Its worktree deleted behind the board's back.
    let gone = b.set_up(&b.task(&project, "Gone").id).await.unwrap();
    commit_file(gone.worktree_path.as_deref().unwrap(), "g");
    std::fs::remove_dir_all(gone.worktree_path.as_deref().unwrap()).unwrap();
    // Torn down, its branch kept.
    let branch_only = b.set_up(&b.task(&project, "Branch only").id).await.unwrap();
    commit_file(branch_only.worktree_path.as_deref().unwrap(), "o");
    b.worktrees
        .teardown(&branch_only.id, false, false, false)
        .await
        .unwrap();
    // In the project's folder, with a change there.
    let here = b.task_with(&project, "Here", |t| t.use_worktree = false);
    write(&format!("{repo}/root.txt"), "here\n");
    // Not set up.
    let fresh = b.task(&project, "Fresh");
    let tasks = [work, stacked, merged, gone, branch_only, here, fresh]
        .iter()
        .map(|t| b.get(&t.id))
        .collect();
    (b, tasks, repo)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_board_s_git_answers_are_the_typescripts() {
    let (b, tasks, repo) = board().await;
    let mut ask: Vec<Value> = Vec::new();
    let mut rust: Vec<Value> = Vec::new();
    // What goes on the wire, as text.
    let mut wire: Vec<usize> = Vec::new();
    for t in &tasks {
        let project = b.reads.project_of(t);
        let dir = b.base.changes_dir(&t.id).unwrap().dir;
        wire.push(ask.len());
        ask.push(json!({ "op": "diff", "id": t.id }));
        rust.push(serde_json::to_value(b.base.diff(&t.id).await.unwrap().unwrap()).unwrap());
        wire.push(ask.len());
        ask.push(json!({ "op": "mergeWork", "id": t.id }));
        rust.push(serde_json::to_value(b.base.merge_work(t).await).unwrap());
        ask.push(json!({ "op": "hasWork", "id": t.id }));
        rust.push(json!(b.base.has_work_to_merge(t).await));
        ask.push(json!({ "op": "taskBase", "id": t.id }));
        rust.push(json!(b.base.task_base(t, project.as_ref())));
        ask.push(json!({ "op": "changesBase", "id": t.id, "dir": dir }));
        let cb = b.base.changes_base(&dir, t, project.as_ref()).await;
        rust.push(json!({ "base": cb.base, "start": cb.start }));
        ask.push(json!({ "op": "workScope", "id": t.id, "dir": dir }));
        let ws = b.base.work_scope(&dir, t, project.as_ref()).await;
        rust.push(json!({ "ref": ws.r#ref, "ownStart": ws.own_start }));
        if let Some(wt) = &t.worktree_path
            && exists(wt)
        {
            ask.push(json!({ "op": "uncommitted", "dir": wt }));
            rust.push(json!(uncommitted(&b.git, wt, false).await.unwrap()));
        }
    }
    wire.push(ask.len());
    ask.push(json!({ "op": "branches", "repo": repo }));
    rust.push(serde_json::to_value(b.base.branches(&repo).await).unwrap());
    for base in ["master", "origin/master", "nope", "HEAD"] {
        ask.push(json!({ "op": "compareRef", "repo": repo, "base": base }));
        rust.push(json!(b.base.compare_ref(&repo, base).await));
        ask.push(json!({ "op": "upstream", "repo": repo, "base": base }));
        rust.push(match b.base.upstream(&repo, base).await {
            None => Value::Null,
            Some(u) => json!({ "remote": u.remote, "merge": u.merge, "tracking": u.tracking }),
        });
        ask.push(json!({ "op": "github", "repo": repo, "base": base }));
        rust.push(match b.base.github(&repo, Some(base)).await {
            None => Value::Null,
            Some(g) => json!({ "remote": g.remote, "repo": g.repo }),
        });
        ask.push(json!({ "op": "pushRemote", "repo": repo, "base": base }));
        rust.push(json!(b.base.push_remote(&repo, Some(base)).await));
    }
    for (key, former, branch, title, number, set) in [
        ("WEB", vec!["OLD"], None, "Fix the login!", 7, None),
        ("WEB", vec![], Some("ia/web-3-x"), "Y", 3, None),
        (
            "WEB",
            vec![],
            None,
            "Ünïcödé — and more than forty characters of title",
            12,
            None,
        ),
        ("API", vec![], None, "S", 9, Some("ia/web-2-set")),
    ] {
        ask.push(json!({
            "op": "folderName",
            "project": { "key": key, "former_keys": former },
            "task": { "branch": branch, "title": title, "number": number, "set_branch": set },
        }));
        let former: Vec<String> = former.into_iter().map(Into::into).collect();
        rust.push(json!(folder_name(key, &former, branch, title, number, set)));
    }
    let Some(ts) = typescript(&b, &ask) else {
        return;
    };
    assert_eq!(ts.len(), rust.len());
    if let Ok(dump) = std::env::var("HUNTAWAY_GOLDEN_DUMP") {
        std::fs::write(
            dump,
            serde_json::to_string_pretty(&json!({ "ask": ask, "ts": ts, "rust": rust })).unwrap(),
        )
        .unwrap();
    }
    for t in &ts {
        assert!(t.get("failed").is_none(), "the TypeScript failed: {t}");
    }
    for (i, (q, (r, t))) in ask.iter().zip(rust.iter().zip(&ts)).enumerate() {
        if wire.contains(&i) {
            assert_eq!(r.to_string(), t.to_string(), "{q}");
        } else {
            assert_eq!(r, t, "{q}");
        }
    }
    // The board did have each kind of answer.
    let kinds: Vec<&str> = ts
        .iter()
        .filter_map(|v| v.get("worktree").and_then(Value::as_str))
        .collect();
    assert!(
        kinds.contains(&"ok") && kinds.contains(&"gone") && kinds.contains(&"none"),
        "{kinds:?}"
    );
    let _ = Status::Done;
}
