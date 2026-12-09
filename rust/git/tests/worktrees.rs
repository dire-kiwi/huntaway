//! apps/server/src/git/Worktrees.test.ts: the setup, teardown and removal cases, on real repositories. Its "a run's
//! launch" cases are the runs area's (`LaunchFacts`), and come with it.

mod common;

use common::*;
use huntaway_git::Removal;
use huntaway_git::worktree::folder::folder_name;
use huntaway_git::worktree::remove::{removable_by_hand, uncommitted};
use huntaway_store::rows::json::{Status, TaskKind, WorktreeState};

fn kept(why: &str) -> Removal {
    Removal::Kept { why: why.into() }
}

fn removed(into: &str) -> Removal {
    Removal::Removed { into: into.into() }
}

#[tokio::test(flavor = "multi_thread")]
async fn sets_a_worktree_up_on_a_branch_of_its_own_that_tracks_nothing_and_says_so() {
    let b = TestBoard::new();
    let repo = b.repo_on_master(None);
    let project = b.project_on(&repo, "X");
    let task = b.set_up(&b.task(&project, "Fix it").id).await.unwrap();
    assert_eq!(
        (
            task.worktree_state,
            task.branch.as_deref(),
            task.base_branch.as_deref()
        ),
        (WorktreeState::Ready, Some("ia/x-1-fix-it"), Some("master"))
    );
    let wt = task.worktree_path.clone().unwrap();
    assert_eq!(wt, format!("{}/1-fix-it", project.worktrees_root));
    assert_eq!(rev(&wt, "HEAD"), rev(&repo, "master"));
    assert!(
        !b.git
            .run(&wt, &["rev-parse", "--abbrev-ref", "@{upstream}"])
            .await
            .unwrap()
            .ok
    );
    assert!(b.notices(&task.id).contains(&format!(
        "Worktree ready at {wt} on branch ia/x-1-fix-it (from master)"
    )));
    // Set up already: nothing more.
    assert_eq!(b.set_up(&task.id).await.unwrap(), task);
}

// HA-262: a worktree whose HEAD had commits on no branch was removed with them.
#[tokio::test(flavor = "multi_thread")]
async fn keeps_a_worktree_with_commits_on_no_branch_unless_forced() {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let (repo, _, task, wt, _) = b.task_with_work().await;
    git(&wt, &["checkout", "-q", "--detach"]);
    git(
        &wt,
        &["commit", "-q", "--allow-empty", "-m", "on no branch"],
    );
    let head = rev(&wt, "HEAD");
    assert!(
        reason(w.teardown(&task.id, false, false, false).await).contains("1 commit on no branch")
    );
    assert!(exists(&wt));
    assert_eq!(b.get(&task.id).worktree_state, WorktreeState::Ready);
    assert_eq!(rev(&wt, "HEAD"), head);
    // Forced, it goes.
    w.teardown(&task.id, false, true, false).await.unwrap();
    assert!(!exists(&wt));
    assert_eq!(b.get(&task.id).worktree_state, WorktreeState::None);
    assert!(exists(&repo));
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_to_tear_down_uncommitted_work_unless_forced_and_deletes_the_branch_when_asked() {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let (repo, _, task, wt, branch) = b.task_with_work().await;
    write(&format!("{wt}/draft"), "uncommitted");
    assert!(
        reason(w.teardown(&task.id, false, false, false).await)
            .contains("worktree has uncommitted changes:\n?? draft")
    );
    let gone = w.teardown(&task.id, false, true, true).await.unwrap();
    assert_eq!(
        (gone.worktree_state, gone.worktree_path, gone.branch),
        (WorktreeState::None, None, None)
    );
    assert!(!git_ok(
        &repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}")
        ]
    ));
    let said = b.notices(&task.id);
    assert!(said.contains(&format!("Deleted branch {branch}")));
    assert!(said.contains(&"Worktree removed".to_owned()));
}

