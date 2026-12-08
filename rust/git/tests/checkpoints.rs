//! The cases of apps/server/src/git/Checkpoints.test.ts (huntaway's git/checkpoints tests), with worktrees made by
//! plain git and the task's worktree columns set by hand, on real repositories. A turn's run is what the checkpoints
//! read of it (`TurnRun`, `StartedRun`); its message a `thread_items` row, as the threads area writes it. Left out:
//! "checkpoints through a run" (`RunOutput`, `RunEnds`, `LaunchFacts`: R3.4, R3.5), but for what `rewound` and
//! `cancel_rewind` do themselves. The pure cases (`conversation`, the diff headers, `createsCommit`) are the modules'
//! own tests.

mod common;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{TestBoard, exists, git, write};
use huntaway_git::checkpoints::model::{CheckpointError, ref_name, ref_prefix};
use huntaway_git::checkpoints::{Checkpoints, StartedRun, TurnRun};
use huntaway_protocol::rpc::checkpoints::{TurnRewind, Turns, TurnsAvailable};
use huntaway_store::rows::checkpoint::{CheckpointKind, TurnStatus};
use huntaway_store::rows::json::{DocumentLabel, Rewind, Status, TaskKind, WorktreeState};
use huntaway_store::rows::task::{self, TaskRow};

const AT: &str = "2026-11-12T00:00:00.000Z";

