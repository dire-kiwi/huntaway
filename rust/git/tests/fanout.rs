//! review/Fanout.test.ts' cases (the old review/fanout.test.ts): comparing tasks made from one prompt and picking one,
//! with real worktrees, a bare `origin`, and the fake gh (src/bin/fake-gh.rs) for closing pull requests.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::{GIT_ENV, TestBoard, exists, git, git_ok, write};
use huntaway_board::{Areas, Fail};
use huntaway_git::Git;
use huntaway_git::fanout::{Fanout, NoRuns, StopWait};
use huntaway_git::github::access::GitHubAccessLive;
use huntaway_git::github::gh::{Gh, GhConfig};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::fanout::{
    PickFanout, PickOutcomeBranch as B, PickOutcomePr as Pr, PickOutcomePushedBranch as Up,
    PickOutcomeWorktree as W,
};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::json::{Resolution, Status};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A fake GitHub in a temp folder: its state's file and the `gh` that answers from it.
struct FakeGitHub {
    _dir: TempDir,
    path: PathBuf,
    bin: String,
}

impl FakeGitHub {
    fn new(state: Value) -> FakeGitHub {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("github.json");
        std::fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        let bin = dir.path().join("gh");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='{}' exec '{}' \"$@\"\n",
                path.display(),
                env!("CARGO_BIN_EXE_fake-gh")
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGitHub {
            bin: bin.to_string_lossy().into_owned(),
            _dir: dir,
            path,
        }
    }

    fn state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(&self.path).unwrap()).unwrap()
    }

    fn update(&self, f: impl FnOnce(&mut Value)) {
        let mut s = self.state();
        f(&mut s);
        std::fs::write(&self.path, serde_json::to_string(&s).unwrap()).unwrap();
    }

    /// `pr close` calls: their arguments and who they were made as.
    fn closes(&self) -> Vec<(String, String)> {
        self.state()["calls"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|c| c["args"][0] == "pr" && c["args"][1] == "close")
            .map(|c| {
                let args: Vec<&str> = c["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap())
                    .collect();
                (args.join(" "), c["as"].as_str().unwrap_or("").to_owned())
            })
            .collect()
    }
}

/// A board whose gh is the fake GitHub (`me` its account), agents given 300 ms to stop.
struct Board {
    b: TestBoard,
    fake: FakeGitHub,
    fanout: Fanout,
    root: TempDir,
}

fn board() -> Board {
    let fake = FakeGitHub::new(json!({
        "accounts": [{ "host": "github.com", "login": "me", "token": "tok-me", "active": true }]
    }));
    let root = tempfile::tempdir().unwrap();
    let mut agent_env: Vec<(String, Option<String>)> = GIT_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    agent_env.push(("PATH".into(), std::env::var("PATH").ok()));
    let gh = Arc::new(Gh::new(
        GhConfig {
            gh_bin: fake.bin.clone(),
            path: std::env::var("PATH").unwrap_or_default(),
            cache_dir: root.path().join("cache"),
            data_dir: root.path().join("data"),
            exe: None,
            home: root.path().to_string_lossy().into_owned(),
            agent_env: agent_env.clone(),
        },
        Git::new(agent_env),
    ));
    let b = TestBoard::with(
        Arc::new(GitHubAccessLive { gh: gh.clone() }),
        Some("/dev/null".into()),
    );
    let areas = Arc::new(Areas::new(
        b.db.clone(),
        DataDir::at(&b.data),
        PathBuf::from(&b.data),
        true,
    ));
    let mut fanout = Fanout::new(gh, b.base.clone(), b.worktrees.clone(), areas);
    fanout.stop_wait = StopWait {
        wait: Duration::from_millis(300),
        every: Duration::from_millis(20),
    };
    Board {
        b,
        fake,
        fanout,
        root,
    }
}

struct FannedOut {
    repo: String,
    origin: String,
    project: ProjectRow,
    tasks: Vec<TaskRow>,
    root: String,
}

