//! Disk.test.ts' cases, on a data folder and a temp folder of fake repositories and worktrees.

use std::path::Path;
use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;

use super::*;

const AT: &str = "2026-09-01T00:00:00.000Z";

fn write(p: &str, bytes: usize) {
    std::fs::create_dir_all(Path::new(p).parent().unwrap()).unwrap();
    std::fs::write(p, vec![120u8; bytes]).unwrap();
}

/// A linked worktree of `repo` at `dir`, as `git worktree add` leaves it, holding `bytes`.
fn fake_worktree(repo: &str, dir: &str, bytes: usize) {
    let name = Path::new(dir).file_name().unwrap().to_string_lossy();
    let admin = join(repo, &format!(".git/worktrees/{name}"));
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::write(join(&admin, "commondir"), "../..\n").unwrap();
    write(&join(dir, "file"), bytes);
    std::fs::write(join(dir, ".git"), format!("gitdir: {admin}\n")).unwrap();
}

fn temp() -> (tempfile::TempDir, String) {
    let t = tempfile::tempdir().unwrap();
    let p = std::fs::canonicalize(t.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    (t, p)
}

fn disk(root: &str, sql: &str) -> Disk {
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    db.tx(|tx| tx.execute_batch(sql)).unwrap();
    Disk::new(db, DataDir::at(root))
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn sizes_skip_nested_folders_and_count_hard_links_once() {
    let (_t, tmp) = temp();
    let root = format!("{tmp}/r");
    write(&format!("{root}/a"), 10_000);
    write(&format!("{root}/sub/b"), 10_000);
    write(&format!("{root}/skipme/c"), 50_000);
    std::fs::hard_link(format!("{root}/a"), format!("{root}/sub/a-link")).unwrap();
    let all = dir_size(&root, &[]).unwrap();
    let part = dir_size(&root, &[format!("{root}/skipme")]).unwrap();
    assert_eq!(all.files, 3);
    assert_eq!(part.files, 2);
    assert!(part.bytes >= 20_000. && part.bytes < all.bytes);
    assert_eq!(dir_size(&format!("{root}/missing"), &[]), None);
}

#[tokio::test]
async fn reports_repositories_worktrees_and_stray_folders() {
    let (_t, tmp) = temp();
    let (_d, data_root) = temp();
    let data = DataDir::at(&data_root);
    let repo = format!("{tmp}/repo");
    write(&format!("{repo}/src/main.rs"), 8_000);
    write(&format!("{repo}/.git/objects/pack"), 40_000);
    let project_dir = s(&data.project_dir("p1"));
    let wts = format!("{project_dir}/worktrees");
    let d = disk(
        &data_root,
        &format!(
            "INSERT INTO profiles (id, name, created_at) VALUES ('me', 'me', '{AT}');
             INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
               VALUES ('p1', 'me', 'Proj', 'PRJ', '{repo}', '{project_dir}/scratch', '{wts}', '{AT}');
             INSERT INTO tasks (id, profile_id, project_id, kind, number, title, status, worktree_path, last_activity_at, created_at, updated_at)
               VALUES ('t1', 'me', 'p1', 'task', 1, 'One', 'done', '{wts}/1-one', '{AT}', '{AT}', '{AT}'),
                      ('t2', 'me', 'p1', 'task', 2, 'Gone', 'todo', '{wts}/2-gone', '{AT}', '{AT}', '{AT}'),
                      ('t3', 'me', NULL, 'task', 3, 'Chat', 'todo', NULL, '{AT}', '{AT}', '{AT}');
             INSERT INTO runs (id, task_id, kind, status, created_at) VALUES ('r1', 't1', 'prompt', 'exited', '{AT}'),
               ('r2', 't1', 'prompt', 'exited', '{AT}'), ('r3', 't3', 'prompt', 'exited', '{AT}'), ('r4', 't2', 'prompt', 'exited', '{AT}');"
        ),
    );
    write(&format!("{wts}/1-one/big"), 100_000);
    fake_worktree(&repo, &format!("{wts}/old"), 20_000);
    // Not a worktree, so not the project's to clear up.
    write(&format!("{wts}/notes/todo"), 1_000);
    write(&format!("{project_dir}/scratch/notes"), 4_000);
    write(&format!("{}/out.jsonl", s(&data.run_dir("r1"))), 30_000);
    write(&format!("{}/out.jsonl", s(&data.run_dir("r2"))), 1_000);
    write(&format!("{}/err.log", s(&data.run_dir("r2"))), 1_000);
    write(&format!("{}/out.jsonl", s(&data.run_dir("r3"))), 5_000);
    let r = d.report("me").await.unwrap();
    assert_eq!(r.projects.len(), 1);
    let p = &r.projects[0];
    assert_eq!(p.repo.as_ref().unwrap().files, 3);
    // The pack, and the stray worktree's commondir.
    assert_eq!(p.git.as_ref().unwrap().files, 2);
    assert!(p.git.as_ref().unwrap().bytes >= 40_000.);
    let wt: Vec<(Option<&str>, i64)> = p
        .worktrees
        .iter()
        .map(|w| (w.task_id.as_deref(), w.size.files))
        .collect();
    assert_eq!(wt, [(Some("t1"), 1), (None, 2)]);
    assert!(p.worktrees[0].size.bytes >= 100_000.);
    assert_eq!(p.other.files, 1);
    // r4's folder is gone.
    assert_eq!(p.runs.files, 3);
    assert!(p.runs.bytes >= 32_000.);
    assert_eq!(r.runs.files, 1);
    assert_eq!(r.runs_kept_days, RUNS_KEPT_DAYS);
    assert!(r.filesystem.is_some_and(|f| f.total > 0.));
    assert!(matches!(
        d.report("nobody").await,
        Err(Fail::Error(RpcError::NotFound { .. }))
    ));
}

#[tokio::test]
async fn a_shared_worktrees_folder_counts_only_the_repositorys_worktrees_no_task_has_as_stray() {
    let (_t, tmp) = temp();
    let (_d, data_root) = temp();
    let shared = format!("{tmp}/code");
    let (a, b) = (format!("{shared}/a"), format!("{shared}/b"));
    write(&format!("{a}/.git/HEAD"), 10);
    write(&format!("{b}/.git/HEAD"), 10);
    fake_worktree(&a, &format!("{shared}/a-1"), 1_000);
    fake_worktree(&b, &format!("{shared}/b-1"), 1_000);
    fake_worktree(&a, &format!("{shared}/a-old"), 1_000);
    let d = disk(
        &data_root,
        &format!(
            "INSERT INTO profiles (id, name, created_at) VALUES ('me', 'me', '{AT}'), ('work', 'work', '{AT}');
             INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
               VALUES ('pa', 'me', 'A', 'A', '{a}', '/nonexistent/a', '{shared}', '{AT}'), ('pb', 'work', 'B', 'B', '{b}', '/nonexistent/b', '{shared}', '{AT}');
             INSERT INTO tasks (id, profile_id, project_id, kind, number, title, status, worktree_path, last_activity_at, created_at, updated_at)
               VALUES ('ta', 'me', 'pa', 'task', 1, 'A one', 'in_progress', '{shared}/a-1', '{AT}', '{AT}', '{AT}'),
                      ('tb', 'work', 'pb', 'task', 1, 'B one', 'in_progress', '{shared}/b-1', '{AT}', '{AT}', '{AT}');"
        ),
    );
    let r = d.report("me").await.unwrap();
    let mut wts: Vec<(Option<String>, String)> = r.projects[0]
        .worktrees
        .iter()
        .map(|w| (w.task_id.clone(), w.path.clone()))
        .collect();
    wts.sort_by_key(|w| w.0.clone().unwrap_or_else(|| "null".into()));
    assert_eq!(
        wts,
        [
            (None, format!("{shared}/a-old")),
            (Some("ta".into()), format!("{shared}/a-1")),
        ]
    );
}

#[test]
fn paths_are_normalised_as_node_does() {
    assert_eq!(normalize("/a//b/./c/"), "/a/b/c/");
    assert_eq!(normalize("/a/../../b"), "/b");
    assert_eq!(normalize("a/../.."), "..");
    assert_eq!(normalize(""), ".");
    assert_eq!(clean("/a/b/"), "/a/b");
    assert_eq!(clean("/"), "/");
    assert_eq!(join("/a", "../b"), "/b");
    assert!(within("/a/b/c", "/a/b/"));
    assert!(within("/a/b", "/a/b"));
    assert!(!within("/a/bc", "/a/b"));
    assert!(within("/x", "/"));
    assert_eq!(
        nested(
            "/r",
            &[
                "/r/b".into(),
                "/r/a/".into(),
                "/r".into(),
                "/s".into(),
                "/r/a".into()
            ]
        ),
        ["/r/a", "/r/b"]
    );
}

#[test]
fn reads_df_as_number_does() {
    let out = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/root   1000  400  600  40% /\n";
    let f = parse_df(0, out).unwrap();
    assert_eq!((f.total, f.free), (1_024_000., 614_400.));
    assert_eq!(parse_df(1, out), None);
    assert_eq!(parse_df(0, "nothing"), None);
}