/// git in `dir`, which may clone from a folder (a submodule's).
fn sh(dir: &str, args: &[&str]) -> String {
    let mut all = vec!["-c", "protocol.file.allow=always"];
    all.extend_from_slice(args);
    git(dir, &all)
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn lexists(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn files(dir: &str) -> String {
    sh(dir, &["status", "--porcelain", "--untracked-files=all"])
}

struct Fixture {
    task: String,
    wt: String,
    repo: String,
}

/// A task with a worktree, in a repository whose master has `f.txt`, `gone.txt` and a `.gitignore` for `*.log`,
/// reached through a symlink to it if `link`.
fn task_repo(b: &TestBoard, link: bool, labels: Vec<DocumentLabel>) -> Fixture {
    let repo = b.temp_dir();
    sh(&repo, &["init", "-q", "-b", "master"]);
    let lines: String = (1..=20).map(|i| format!("{i}\n")).collect();
    write(&format!("{repo}/f.txt"), &lines);
    write(&format!("{repo}/gone.txt"), "bye\n");
    write(&format!("{repo}/.gitignore"), "*.log\n");
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-qm", "init"]);
    let mut path = repo.clone();
    if link {
        path = format!("{}/link", b.temp_dir());
        symlink(&repo, &path).unwrap();
    }
    let wt = format!("{}/wt", b.temp_dir());
    sh(
        &path,
        &["worktree", "add", "-q", "-b", "ia/x-1", &wt, "master"],
    );
    let project = b.project_on(&path, "X");
    let t = b.task_with(&project, "Do it", |t| {
        t.status = Status::InProgress;
        t.labels = labels;
        t.use_worktree = true;
        t.worktree_state = WorktreeState::Ready;
        t.worktree_path = Some(wt.clone());
        t.branch = Some("ia/x-1".into());
        t.base_branch = Some("master".into());
    });
    Fixture {
        task: t.id,
        wt,
        repo,
    }
}

fn service(b: &TestBoard, cap: Option<i64>) -> Arc<Checkpoints> {
    Checkpoints::with_cap(
        b.git.clone(),
        b.db.clone(),
        b.board.clone(),
        b.data.clone(),
        b.data.clone(),
        cap.unwrap_or(huntaway_git::checkpoints::model::MAX_CHECKPOINTS),
    )
}

static RUNS: AtomicU64 = AtomicU64::new(0);

/// A user message in the task's thread, as `Threads.userMessage` writes it: its write number.
fn user_message(b: &TestBoard, task: &str, text: &str) -> i64 {
    b.db
        .tx(|tx| -> rusqlite::Result<i64> {
            let n: i64 = tx.query_row(
                "INSERT INTO counters (name, value) VALUES ('thread_write', 1)
                   ON CONFLICT (name) DO UPDATE SET value = value + 1 RETURNING value",
                [],
                |r| r.get(0),
            )?;
            let id = format!("legacy:{n}");
            let data = serde_json::json!({ "id": id, "type": "user_message", "text": text, "created_at": AT });
            tx.execute(
                "INSERT INTO thread_items (task_id, id, pos, type, write_no, data, created_at, updated_at)
                   VALUES (?1, ?2, (SELECT COALESCE(MAX(pos) + 1, 0) FROM thread_items WHERE task_id = ?1),
                     'user_message', ?3, ?4, ?5, ?5)",
                rusqlite::params![task, id, n, data.to_string(), AT],
            )?;
            Ok(n)
        })
        .unwrap()
}

/// A run of the task that's started with a message `text`: the run and the message's write number.
fn start(b: &TestBoard, task: &str, text: &str) -> (TurnRun, i64) {
    let m = user_message(b, task, text);
    let run = TurnRun {
        id: format!("run-{}", RUNS.fetch_add(1, Ordering::Relaxed)),
        task_id: task.to_owned(),
        kind: "prompt".into(),
        write_no: Some(m),
        agent_at: Some(format!("at-{m}")),
    };
    (run, m)
}

fn started(run: &TurnRun) -> StartedRun {
    StartedRun {
        id: run.id.clone(),
        kind: run.kind.clone(),
        created_at: AT.into(),
    }
}

/// A turn of the agent's: its run starts (with its checkpoint), `work` changes the files, and the turn ends.
async fn turn(b: &TestBoard, c: &Checkpoints, task: &str, text: &str, work: impl FnOnce()) -> i64 {
    let (run, m) = start(b, task, text);
    c.before_run(&b.get(task), &started(&run)).await;
    work();
    c.after_turn(&run, TurnStatus::Done);
    c.settled(task).await;
    m
}

async fn turns(c: &Checkpoints, task: &str) -> TurnsAvailable {
    match c.turns(task).await.unwrap() {
        Turns::Available(t) => t,
        Turns::NotAvailable(t) => panic!("no turns: {}", t.reason),
    }
}

fn ok(r: &TurnRewind) -> bool {
    matches!(r, TurnRewind::Ok(_))
}

#[tokio::test]
async fn a_checkpoint_leaves_the_index_branch_and_stashes_alone() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    write(&format!("{wt}/f.txt"), "stashed\n");
    sh(&wt, &["stash", "push", "-q", "-m", "mine"]);
    write(&format!("{wt}/staged.txt"), "s\n");
    sh(&wt, &["add", "staged.txt"]);
    write(&format!("{wt}/f.txt"), "changed\n");
    write(&format!("{wt}/new/untracked.txt"), "u\n");
    write(&format!("{wt}/build.log"), "ignored\n");
    let git_dir = sh(&wt, &["rev-parse", "--absolute-git-dir"]);
    let index = std::fs::read(format!("{git_dir}/index")).unwrap();
    let state = || {
        (
            sh(&wt, &["rev-parse", "HEAD"]),
            sh(&wt, &["branch", "--show-current"]),
            sh(&wt, &["stash", "list", "--format=%H %gs"]),
            files(&wt),
        )
    };
    let before = state();

    let (run, _) = start(&b, &task, "go");
    c.before_run(&b.get(&task), &started(&run)).await;
    let cps = c.settled(&task).await;
    assert_eq!(
        cps.iter()
            .map(|c| (c.kind, c.head.clone()))
            .collect::<Vec<_>>(),
        [(CheckpointKind::Start, Some(before.0.clone()))]
    );
    assert_eq!(
        std::fs::read(format!("{git_dir}/index")).unwrap(),
        index,
        "the index is untouched"
    );
    assert_eq!(state(), before);
    // Everything but ignored files, as it is on disk.
    let tree = sh(&wt, &["ls-tree", "-r", "--name-only", &ref_name(&task, 0)]);
    assert_eq!(
        tree.split('\n').collect::<Vec<_>>(),
        [
            ".gitignore",
            "f.txt",
            "gone.txt",
            "new/untracked.txt",
            "staged.txt"
        ]
    );
    assert_eq!(
        sh(&wt, &["show", &format!("{}:f.txt", ref_name(&task, 0))]),
        "changed"
    );
    let left: Vec<String> = std::fs::read_dir(&git_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        left.iter().all(|e| !e.starts_with("huntaway-")),
        "no scratch index left: {left:?}"
    );

    // Nothing new since: no second one.
    let (run, _) = start(&b, &task, "again");
    c.before_run(&b.get(&task), &started(&run)).await;
    assert_eq!(c.settled(&task).await.len(), 1);
}

#[tokio::test]
async fn a_file_rewritten_in_the_second_the_index_was_written_is_a_change() {
    // HA-237: f.txt is rewritten at the same size and time as the index's entry for it, in the second the worktree's
    // index was written (as the agent's first edit after the checkout can be).
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    sh(&wt, &["config", "core.trustctime", "false"]);
    let second = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let set_time = |path: &str| {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_accessed(second)
                    .set_modified(second),
            )
            .unwrap();
    };
    set_time(&format!("{wt}/f.txt"));
    sh(&wt, &["update-index", "-q", "--refresh"]);
    let index = sh(
        &wt,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    );
    set_time(&index);
    let before = read(&format!("{wt}/f.txt")).unwrap();
    let after = before.replacen("1\n", "x\n", 1);
    assert_eq!(after.len(), before.len());
    turn(&b, &c, &task, "go", || {
        write(&format!("{wt}/f.txt"), &after);
        set_time(&format!("{wt}/f.txt"));
    })
    .await;
    let cp = c.settled(&task).await.pop().unwrap();
    assert_eq!(cp.kind, CheckpointKind::Turn);
    assert_eq!(cp.stats.unwrap().files, 1);
    assert_eq!(
        sh(&wt, &["show", &format!("{}:f.txt", cp.sha)]),
        after.trim()
    );
}