/// A repository (on master, pushed to a bare `origin`) with three tasks made from one prompt, each with a worktree
/// and a commit of its own.
async fn fanned_out(b: &TestBoard) -> FannedOut {
    let root = b.temp_dir();
    let (repo, origin) = (format!("{root}/repo"), format!("{root}/origin.git"));
    std::fs::create_dir_all(&repo).unwrap();
    git(&root, &["init", "-q", "--bare", "-b", "master", &origin]);
    git(&repo, &["init", "-q", "-b", "master"]);
    write(&format!("{repo}/readme"), "hi\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    git(&repo, &["remote", "add", "origin", &origin]);
    git(&repo, &["push", "-q", "-u", "origin", "master"]);
    let project = b.project_on(&repo, "X");
    let mut tasks = vec![];
    for model in ["opus", "sonnet", "haiku"] {
        let t = b.task_with(&project, "Do it", |t| {
            t.model = Some(model.into());
            t.fanout_id = Some("f-1".into());
        });
        let ready = b.set_up(&t.id).await.unwrap();
        let wt = ready.worktree_path.clone().unwrap();
        write(&format!("{wt}/{model}"), &format!("{model}\n"));
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-qm", model]);
        tasks.push(ready);
    }
    FannedOut {
        repo,
        origin,
        project,
        tasks,
        root,
    }
}

fn has_ref(dir: &str, r: &str) -> bool {
    git_ok(dir, &["rev-parse", "--verify", "--quiet", r])
}

fn opts(v: Value) -> PickFanout {
    serde_json::from_value(v).unwrap()
}

fn branch(t: &TaskRow) -> String {
    t.branch.clone().unwrap()
}

fn wt(t: &TaskRow) -> String {
    t.worktree_path.clone().unwrap()
}

// lists_how_long_each_ran_and_what_is_uncommitted
#[tokio::test]
async fn lists_how_long_each_ran_and_what_is_uncommitted() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let (a, b, c) = (&f.tasks[0], &f.tasks[1], &f.tasks[2]);
    write(&format!("{}/loose", wt(b)), "x");
    git(&wt(b), &["push", "-q", "-u", "origin", &branch(b)]);
    x.b.db
        .tx(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO runs (id, task_id, kind, status, created_at, ended_at) VALUES
                 ('r1', '{0}', 'prompt', 'exited', '2026-01-01T10:00:00.000Z', '2026-01-01T10:01:30.000Z'),
                 ('r2', '{0}', 'prompt', 'exited', '2026-01-01T11:00:00.000Z', '2026-01-01T11:00:30.000Z')",
                a.id
            ))
        })
        .unwrap();
    let got = x.fanout.facts(&c.id).await.unwrap();
    assert_eq!(
        got.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
        f.tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>()
    );
    assert_eq!((got[0].run_secs.round(), got[0].runs), (120.0, 2));
    assert_eq!(
        (got[1].uncommitted.clone(), got[1].uncommitted_count),
        (vec!["?? loose".to_owned()], 1)
    );
    assert_eq!(got[1].pushed, Some(format!("origin/{}", branch(b))));
    assert!(got[0].uncommitted.is_empty());
    assert_eq!(got[0].pushed, None);
    assert_eq!(got[0].branch, a.branch);
}