// HA-262: teardown didn't take the task's lock, so a run's setup that started meanwhile took over the folder being
// removed, and its agent was left working in a folder that was then removed.
#[tokio::test(flavor = "multi_thread")]
async fn a_setup_during_a_teardown_waits_for_it_and_sets_the_worktree_up_again() {
    let b = TestBoard::new();
    let (_, project, task, wt, branch) = b.task_with_work().await;
    let pipe = b.fifo();
    b.update_project(&project.id, |p| {
        p.teardown_script = format!("cat {pipe} > /dev/null")
    });
    let tearing_down = b.next_state(&task.id, WorktreeState::TearingDown);
    let (w, id) = (b.worktrees.clone(), task.id.clone());
    let removing = tokio::spawn(async move { w.teardown(&id, false, false, false).await });
    tearing_down.await.unwrap();
    let (w, id) = (b.worktrees.clone(), task.id.clone());
    let setting_up = tokio::spawn(async move { w.setup(&id, false).await });
    release(&pipe).await;
    removing.await.unwrap().unwrap();
    let again = setting_up.await.unwrap().unwrap();
    let now = b.get(&task.id);
    assert_eq!(
        (
            now.worktree_state,
            now.worktree_path.as_deref(),
            now.branch.as_deref()
        ),
        (
            WorktreeState::Ready,
            Some(wt.as_str()),
            Some(branch.as_str())
        )
    );
    assert_eq!(again.worktree_path.as_deref(), Some(wt.as_str()));
    assert!(exists(&format!("{wt}/a")), "set up again from its branch");
}

/// A post-checkout hook that waits on `pipe`: `git worktree add` takes a while.
fn slow_checkout(repo: &str, pipe: &str) {
    let hook = format!("{repo}/.git/hooks/post-checkout");
    huntaway_platform::proc::write_executable(
        &hook,
        format!("#!/bin/sh\ncat {pipe} > /dev/null\n"),
    )
    .unwrap();
}