#[tokio::test]
async fn turns_show_their_own_changes_and_a_rewind_restores_the_files() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    b.set(&task, |t| t.session_id = Some("sess".into()));
    write(&format!("{wt}/build.log"), "ignored\n");
    let m1 = turn(&b, &c, &task, "one", || {
        write(&format!("{wt}/f.txt"), "one\n");
        write(&format!("{wt}/a.txt"), "a\n");
        sh(&wt, &["add", "-A"]);
        sh(&wt, &["commit", "-qm", "turn one"]);
        std::fs::remove_file(format!("{wt}/gone.txt")).unwrap();
    })
    .await;
    let head_one = sh(&wt, &["rev-parse", "HEAD"]);
    let m2 = turn(&b, &c, &task, "two", || {
        write(&format!("{wt}/f.txt"), "two\n");
        write(&format!("{wt}/dir/u.txt"), "untracked\n");
        write(&format!("{wt}/build.log"), "ignored, changed\n");
        sh(&wt, &["add", "f.txt"]);
        sh(&wt, &["commit", "-qm", "turn two"]);
        write(&format!("{wt}/a.txt"), "a, changed\n");
    })
    .await;

    let ts = turns(&c, &task).await;
    let (one, two) = (&ts.turns[0], &ts.turns[1]);
    assert_eq!(
        (one.turn, one.message_id, one.text.as_str()),
        (1, Some(m1), "one")
    );
    assert_eq!(
        (two.turn, two.stats.as_ref().map(|s| s.files)),
        (2, Some(3))
    );
    assert_eq!(
        serde_json::to_string(&two.rewind).unwrap(),
        r#"{"ok":true,"conversation":{"ok":true,"fresh":false}}"#
    );
    // Turn 1 started the conversation: going back before it starts a new one.
    assert_eq!(
        serde_json::to_string(&one.rewind).unwrap(),
        r#"{"ok":true,"conversation":{"ok":true,"fresh":true}}"#
    );

    let d = c
        .turn_diff(&task, two.before_n.unwrap(), two.n)
        .await
        .unwrap();
    assert!(
        d.patch.contains("+two") && d.patch.contains("dir/u.txt") && d.patch.contains("a, changed"),
        "{}",
        d.patch
    );
    assert!(
        !d.patch.contains("gone.txt") && !d.patch.contains("build.log"),
        "{}",
        d.patch
    );

    // Back to before turn 2, with its conversation.
    let r = c.rewind(&task, m2, true, false).await.unwrap();
    assert_eq!((r.result.written, r.result.removed), (2, 1));
    assert_eq!(
        (read(&format!("{wt}/f.txt")), read(&format!("{wt}/a.txt"))),
        (Some("one\n".into()), Some("a\n".into()))
    );
    assert!(
        !exists(&format!("{wt}/dir")),
        "the folder it left empty goes too"
    );
    assert_eq!(
        read(&format!("{wt}/build.log")).as_deref(),
        Some("ignored, changed\n"),
        "ignored files are left alone"
    );
    // The branch stays where it was: turn 2's commit is undone in the working tree.
    assert_eq!(sh(&wt, &["rev-parse", "HEAD^"]), head_one);
    assert_eq!(files(&wt), "M f.txt\n D gone.txt");
    let t = b.get(&task);
    assert_eq!(
        t.rewind,
        Some(Rewind {
            turn: 2,
            message_id: m2,
            session: "sess".into(),
            resume_at: Some(format!("at-{m1}")),
            before_turn: None,
            extra: Default::default(),
        })
    );
    assert_eq!(r.task.rewind, t.rewind);
    assert_eq!(
        c.settled(&task)
            .await
            .iter()
            .map(|c| (c.kind, c.stale))
            .collect::<Vec<_>>(),
        [
            (CheckpointKind::Start, 0),
            (CheckpointKind::Turn, 0),
            (CheckpointKind::Turn, 2),
            (CheckpointKind::Rewind, 1)
        ]
    );
    // The files the rewind replaced are kept.
    assert_eq!(
        sh(&wt, &["show", &format!("{}:a.txt", r.result.kept)]),
        "a, changed"
    );
    assert!(
        matches!(
            c.rewind(&task, m2, false, false).await,
            Err(CheckpointError::Invalid { .. })
        ),
        "a stale turn can't be rewound to again"
    );
    // The message, for the composer.
    assert_eq!(
        serde_json::to_string(&r.result.message).unwrap(),
        r#"{"text":"two","auto":false}"#
    );
    // What the thread was told.
    assert!(
        b.notices(&task)
            .iter()
            .any(|n| n == "Rewound to before turn 2: 2 files restored, 1 file removed; the agent's next run goes on from before that message"),
        "{:?}",
        b.notices(&task)
    );

    // The next turn starts from the rewound files.
    turn(&b, &c, &task, "three", || {
        write(&format!("{wt}/c.txt"), "c\n")
    })
    .await;
    let ts = turns(&c, &task).await;
    let three = &ts.turns[2];
    assert_eq!(
        (
            three.turn,
            three.stats.as_ref().map(|s| s.files),
            three.stale
        ),
        (3, Some(1), false)
    );
    assert!(!ok(&ts.turns[1].rewind));

    // Back before turn 1 with the branch: the baseline, on its commit, and a new conversation.
    c.rewind(&task, m1, true, true).await.unwrap();
    assert_ne!(sh(&wt, &["rev-parse", "HEAD"]), head_one);
    assert_eq!(files(&wt), "");
    assert_eq!(read(&format!("{wt}/gone.txt")).as_deref(), Some("bye\n"));
    assert!(!exists(&format!("{wt}/c.txt")) && !exists(&format!("{wt}/a.txt")));
    let t = b.get(&task);
    assert_eq!((t.session_id, t.rewind), (None, None));
}