// picking_one_completes_the_others_and_keeps_uncommitted_work
#[tokio::test]
async fn picking_one_completes_the_others_and_keeps_uncommitted_work() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let (a, b, c) = (&f.tasks[0], &f.tasks[1], &f.tasks[2]);
    let c_wt = wt(c);
    write(&format!("{c_wt}/draft"), "not committed");
    let r = x
        .fanout
        .pick(&NoRuns, &a.id, &opts(json!({})))
        .await
        .unwrap()
        .results;
    assert_eq!(r.len(), 2);
    assert_eq!(
        (
            r[0].key.as_str(),
            r[0].completed,
            r[0].worktree,
            r[0].branch,
            r[0].pr
        ),
        ("X-2", true, W::Removed, B::Kept, Pr::None)
    );
    assert_eq!((r[1].completed, r[1].worktree), (true, W::Kept));
    assert!(r[1].notes[0].contains("uncommitted"), "{:?}", r[1].notes);
    for t in [b, c] {
        let now = x.b.get(&t.id);
        assert_eq!(
            (now.status, now.resolution),
            (Status::Done, Some(Resolution::NotDone))
        );
    }
    // Picked, it stays as it was; the others' commits are still on their branches.
    assert_eq!(x.b.get(&a.id).status, a.status);
    assert!(exists(&wt(a)));
    assert!(!exists(&wt(b)));
    assert!(exists(&format!("{c_wt}/draft")));
    assert!(has_ref(&f.repo, &format!("refs/heads/{}", branch(b))));
    assert!(
        x.b.notices(&b.id)
            .iter()
            .any(|n| n.contains("X-1, made from the same prompt, was picked"))
    );

    // A task completed as not done isn't picked over the one that was, until it's moved out of Done.
    match x.fanout.pick(&NoRuns, &b.id, &opts(json!({}))).await {
        Err(Fail::Error(RpcError::Conflict { .. })) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(x.b.get(&a.id).status, a.status);

    // Asked again to discard what's uncommitted and delete the branches: the ones done already are cleaned up too.
    let r = x
        .fanout
        .pick(
            &NoRuns,
            &a.id,
            &opts(json!({ "delete_branches": true, "discard_uncommitted": true })),
        )
        .await
        .unwrap()
        .results;
    assert_eq!(
        (r[0].completed, r[0].worktree, r[0].branch),
        (false, W::None, B::Deleted)
    );
    assert_eq!((r[1].worktree, r[1].branch), (W::Removed, B::Deleted));
    assert!(r[1].notes.is_empty(), "{:?}", r[1].notes);
    assert!(!exists(&c_wt));
    for t in [b, c] {
        assert!(!has_ref(&f.repo, &format!("refs/heads/{}", branch(t))));
        assert_eq!(x.b.get(&t.id).branch, None);
    }
    assert!(has_ref(&f.repo, &format!("refs/heads/{}", branch(a))));
}

// deletes_pushed_branches_and_closes_pull_requests_only_when_asked, and HA-262's
// closing_a_pull_request_as_an_account_leaves_no_copy_of_its_token
#[tokio::test]
async fn deletes_pushed_branches_and_closes_pull_requests_only_when_asked_as_the_tasks_account() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let (a, b, c) = (&f.tasks[0], &f.tasks[1], &f.tasks[2]);
    x.b.update_profile(&f.project.profile_id, |p| {
        p.github_account = Some("me".into())
    });
    for t in [b, c] {
        git(&wt(t), &["push", "-q", "-u", "origin", &branch(t)]);
    }
    let pr = "https://github.com/o/r/pull/7";
    x.b.set(&b.id, |t| t.pr_url = Some(pr.into()));

    // Branches deleted, pull requests kept open: the pull request's branch is kept, here and where it's pushed.
    let r = x
        .fanout
        .pick(&NoRuns, &a.id, &opts(json!({ "delete_branches": true })))
        .await
        .unwrap()
        .results;
    assert_eq!(
        (r[0].branch, r[0].pushed_branch, r[0].pr),
        (B::Kept, Up::Kept, Pr::Kept)
    );
    assert!(
        r[0].notes[0].contains("its pull request is still open"),
        "{:?}",
        r[0].notes
    );
    assert_eq!((r[1].branch, r[1].pushed_branch), (B::Deleted, Up::Deleted));
    let b1 = format!("refs/heads/{}", branch(b));
    assert!(has_ref(&f.origin, &b1) && has_ref(&f.repo, &b1));
    assert!(!has_ref(&f.origin, &format!("refs/heads/{}", branch(c))));
    assert_eq!(x.fake.closes(), vec![]);
    // So the board still offers to delete it.
    assert_eq!(
        x.fanout.facts(&a.id).await.unwrap()[1].pushed,
        Some(format!("origin/{}", branch(b)))
    );

    // Asked to close it on a later pick, it's closed (the fake has no such pull request: a route says it closed),
    // and then its branch goes too, from both.
    x.fake.update(|s| {
        s["routes"] = json!({ format!("pr close {pr}"): { "stdout": "" } });
    });
    let r = x
        .fanout
        .pick(
            &NoRuns,
            &a.id,
            &opts(json!({ "close_prs": true, "delete_branches": true })),
        )
        .await
        .unwrap()
        .results;
    assert_eq!(
        (r[0].pr, r[0].branch, r[0].pushed_branch, r[0].notes.clone()),
        (Pr::Closed, B::Deleted, Up::Deleted, vec![])
    );
    assert_eq!(
        x.fake.closes(),
        vec![(format!("pr close {pr}"), "me".to_owned())]
    );
    assert!(!(has_ref(&f.origin, &b1) || has_ref(&f.repo, &b1)));
    assert!(has_ref(&f.repo, &format!("refs/heads/{}", branch(a))));
    // HA-262: the account's gh config (its token) isn't left on disk.
    let cache = x.root.path().join("cache/huntaway/gh-account");
    let left: Vec<_> = std::fs::read_dir(&cache)
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
}