// HA-262: a task deleted while its worktree was being set up (before the worktree was saved) left the worktree and its
// branch behind. (`TaskDeletion` is the runs area's: here its `Worktrees::for_deletion` and the row's deletion.)
#[tokio::test(flavor = "multi_thread")]
async fn a_task_deleted_while_its_worktree_is_set_up_leaves_neither_behind() {
    let b = TestBoard::new();
    let repo = b.repo_on_master(None);
    let project = b.project_on(&repo, "X");
    let task = b.task(&project, "Do it");
    let pipe = b.fifo();
    slow_checkout(&repo, &pipe);
    let setting_up = b.next_state(&task.id, WorktreeState::SettingUp);
    let (w, id) = (b.worktrees.clone(), task.id.clone());
    let setup = tokio::spawn(async move { w.setup(&id, false).await });
    setting_up.await.unwrap();
    let deleting = {
        let (w, t) = (b.worktrees.clone(), b.get(&task.id));
        tokio::spawn(async move { w.for_deletion(&t, true).await })
    };
    release(&pipe).await;
    let _ = setup.await.unwrap();
    deleting.await.unwrap();
    b.db.tx(|tx| tx.execute("DELETE FROM tasks WHERE id = ?1", [&task.id]))
        .unwrap();
    assert!(b.reads.task(&task.id).is_none());
    let worktrees: Vec<String> = git(&repo, &["worktree", "list", "--porcelain"])
        .lines()
        .filter(|l| l.starts_with("worktree "))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        worktrees,
        vec![format!(
            "worktree {}",
            git(&repo, &["rev-parse", "--show-toplevel"])
        )]
    );
    assert_eq!(git(&repo, &["branch", "--list", "ia/*"]), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn removes_a_done_tasks_worktree_once_merged_and_clean_and_sets_it_up_again_in_the_same_folder()
 {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let (repo, project, task, wt, branch) = b.task_with_work().await;
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        kept("it isn't done")
    );
    b.done(&task.id).await;
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        kept("its work isn't merged into master")
    );
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", &branch]);
    // Untracked files would be lost, even when git status is set not to show them; ignored ones wouldn't matter.
    git(&repo, &["config", "status.showUntrackedFiles", "no"]);
    write(&format!("{wt}/notes"), "n");
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        kept("it has 1 uncommitted or untracked file")
    );
    std::fs::remove_file(format!("{wt}/notes")).unwrap();
    write(&format!("{wt}/target/out"), "o");
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        removed("master")
    );
    assert!(!exists(&wt));
    let t = b.get(&task.id);
    assert_eq!(
        (t.status, t.worktree_state, t.branch.as_deref()),
        (Status::Done, WorktreeState::None, Some(branch.as_str()))
    );
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        kept("it has no worktree")
    );

    // Run again (after a rename), it gets its folder back, on its branch.
    b.set(&task.id, |t| {
        t.title = "Renamed".into();
        t.status = Status::InProgress;
    });
    let t = b.set_up(&task.id).await.unwrap();
    assert_eq!(t.worktree_path.as_deref(), Some(wt.as_str()));
    assert_eq!(
        b.git.current_branch(&wt).await.as_deref(),
        Some(branch.as_str())
    );

    // The project's sweep removes it once it's done again, and leaves other tasks alone.
    let other = b.set_up(&b.task(&project, "Other").id).await.unwrap();
    assert_eq!(w.remove_merged(&project.id).await.unwrap(), vec![]);
    b.done(&task.id).await;
    let results = w.remove_merged(&project.id).await.unwrap();
    assert_eq!(
        results
            .iter()
            .map(|r| (r.task_id.as_str(), r.removed, r.detail.as_str()))
            .collect::<Vec<_>>(),
        vec![(task.id.as_str(), true, "merged into master")]
    );
    assert!(!exists(&wt));
    assert!(exists(other.worktree_path.as_deref().unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_merged_upstream_counts_as_merged() {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let root = b.temp_dir();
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
    git(
        &root,
        &[
            "clone",
            "-q",
            &format!("{root}/origin"),
            &format!("{root}/repo"),
        ],
    );
    let repo = format!("{root}/repo");
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&repo, &["push", "-q", "-u", "origin", "master"]);
    let project = b.project_on(&repo, "X");
    let task = b.set_up(&b.task(&project, "Do it").id).await.unwrap();
    let wt = task.worktree_path.clone().unwrap();
    let branch = task.branch.clone().unwrap();
    git(&wt, &["commit", "-q", "--allow-empty", "-m", "work"]);
    git(&wt, &["push", "-q", "origin", &branch]);
    b.done(&task.id).await;
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        kept("its work isn't merged into master")
    );
    // Merged elsewhere (as a pull request is), so the local master is behind.
    let other = format!("{root}/other");
    git(&root, &["clone", "-q", &format!("{root}/origin"), &other]);
    git(
        &other,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            &format!("origin/{branch}"),
        ],
    );
    git(&other, &["push", "-q", "origin", "master"]);
    // The sweep fetches it.
    let results = w.remove_merged(&project.id).await.unwrap();
    assert_eq!(
        (results[0].removed, results[0].detail.as_str()),
        (true, "merged into origin/master")
    );
    assert!(!exists(&wt));
}

// HA-32: setup took over any folder at the worktree's path, and a forced teardown removed whatever was there when git
// wouldn't, so a shared or misconfigured worktrees folder could cost work kept elsewhere.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_in_the_worktrees_way_is_neither_adopted_nor_removed() {
    let b = TestBoard::new();
    let g = &b.git;
    let repo = b.repo_on_master(None);
    let project = b.project_on(&repo, "X");
    let task = b.task(&project, "fix it");
    // Someone's folder where the task's worktree would go.
    let name = folder_name(
        &project.key,
        &project.former_keys,
        None,
        &task.title,
        task.number,
        None,
    );
    let wt = format!("{}/{name}", project.worktrees_root);
    write(&format!("{wt}/precious"), "mine");
    assert!(reason(b.set_up(&task.id).await).contains("in the way"));
    assert_eq!(read(&format!("{wt}/precious")), "mine");
    let t = b.get(&task.id);
    assert_eq!(
        (t.worktree_state, t.worktree_path),
        (WorktreeState::Error, None),
        "the failure is the task's to show, the folder nobody's"
    );
    assert!(
        b.notices(&task.id)
            .contains(&"Worktree setup failed".to_owned())
    );

    // Only a folder inside the worktrees folder, other than a main checkout, is removed by hand.
    let root = &project.worktrees_root;
    assert!(
        removable_by_hand(g, root, &repo, &wt).await,
        "a stray folder in the worktrees folder"
    );
    assert!(
        !removable_by_hand(g, root, &repo, &repo).await,
        "the repository"
    );
    let parent = &repo[..repo.rfind('/').unwrap()];
    assert!(
        !removable_by_hand(g, root, &repo, parent).await,
        "outside the worktrees folder"
    );
    assert!(
        !removable_by_hand(g, root, &repo, root).await,
        "the worktrees folder itself"
    );
    let checkout = format!("{root}/checkout");
    git(&repo, &["clone", "-q", &repo, &checkout]);
    assert!(
        !removable_by_hand(g, root, &repo, &checkout).await,
        "another main checkout"
    );
}