#[tokio::test]
async fn rewinding_waits_for_the_agent_and_its_reviews() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    let m = turn(&b, &c, &task, "one", || {
        write(&format!("{wt}/a.txt"), "a\n")
    })
    .await;
    b.set(&task, |t| t.running = true);
    match c.rewind(&task, m, false, false).await {
        Err(CheckpointError::Refused { reason, .. }) => {
            assert_eq!(reason.as_str(), "agent_running")
        }
        other => panic!("{other:?}"),
    }
    assert!(!ok(&turns(&c, &task).await.turns[0].rewind));
    // A review of it running in its worktree.
    b.set(&task, |t| t.running = false);
    let parent = b.get(&task);
    let mut review = TaskRow::new("review", parent.profile_id.clone(), "Review", AT);
    review.kind = TaskKind::Review;
    review.parent_id = Some(task.clone());
    review.running = true;
    b.db.tx(|tx| task::insert(tx, &review)).unwrap();
    match c.rewind(&task, m, false, false).await {
        Err(CheckpointError::Refused { detail, .. }) => {
            assert!(detail.contains("review"), "{detail}")
        }
        other => panic!("{other:?}"),
    }
    b.set("review", |t| t.running = false);
    assert!(exists(&format!("{wt}/a.txt")));
    c.rewind(&task, m, false, false).await.unwrap();
    assert!(!exists(&format!("{wt}/a.txt")));
}