// HA-51 review: a_pushed_branch_that_cant_be_deleted_is_deleted_by_picking_again
#[tokio::test]
async fn deletes_a_pushed_branch_that_couldnt_be_deleted_by_picking_again() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let (a, b) = (&f.tasks[0], &f.tasks[1]);
    git(&wt(b), &["push", "-q", "-u", "origin", &branch(b)]);
    let hook = format!("{}/hooks/pre-receive", f.origin);
    write(&hook, "#!/bin/sh\necho no deleting >&2\nexit 1\n");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let delete = opts(json!({ "delete_branches": true }));
    let r = x
        .fanout
        .pick(&NoRuns, &a.id, &delete)
        .await
        .unwrap()
        .results[0]
        .clone();
    assert_eq!(
        (r.worktree, r.branch, r.pushed_branch),
        (W::Removed, B::Kept, Up::Kept)
    );
    assert!(r.notes[0].contains("no deleting"), "{:?}", r.notes);
    let b1 = format!("refs/heads/{}", branch(b));
    assert!(has_ref(&f.repo, &b1) && has_ref(&f.origin, &b1));
    std::fs::remove_file(&hook).unwrap();
    let r = x
        .fanout
        .pick(&NoRuns, &a.id, &delete)
        .await
        .unwrap()
        .results[0]
        .clone();
    assert_eq!(
        (r.branch, r.pushed_branch, r.notes.clone()),
        (B::Deleted, Up::Deleted, vec![])
    );
    assert!(!(has_ref(&f.repo, &b1) || has_ref(&f.origin, &b1)));
}

// HA-341: a_branch_tracking_another_branch_doesnt_get_that_branch_deleted
#[tokio::test]
async fn doesnt_delete_the_branch_a_tasks_branch_tracks_under_another_name() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let (a, b) = (&f.tasks[0], &f.tasks[1]);
    git(
        &wt(b),
        &["push", "-q", "-u", "origin", "HEAD:refs/heads/release"],
    );
    x.fanout
        .pick(&NoRuns, &a.id, &opts(json!({ "delete_branches": true })))
        .await
        .unwrap();
    assert!(
        has_ref(&f.origin, "refs/heads/release"),
        "the branch it tracked was deleted"
    );
    assert!(
        !has_ref(&f.repo, &format!("refs/heads/{}", branch(b))),
        "its own branch is still deleted"
    );
}