// HA-341: two projects on one repository whose worktrees share a folder made the same folder for tasks with the same
// number and title, and the second task's setup took over the first's worktree.
#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_of_another_projects_task_isnt_taken_over() {
    let b = TestBoard::new();
    let repo = b.repo_on_master(None);
    let a = b.project_on(&repo, "X");
    let profile = b.reads.profile(&a.profile_id).unwrap();
    let other = b.project_in(&profile, &repo, "Y");
    let other = b.update_project(&other.id, |p| p.worktrees_root = a.worktrees_root.clone());
    let ta = b.set_up(&b.task(&a, "Fix it").id).await.unwrap();
    let ta_wt = ta.worktree_path.clone().unwrap();
    write(&format!("{ta_wt}/work"), "uncommitted");
    let tb = b.task(&other, "Fix it");
    assert!(reason(b.set_up(&tb.id).await).contains("in the way"));
    assert_eq!(b.get(&tb.id).worktree_path, None);
    assert_eq!(read(&format!("{ta_wt}/work")), "uncommitted");
    // Its own worktree from a setup cut short is still taken up again.
    b.set(&ta.id, |t| t.worktree_state = WorktreeState::SettingUp);
    assert_eq!(
        b.set_up(&ta.id).await.unwrap().worktree_path,
        ta.worktree_path
    );
}