#[tokio::test]
async fn files_git_hides_are_left_alone() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    // A submodule, a file marked skip-worktree and one marked assume-unchanged, each changed locally.
    let sub = b.temp_dir();
    sh(&sub, &["init", "-q", "-b", "master"]);
    sh(&sub, &["commit", "-q", "--allow-empty", "-m", "one"]);
    sh(&wt, &["submodule", "add", "-q", &sub, "sub"]);
    write(&format!("{wt}/local.cfg"), "shared\n");
    write(&format!("{wt}/au.txt"), "shared\n");
    sh(&wt, &["add", "-A"]);
    sh(&wt, &["commit", "-qm", "setup"]);
    sh(&wt, &["update-index", "--skip-worktree", "local.cfg"]);
    sh(&wt, &["update-index", "--assume-unchanged", "au.txt"]);
    write(&format!("{wt}/local.cfg"), "mine\n");
    write(&format!("{wt}/au.txt"), "mine\n");
    let m = turn(&b, &c, &task, "one", || {
        sh(
            &format!("{wt}/sub"),
            &["commit", "-q", "--allow-empty", "-m", "two"],
        );
        write(&format!("{wt}/a.txt"), "a\n");
        write(&format!("{wt}/local.cfg"), "mine, changed\n");
    })
    .await;
    let sub_head = sh(&format!("{wt}/sub"), &["rev-parse", "HEAD"]);
    let r = c.rewind(&task, m, false, false).await.unwrap();
    assert!(!exists(&format!("{wt}/a.txt")));
    assert_eq!(r.result.skipped, ["sub"]);
    assert_eq!(
        sh(&format!("{wt}/sub"), &["rev-parse", "HEAD"]),
        sub_head,
        "the submodule's checkout is its own"
    );
    assert_eq!(
        (
            read(&format!("{wt}/local.cfg")),
            read(&format!("{wt}/au.txt"))
        ),
        (Some("mine, changed\n".into()), Some("mine\n".into()))
    );
    assert_eq!(
        sh(&wt, &["ls-files", "-v", "local.cfg", "au.txt"]),
        "h au.txt\nS local.cfg"
    );
}