// HA-51 review: a_worktree_with_commits_on_no_branch_is_kept
#[tokio::test]
async fn keeps_a_worktree_with_commits_on_no_branch() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let (a, b) = (&f.tasks[0], &f.tasks[1]);
    let w = wt(b);
    git(&w, &["checkout", "-q", "--detach"]);
    write(&format!("{w}/loose"), "x");
    git(&w, &["add", "."]);
    git(&w, &["commit", "-qm", "detached"]);
    let facts = x.fanout.facts(&a.id).await.unwrap();
    assert_eq!(
        (
            facts[1].stray_commits,
            facts[1].uncommitted_count,
            facts[2].stray_commits
        ),
        (1, 0, 0)
    );
    let all =
        opts(json!({ "delete_branches": true, "discard_uncommitted": true, "close_prs": true }));
    let r = x.fanout.pick(&NoRuns, &a.id, &all).await.unwrap().results;
    assert_eq!(
        (r[0].completed, r[0].worktree, r[0].branch),
        (true, W::Kept, B::Kept)
    );
    assert!(
        r[0].notes[0].contains("1 commit on no branch"),
        "{:?}",
        r[0].notes
    );
    assert!(exists(&format!("{w}/loose")));
    assert_eq!((r[1].worktree, r[1].branch), (W::Removed, B::Deleted));
}

// one_whose_agent_does_not_stop_is_left_as_it_is
#[tokio::test]
async fn leaves_one_whose_agent_doesnt_stop_as_it_is() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let (a, b) = (&f.tasks[0], &f.tasks[1]);
    // A task marked running whose run never ends (no agent to stop).
    x.b.set(&b.id, |t| t.running = true);
    let all =
        opts(json!({ "delete_branches": true, "discard_uncommitted": true, "close_prs": true }));
    let r = x.fanout.pick(&NoRuns, &a.id, &all).await.unwrap().results;
    assert_eq!(
        (r[0].completed, r[0].worktree, r[0].branch),
        (false, W::Kept, B::Kept)
    );
    assert!(
        r[0].notes[0].contains("didn't stop in time"),
        "{:?}",
        r[0].notes
    );
    assert_eq!(x.b.get(&b.id).status, b.status);
    assert!(exists(&wt(b)));
    assert_eq!((r[1].completed, r[1].worktree), (true, W::Removed));
}

// only_the_profiles_own_tasks_are_picked_over
#[tokio::test]
async fn picks_over_the_profiles_own_tasks_only() {
    let x = board();
    let f = fanned_out(&x.b).await;
    let a = &f.tasks[0];
    // Another profile's task with the same fanout id.
    let other = x.b.profile("q");
    let other_repo = format!("{}/other", f.root);
    std::fs::create_dir_all(&other_repo).unwrap();
    let p = x.b.project_in(&other, &other_repo, "Y");
    let theirs = x.b.task_with(&p, "Theirs", |t| {
        t.fanout_id = Some("f-1".into());
        t.use_worktree = false;
    });
    assert_eq!(x.fanout.facts(&a.id).await.unwrap().len(), 3);
    assert_eq!(
        x.fanout
            .pick(&NoRuns, &a.id, &opts(json!({})))
            .await
            .unwrap()
            .results
            .len(),
        2
    );
    assert_eq!(x.b.get(&theirs.id).status, theirs.status);
    // And theirs alone has nothing to be picked over.
    let refused = |r: Result<_, Fail>| match r {
        Err(Fail::Error(RpcError::Invalid { field, .. })) => assert_eq!(field, "fanout_id"),
        Ok(_) => panic!("it was picked"),
        Err(e) => panic!("{e:?}"),
    };
    refused(
        x.fanout
            .pick(&NoRuns, &theirs.id, &opts(json!({})))
            .await
            .map(|_| ()),
    );
    // A task that wasn't made from one prompt with others isn't compared.
    let alone = x.b.task_with(&p, "Alone", |t| t.use_worktree = false);
    refused(x.fanout.facts(&alone.id).await.map(|_| ()));
}