// HA-341: a new task whose branch name was taken by another task's branch checked out that branch, with its commits.
#[tokio::test(flavor = "multi_thread")]
async fn a_branch_left_by_another_task_isnt_taken_over() {
    let b = TestBoard::new();
    let repo = b.repo_on_master(None);
    git(&repo, &["branch", "ia/x-1-fix-it"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    git(&repo, &["branch", "-f", "ia/x-1-fix-it", "HEAD"]);
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    let theirs = rev(&repo, "ia/x-1-fix-it");
    let project = b.project_on(&repo, "X");
    let t = b.set_up(&b.task(&project, "Fix it").id).await.unwrap();
    assert_eq!(t.branch.as_deref(), Some("ia/x-1-fix-it-2"));
    assert!(t.worktree_path.as_deref().unwrap().ends_with("1-fix-it-2"));
    assert_eq!(rev(&repo, "ia/x-1-fix-it"), theirs);
    // Set up again, it keeps its own.
    b.set(&t.id, |t| t.worktree_state = WorktreeState::SettingUp);
    assert_eq!(
        b.set_up(&t.id).await.unwrap().branch.as_deref(),
        Some("ia/x-1-fix-it-2")
    );
}

// HA-341: deleting a project read its tasks' worktrees before a setup under way had made one, which was then left
// behind with no project to show it.
#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_project_waits_for_a_worktree_being_set_up() {
    let b = TestBoard::new();
    let repo = b.repo_on_master(None);
    let project = b.project_on(&repo, "X");
    let task = b.task(&project, "Fix it");
    let pipe = b.fifo();
    slow_checkout(&repo, &pipe);
    let setting_up = b.next_state(&task.id, WorktreeState::SettingUp);
    let (w, id) = (b.worktrees.clone(), task.id.clone());
    let setup = tokio::spawn(async move { w.setup(&id, false).await });
    setting_up.await.unwrap();
    let (w, id) = (b.worktrees.clone(), project.id.clone());
    let deleting = tokio::spawn(async move { w.delete_project(&id).await });
    release(&pipe).await;
    let _ = setup.await.unwrap();
    deleting.await.unwrap().unwrap();
    assert!(
        !exists(&format!("{}/1-fix-it", project.worktrees_root)),
        "its worktree was left behind"
    );
    // Its branch is kept: no committed work is lost.
    assert_eq!(
        git(
            &repo,
            &["branch", "--list", "--format=%(refname:short)", "ia/*"]
        ),
        "ia/x-1-fix-it"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_profile_removes_its_projects_worktrees_first_keeping_their_branches() {
    let b = TestBoard::new();
    let (repo, project, task, wt, branch) = b.task_with_work().await;
    write(&format!("{wt}/draft"), "uncommitted");
    b.worktrees
        .delete_profile(&project.profile_id)
        .await
        .unwrap();
    assert!(!exists(&wt));
    assert!(b.reads.task(&task.id).is_none());
    assert_eq!(
        git(
            &repo,
            &["branch", "--list", "--format=%(refname:short)", "ia/*"]
        ),
        branch
    );
    let listed = git(&repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        listed
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_project_is_refused_while_its_agents_run() {
    let b = TestBoard::new();
    let (_, project, task, wt, _) = b.task_with_work().await;
    b.set(&task.id, |t| t.running = true);
    let refused = b.worktrees.delete_project(&project.id).await.unwrap_err();
    assert_eq!(
        refused,
        huntaway_git::board::DeleteRefused::Conflict {
            reason: "agent_running".into(),
            detail: "1 of the project's agents is running; stop them first".into()
        }
    );
    assert!(exists(&wt));
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_what_the_teardown_script_leaves() {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let (repo, project, task, wt, branch) = b.task_with_work().await;
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", &branch]);
    b.done(&task.id).await;
    b.update_project(&project.id, |p| {
        p.teardown_script = "printf backup > notes".into()
    });
    assert!(reason(w.remove_if_merged(&task.id, true).await).contains("notes"));
    assert_eq!(read(&format!("{wt}/notes")), "backup");
    assert_eq!(b.get(&task.id).worktree_state, WorktreeState::Ready);
    // The sweep says why.
    std::fs::remove_file(format!("{wt}/notes")).unwrap();
    let results = w.remove_merged(&project.id).await.unwrap();
    assert!(!results[0].removed);
    assert!(
        results[0]
            .detail
            .contains("teardown script left uncommitted changes")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_it_while_a_reviewer_works_in_it() {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let (repo, project, task, wt, branch) = b.task_with_work().await;
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", &branch]);
    let reviewer = b.task_with(&project, "Review", |t| {
        t.use_worktree = false;
        t.kind = TaskKind::Review;
        t.parent_id = Some(task.id.clone());
        t.running = true;
    });
    b.done(&task.id).await;
    assert!(w.agent_in_worktree(&task.id));
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        kept("an agent is working in it")
    );
    assert!(exists(&wt));
    // Nor is it set up or torn down by hand meanwhile.
    assert_eq!(
        reason(w.teardown(&task.id, true, true, false).await),
        "AgentInWorktree"
    );
    b.set(&reviewer.id, |t| t.running = false);
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        removed("master")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_changes_git_status_is_told_to_skip() {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let g = &b.git;
    let (repo, project, task, wt, branch) = b.task_with_work().await;
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", &branch]);
    b.done(&task.id).await;
    // Marked but unchanged, it's clean.
    git(&wt, &["update-index", "--assume-unchanged", "a"]);
    git(&wt, &["update-index", "--skip-worktree", ".gitignore"]);
    assert_eq!(uncommitted(g, &wt, false).await.unwrap(), "");
    for (file, mark) in [("a", "assume-unchanged"), (".gitignore", "skip-worktree")] {
        write(&format!("{wt}/{file}"), "local edit");
        assert!(
            uncommitted(g, &wt, false)
                .await
                .unwrap()
                .contains(&format!("{file} (marked {mark})"))
        );
        assert_eq!(
            w.remove_if_merged(&task.id, true).await.unwrap(),
            kept("it has 1 uncommitted or untracked file")
        );
        assert_eq!(read(&format!("{wt}/{file}")), "local edit");
        git(&wt, &["update-index", &format!("--no-{mark}"), file]);
        git(&wt, &["checkout", "--", file]);
    }
    // The sweep keeps it too.
    git(&wt, &["update-index", "--assume-unchanged", "a"]);
    write(&format!("{wt}/a"), "local edit");
    let results = w.remove_merged(&project.id).await.unwrap();
    assert_eq!(
        (results[0].removed, results[0].detail.as_str()),
        (false, "it has 1 uncommitted or untracked file")
    );
    // A skip-worktree file that isn't there (as in a sparse checkout) has nothing to lose.
    git(&wt, &["update-index", "--no-assume-unchanged", "a"]);
    git(&wt, &["checkout", "--", "a"]);
    git(&wt, &["update-index", "--skip-worktree", "a"]);
    std::fs::remove_file(format!("{wt}/a")).unwrap();
    assert_eq!(
        w.remove_if_merged(&task.id, true).await.unwrap(),
        removed("master")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_a_marked_file_whose_executable_bit_changed_by_hand_or_by_the_teardown_script() {
    let b = TestBoard::new();
    let w = &b.worktrees;
    let g = &b.git;
    let (repo, project, task, wt, branch) = b.task_with_work().await;
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", &branch]);
    b.done(&task.id).await;
    git(&wt, &["update-index", "--assume-unchanged", "a"]);
    sh("chmod", &["755", &format!("{wt}/a")]);
    let results = w.remove_merged(&project.id).await.unwrap();
    assert_eq!(
        (results[0].removed, results[0].detail.as_str()),
        (false, "it has 1 uncommitted or untracked file")
    );
    sh("chmod", &["644", &format!("{wt}/a")]);
    assert_eq!(uncommitted(g, &wt, false).await.unwrap(), "");
    // ...by the teardown script.
    b.update_project(&project.id, |p| p.teardown_script = "chmod +x a".into());
    assert!(
        reason(w.remove_if_merged(&task.id, true).await).contains("a (marked assume-unchanged)")
    );
    assert_eq!(b.get(&task.id).worktree_state, WorktreeState::Ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn repairs_a_worktree_left_half_set_up_or_half_removed_by_a_server_that_stopped() {
    let b = TestBoard::new();
    let (_, project, task, wt, _) = b.task_with_work().await;
    let other = b.task(&project, "Other");
    let gone = b.task(&project, "Gone");
    b.set(&task.id, |t| t.worktree_state = WorktreeState::TearingDown);
    b.set(&other.id, |t| t.worktree_state = WorktreeState::SettingUp);
    b.set(&gone.id, |t| {
        t.worktree_state = WorktreeState::TearingDown;
        t.worktree_path = Some(format!("{wt}-gone"));
    });
    b.worktrees.recover().await;
    assert_eq!(b.get(&task.id).worktree_state, WorktreeState::Ready);
    let o = b.get(&other.id);
    assert_eq!(
        (o.worktree_state, o.worktree_error.as_deref()),
        (
            WorktreeState::Error,
            Some("the server stopped while the worktree was being set up")
        )
    );
    let g = b.get(&gone.id);
    assert_eq!(
        (g.worktree_state, g.worktree_path),
        (WorktreeState::None, None)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setup_goes_on_when_its_caller_stops_waiting() {
    let b = TestBoard::new();
    let repo = b.repo_on_master(None);
    let project = b.project_on(&repo, "X");
    let task = b.task(&project, "Fix it");
    let pipe = b.fifo();
    slow_checkout(&repo, &pipe);
    let setting_up = b.next_state(&task.id, WorktreeState::SettingUp);
    let ready = b.next_state(&task.id, WorktreeState::Ready);
    let (w, id) = (b.worktrees.clone(), task.id.clone());
    let caller = tokio::spawn(async move { w.setup(&id, false).await });
    setting_up.await.unwrap();
    // A launch stopped meanwhile: the setup carries on to its end.
    caller.abort();
    release(&pipe).await;
    ready.await.unwrap();
    assert!(exists(&format!("{}/1-fix-it", project.worktrees_root)));
}