#[tokio::test]
async fn a_rewind_never_writes_over_what_the_checkpoints_dont_have() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    write(&format!("{wt}/x"), "a file\n");
    write(&format!("{wt}/sub/file"), "a folder\n");
    write(&format!("{wt}/local.cfg"), "old\n");
    let m = turn(&b, &c, &task, "one", || {
        // A file becomes a folder, with an ignored file and another repository in it.
        std::fs::remove_file(format!("{wt}/x")).unwrap();
        write(&format!("{wt}/x/a"), "a\n");
        write(&format!("{wt}/x/keep.log"), "ignored\n");
        write(&format!("{wt}/x/vendor/f"), "theirs\n");
        sh(&format!("{wt}/x/vendor"), &["init", "-q"]);
        sh(&format!("{wt}/x/vendor"), &["add", "f"]);
        sh(&format!("{wt}/x/vendor"), &["commit", "-qm", "v"]);
        write(&format!("{wt}/x/vendor/wip"), "uncommitted\n");
        // A folder becomes another repository.
        std::fs::remove_dir_all(format!("{wt}/sub")).unwrap();
        write(&format!("{wt}/sub/mine"), "mine\n");
        sh(&format!("{wt}/sub"), &["init", "-q"]);
        sh(&format!("{wt}/sub"), &["add", "mine"]);
        sh(&format!("{wt}/sub"), &["commit", "-qm", "s"]);
        // A file the checkpoints had becomes ignored, and changes.
        write(&format!("{wt}/.gitignore"), "*.log\nlocal.cfg\n");
        write(&format!("{wt}/local.cfg"), "new\n");
    })
    .await;
    let r = c.rewind(&task, m, false, false).await.unwrap();
    let mut skipped = r.result.skipped.clone();
    skipped.sort();
    assert_eq!(skipped, ["local.cfg", "sub", "sub/file", "x", "x/vendor"]);
    assert!(!exists(&format!("{wt}/x/a")));
    assert_eq!(
        read(&format!("{wt}/x/keep.log")).as_deref(),
        Some("ignored\n")
    );
    assert_eq!(
        read(&format!("{wt}/x/vendor/wip")).as_deref(),
        Some("uncommitted\n")
    );
    assert!(exists(&format!("{wt}/x/vendor/.git")));
    assert_eq!(
        (
            read(&format!("{wt}/sub/mine")),
            read(&format!("{wt}/sub/file"))
        ),
        (Some("mine\n".into()), None)
    );
    assert_eq!(read(&format!("{wt}/local.cfg")).as_deref(), Some("new\n"));
    assert_eq!(
        read(&format!("{wt}/.gitignore")).as_deref(),
        Some("*.log\n")
    );
}

#[tokio::test]
async fn a_rewind_that_fails_part_way_leaves_the_branch_alone() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    let m = turn(&b, &c, &task, "one", || {
        write(&format!("{wt}/a.txt"), "a\n");
        sh(&wt, &["add", "a.txt"]);
        sh(&wt, &["commit", "-qm", "a"]);
        write(&format!("{wt}/ro/f.txt"), "f\n");
    })
    .await;
    let head = sh(&wt, &["rev-parse", "HEAD"]);
    // A file it can't remove.
    let ro = format!("{wt}/ro");
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    let e = c.rewind(&task, m, false, true).await;
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    match e {
        Err(CheckpointError::Refused { detail, .. }) => assert!(
            detail.contains("part way") && detail.contains(&ref_prefix(&task)),
            "{detail}"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), head);
    // Once it can, it goes through, branch and all.
    c.rewind(&task, m, false, true).await.unwrap();
    assert_eq!(
        sh(&wt, &["rev-parse", "HEAD"]),
        sh(&wt, &["rev-parse", "master"])
    );
    assert_eq!(files(&wt), "");
}

#[tokio::test]
async fn a_rewind_goes_to_before_the_first_turn_a_message_started() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    let (mut run, message) = start(&b, &task, "go");
    c.before_run(&b.get(&task), &started(&run)).await;
    write(&format!("{wt}/a.txt"), "a\n");
    c.after_turn(&run, TurnStatus::Done);
    // The agent goes on by itself (a background task finished), with no message of the user's.
    run.write_no = None;
    write(&format!("{wt}/b.txt"), "b\n");
    c.after_turn(&run, TurnStatus::Done);
    let cps = c.settled(&task).await;
    assert_eq!(
        cps.iter()
            .filter(|c| c.kind == CheckpointKind::Turn)
            .map(|c| (c.turn, c.write_no))
            .collect::<Vec<_>>(),
        [(Some(1), Some(message)), (Some(2), None)]
    );
    c.rewind(&task, message, false, false).await.unwrap();
    assert!(!exists(&format!("{wt}/a.txt")) && !exists(&format!("{wt}/b.txt")));
}

