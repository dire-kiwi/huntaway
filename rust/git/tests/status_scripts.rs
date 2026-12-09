//! apps/server/src/git/StatusScripts.test.ts: a project's scripts on a task's status changes, run in the background, a
//! task's in order. The reactor's part (calling `changed` on every status move, in commit order) is played by `move_to`.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use huntaway_git::status_scripts::StatusScripts;
use huntaway_git::worktree::scripts::run_script;
use huntaway_protocol::contracts::{Status, Task};
use huntaway_store::rows::json;
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

struct Fixture {
    b: TestBoard,
    dir: String,
    project: ProjectRow,
    task: TaskRow,
    scripts: Arc<StatusScripts>,
    /// The reactor's order: one change, and its `changed`, at a time.
    order: Mutex<()>,
}

/// A project on a folder that isn't a repository, and a task in it.
fn project_and_task() -> Fixture {
    let b = TestBoard::new();
    let dir = b.temp_dir();
    let profile = b.profile("p");
    let mut project = b.project_in(&profile, &dir, "X");
    project = b.update_project(&project.id, |p| p.base_branch = None);
    let task = b.task_with(&project, "Do it", |t| t.use_worktree = false);
    let scripts = StatusScripts::new(
        b.reads.clone(),
        b.board.clone(),
        b.data.clone(),
        b.git.agent_env().clone(),
    );
    Fixture {
        b,
        dir,
        project,
        task,
        scripts,
        order: Mutex::new(()),
    }
}

impl Fixture {
    /// The task as the reactor's changes have it.
    fn wire(&self, row: TaskRow) -> Task {
        self.b
            .db
            .read(|c| huntaway_board::wire::one_task(c, row))
            .unwrap()
    }

    fn change(&self, f: impl FnOnce(&mut TaskRow)) {
        let _one = self.order.lock().unwrap();
        let before = self.wire(self.b.get(&self.task.id));
        let after = self.wire(self.b.set(&self.task.id, f));
        self.scripts.changed(after, before.status);
    }

    fn move_to(&self, status: Status) {
        self.change(|t| t.status = json::Status::parse(status.as_str()).unwrap());
    }

    fn rename(&self, title: &str) {
        self.change(|t| t.title = title.into());
    }

    fn update(&self, f: impl FnOnce(&mut ProjectRow)) {
        self.b.update_project(&self.project.id, f);
    }

    fn notices(&self) -> Vec<Notice> {
        self.b.notices_of(&self.task.id)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_the_status_script_for_each_status_change_in_order() {
    let f = project_and_task();
    let log = format!("{}/log", f.dir);
    f.update(|p| {
        p.status_script =
            format!("echo \"$IA_TASK_KEY $IA_OLD_STATUS $IA_NEW_STATUS $PWD\" >> {log}\necho moved")
    });
    f.move_to(Status::InProgress);
    // Not a status change.
    f.rename("Renamed");
    f.move_to(Status::InProgress);
    f.move_to(Status::InReview);
    f.move_to(Status::Done);
    f.scripts.idle().await;
    let key = format!("X-{}", f.task.number);
    let dir = &f.dir;
    assert_eq!(
        read(&log),
        format!(
            "{key} todo in_progress {dir}\n{key} in_progress in_review {dir}\n{key} in_review done {dir}\n"
        )
    );
    let ev = f.notices();
    assert_eq!(ev.len(), 3);
    assert_eq!(
        (ev[0].text.as_str(), ev[0].detail.as_deref()),
        ("Status script ran (To do → In progress)", Some("moved"))
    );
    // A failing script says so in the thread.
    f.update(|p| p.status_script = "echo nope >&2; exit 3".into());
    f.move_to(Status::Todo);
    f.scripts.idle().await;
    let last = f.notices().pop().unwrap();
    assert_eq!(
        (last.level, last.text.as_str()),
        ("warning", "Status script failed (Done → To do)")
    );
    assert!(last.detail.unwrap().contains("nope"));
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_a_columns_script_when_a_task_moves_into_its_column_after_the_status_script() {
    let f = project_and_task();
    let log = format!("{}/log", f.dir);
    f.update(|p| {
        p.status_scripts.insert(
            "done".into(),
            format!("echo \"done $IA_OLD_STATUS\" >> {log}").into(),
        );
        p.status_scripts
            .insert("in_review".into(), format!("echo review >> {log}").into());
    });
    for s in [
        Status::InProgress,
        Status::InReview,
        Status::InProgress,
        Status::Done,
    ] {
        f.move_to(s);
    }
    f.scripts.idle().await;
    assert_eq!(read(&log), "review\ndone in_progress\n");
    assert_eq!(
        f.notices()
            .iter()
            .map(|n| n.text.as_str())
            .collect::<Vec<_>>(),
        vec![
            "In review script ran (In progress → In review)",
            "Done script ran (In progress → Done)"
        ]
    );
    // The status script runs too, before the column's.
    f.update(|p| p.status_script = format!("echo any >> {log}"));
    f.move_to(Status::InReview);
    f.move_to(Status::Todo);
    f.scripts.idle().await;
    assert_eq!(read(&log), "review\ndone in_progress\nany\nreview\nany\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_nothing_without_a_script() {
    let f = project_and_task();
    f.move_to(Status::InProgress);
    f.scripts.idle().await;
    assert_eq!(f.notices(), vec![]);
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_changes_made_at_once_in_the_order_they_were_made() {
    let f = Arc::new(project_and_task());
    let log = format!("{}/log", f.dir);
    f.update(|p| p.status_script = format!("echo \"$IA_OLD_STATUS $IA_NEW_STATUS\" >> {log}"));
    let statuses = Status::ALL;
    // Several movers at once, each with its own sequence.
    let movers: Vec<_> = (0..4)
        .map(|i| {
            let f = f.clone();
            tokio::spawn(async move {
                for n in 0..25 {
                    f.move_to(statuses[(i * 3 + n) % statuses.len()]);
                    tokio::task::yield_now().await;
                }
            })
        })
        .collect();
    for m in movers {
        m.await.unwrap();
    }
    f.scripts.idle().await;
    // Each script starts where the one before it left off, and the last ends where the task is.
    let text = read(&log);
    let mut at = "todo".to_owned();
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    for line in &lines {
        let (old, next) = line.split_once(' ').unwrap();
        assert_eq!(old, at, "out of order:\n{text}");
        at = next.to_owned();
    }
    assert!(lines.len() > 10);
    assert_eq!(at, f.b.get(&f.task.id).status.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn stops_a_script_that_runs_over_with_what_it_started() {
    let b = TestBoard::new();
    let dir = b.temp_dir();
    let script = format!("sleep 600 & echo $! > {dir}/pid; echo started; wait");
    let e = run_script(
        b.git.agent_env(),
        &script,
        &dir,
        &[],
        Duration::from_millis(500),
    )
    .await
    .unwrap_err();
    assert!(e.reason.contains("stopped it"), "{}", e.reason);
    assert!(e.reason.contains("started"), "{}", e.reason);
    let pid: i32 = read(&format!("{dir}/pid")).trim().parse().unwrap();
    // Killed with its group: it ends (as it dies, a moment after the signal), or is gone already.
    // SAFETY: pidfd_open(2) and poll(2) on a descriptor of our own, closed after.
    unsafe {
        let fd = libc::syscall(libc::SYS_pidfd_open, pid, 0) as i32;
        if fd >= 0 {
            let mut p = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ended = libc::poll(&mut p, 1, 20_000);
            libc::close(fd);
            assert_eq!(ended, 1, "sleep {pid} is still running");
        }
    }
}