#[tokio::test]
async fn a_rewind_never_follows_a_symlink_out_of_the_worktree() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    let outside = b.temp_dir();
    write(&format!("{outside}/keep.txt"), "keep\n");
    let m = turn(&b, &c, &task, "one", || {
        symlink(&outside, format!("{wt}/out")).unwrap();
        write(&format!("{wt}/d/x.txt"), "x\n");
    })
    .await;
    // A folder the turn made becomes a symlink to the outside afterwards.
    std::fs::remove_dir_all(format!("{wt}/d")).unwrap();
    symlink(&outside, format!("{wt}/d")).unwrap();
    write(&format!("{outside}/x.txt"), "outside\n");
    c.rewind(&task, m, false, false).await.unwrap();
    assert!(!lexists(&format!("{wt}/out")));
    assert_eq!(
        read(&format!("{outside}/keep.txt")).as_deref(),
        Some("keep\n")
    );
    assert_eq!(
        read(&format!("{outside}/x.txt")).as_deref(),
        Some("outside\n")
    );
}

#[tokio::test]
async fn files_a_merge_brought_in_are_left_out_of_a_turn() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, repo } = task_repo(&b, false, vec![]);
    write(&format!("{wt}/mine.txt"), "mine\n");
    sh(&wt, &["add", "-A"]);
    sh(&wt, &["commit", "-qm", "mine"]);
    // Master moves on meanwhile, in the main checkout.
    write(&format!("{repo}/theirs.txt"), "theirs\n");
    write(&format!("{repo}/f.txt"), "master's\n");
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", "theirs"]);
    turn(&b, &c, &task, "merge", || {
        // A merge with a conflict, resolved, and a change of its own.
        write(&format!("{wt}/f.txt"), "branch's\n");
        sh(&wt, &["commit", "-qam", "branch f"]);
        assert!(!common::git_ok(&wt, &["merge", "-q", "master"]));
        let git_dir = sh(&wt, &["rev-parse", "--absolute-git-dir"]);
        assert!(exists(&format!("{git_dir}/MERGE_HEAD")), "a conflict");
        write(&format!("{wt}/f.txt"), "resolved\n");
        sh(&wt, &["add", "f.txt"]);
        sh(&wt, &["commit", "-q", "--no-edit"]);
        write(&format!("{wt}/own.txt"), "own\n");
    })
    .await;
    let one = turns(&c, &task).await.turns[0].clone();
    assert_eq!(one.stats.as_ref().unwrap().excluded, ["theirs.txt"]);
    let d = c
        .turn_diff(&task, one.before_n.unwrap(), one.n)
        .await
        .unwrap();
    assert!(
        d.patch.contains("+resolved")
            && d.patch.contains("own.txt")
            && !d.patch.contains("theirs.txt"),
        "{}",
        d.patch
    );
    assert_eq!(d.excluded, ["theirs.txt"]);
}

#[tokio::test]
async fn files_a_rebase_went_onto_are_left_out_of_a_turn() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, repo } = task_repo(&b, false, vec![]);
    write(&format!("{wt}/mine.txt"), "mine\n");
    sh(&wt, &["add", "-A"]);
    sh(&wt, &["commit", "-qm", "mine"]);
    write(&format!("{repo}/more.txt"), "more\n");
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", "more"]);
    turn(&b, &c, &task, "rebase", || {
        write(&format!("{wt}/own.txt"), "own\n");
        sh(&wt, &["add", "-A"]);
        sh(&wt, &["commit", "-qm", "own"]);
        sh(&wt, &["rebase", "-q", "master"]);
    })
    .await;
    let ts = turns(&c, &task).await;
    let stats = ts.turns[0].stats.clone().unwrap();
    assert_eq!(stats.excluded, ["more.txt"]);
    assert_eq!(stats.files, 1);
    // Pulled in by a fast-forward: all of it is left out.
    write(&format!("{repo}/ff.txt"), "ff\n");
    sh(&repo, &["add", "-A"]);
    sh(&repo, &["commit", "-qm", "ff"]);
    let master = sh(&repo, &["rev-parse", "master"]);
    turn(&b, &c, &task, "ff", || {
        sh(&wt, &["reset", "-q", "--hard", &master]);
    })
    .await;
    let ts = turns(&c, &task).await;
    assert_eq!(ts.turns[1].stats.as_ref().unwrap().files, 2);
}

#[tokio::test]
async fn checkpoints_go_with_the_worktree_in_a_repository_reached_through_a_symlink() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, repo } = task_repo(&b, true, vec![]);
    turn(&b, &c, &task, "one", || {
        write(&format!("{wt}/a.txt"), "a\n")
    })
    .await;
    let refs = || {
        sh(
            &repo,
            &["for-each-ref", "--format=%(refname)", &ref_prefix(&task)],
        )
        .lines()
        .filter(|l| !l.is_empty())
        .count()
    };
    assert_eq!(refs(), 2);
    let link = b.reads.project_of(&b.get(&task)).unwrap().repo_path;
    c.forget(&task, &link).await;
    assert_eq!(refs(), 0);
    assert!(c.settled(&task).await.is_empty());
}

#[tokio::test]
async fn the_oldest_checkpoints_go_past_the_cap() {
    let b = TestBoard::new();
    // A cap of 5 rather than 200, so that it takes 8 turns to go past it rather than 203.
    let c = service(&b, Some(5));
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![]);
    for i in 0..8 {
        let (run, _) = start(&b, &task, &format!("go {i}"));
        write(&format!("{wt}/n.txt"), &format!("{i}\n"));
        c.after_turn(&run, TurnStatus::Done);
    }
    let cps = c.settled(&task).await;
    assert_eq!(cps.len(), 5);
    assert_eq!(cps[0].n, 3);
    let refs = sh(
        &wt,
        &["for-each-ref", "--format=%(refname)", &ref_prefix(&task)],
    );
    let refs: Vec<&str> = refs.split('\n').collect();
    assert_eq!(refs.len(), 5);
    assert!(!refs.contains(&ref_name(&task, 2).as_str()));
}

#[tokio::test]
async fn the_rollback_is_done_with_once_used_or_cancelled() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, .. } = task_repo(&b, false, vec![]);
    let rollback = Rewind {
        turn: 2,
        message_id: 7,
        session: "sess".into(),
        resume_at: Some("u1".into()),
        before_turn: None,
        extra: Default::default(),
    };
    b.set(&task, |t| {
        t.session_id = Some("sess".into());
        t.rewind = Some(rollback.clone());
    });
    assert_eq!(
        huntaway_git::checkpoints::conversation::pending_rewind(&b.get(&task)),
        Some(&rollback)
    );
    c.rewound(&task, Some(&rollback)).await;
    assert_eq!(b.get(&task).rewind, None);
    assert!(
        b.notices(&task)
            .contains(&"The conversation goes on from before turn 2".to_owned())
    );
    // One for another session is not made, and goes too.
    let other = Rewind {
        session: "other".into(),
        ..rollback.clone()
    };
    b.set(&task, |t| t.rewind = Some(other));
    assert_eq!(
        huntaway_git::checkpoints::conversation::pending_rewind(&b.get(&task)),
        None
    );
    c.rewound(&task, None).await;
    assert_eq!(b.get(&task).rewind, None);
    // The user keeps the whole conversation instead.
    b.set(&task, |t| t.rewind = Some(rollback.clone()));
    assert_eq!(c.cancel_rewind(&task).await.unwrap().rewind, None);
}

#[tokio::test]
async fn a_plan_task_that_publishes_only_its_plan_is_plan_only() {
    let b = TestBoard::new();
    let c = service(&b, None);
    let Fixture { task, wt, .. } = task_repo(&b, false, vec![DocumentLabel::Plan]);
    let (run, _) = start(&b, &task, "plan it");
    c.before_run(&b.get(&task), &started(&run)).await;
    b.db.tx(|tx| {
        tx.execute(
            "INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, created_at)
               VALUES ('publish-1', ?1, ?2, 'publish_document', '{}', 'done', '2026-11-12T00:00:01.000Z')",
            rusqlite::params![run.id, task],
        )
    })
    .unwrap();
    c.after_turn(&run, TurnStatus::Done);
    assert!(c.plan_only(&b.get(&task), &started(&run)).await);
    // One that changes the code too isn't.
    let (run2, _) = start(&b, &task, "do it");
    c.before_run(&b.get(&task), &started(&run2)).await;
    write(&format!("{wt}/f.txt"), "2\n");
    c.after_turn(&run2, TurnStatus::Done);
    assert!(!c.plan_only(&b.get(&task), &started(&run2)).await);
}
