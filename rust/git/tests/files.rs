//! apps/server/src/git/worktree/files.test.ts: the ignored files and folders a project brings into each new worktree.
//! Its `checkFileList` case is the projects area's (the settings' checks).

mod common;

use common::*;
use huntaway_git::worktree::files::{Bring, INCLUDE_FILE, bring_in, relink};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

/// Whether anything is at `path`, a broken link too.
fn there(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn is_link(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn read_link(path: &str) -> String {
    std::fs::read_link(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn symlink(target: &str, path: &str) {
    std::os::unix::fs::symlink(target, path).unwrap();
}

struct Fixture {
    b: TestBoard,
    repo: String,
    outside: String,
    project: ProjectRow,
}

/// A repository with ignored files and folders, a folder outside it, and a project on it.
fn fixture(copy_files: &str, link_folders: &str) -> Fixture {
    let b = TestBoard::new();
    let root = b.temp_dir();
    let repo = format!("{root}/repo");
    let outside = format!("{root}/outside");
    write(&format!("{outside}/passwd"), "outside");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "master"]);
    write(
        &format!("{repo}/.gitignore"),
        ".env\nnode_modules/\ncache/\nbuild/\n*.local.json\nleak\nout-dir\nlinked-file\n",
    );
    write(&format!("{repo}/README"), "readme");
    write(&format!("{repo}/config/app.local.json"), "tracked");
    write(
        &format!("{repo}/{INCLUDE_FILE}"),
        "# from the repository\n/config/*.local.json\n",
    );
    git(&repo, &["add", "."]);
    git(&repo, &["add", "-f", "config/app.local.json"]);
    git(&repo, &["commit", "-qm", "init"]);
    // Ignored, untracked: copied or linked.
    write(&format!("{repo}/.env"), "secret");
    write(&format!("{repo}/sub/.env"), "sub secret");
    write(&format!("{repo}/config/dev.local.json"), "dev");
    write(&format!("{repo}/build/out.txt"), "built");
    write(&format!("{repo}/node_modules/pkg/index.js"), "module");
    write(&format!("{repo}/cache/model.bin"), "weights");
    // The tracked file, changed in the repository folder: the worktree keeps its own.
    write(&format!("{repo}/config/app.local.json"), "changed");
    // Untracked but not ignored: never copied.
    write(&format!("{repo}/notes.txt"), "notes");
    // Ignored symlinks leading out of the repository.
    symlink(&format!("{outside}/passwd"), &format!("{repo}/leak"));
    symlink(&outside, &format!("{repo}/out-dir"));
    let project = b.project_on(&repo, "X");
    let project = b.update_project(&project.id, |p| {
        p.copy_files = copy_files.into();
        p.link_folders = link_folders.into();
    });
    Fixture {
        b,
        repo,
        outside,
        project,
    }
}

impl Fixture {
    async fn new_task(&self, title: &str) -> (TaskRow, String) {
        let t = self.b.task(&self.project, title);
        let set = self.b.set_up(&t.id).await.unwrap();
        let wt = set.worktree_path.clone().unwrap();
        (set, wt)
    }

    /// The originals the worktree's links lead to are all still there.
    fn originals_intact(&self) {
        let r = &self.repo;
        assert_eq!(read(&format!("{r}/node_modules/pkg/index.js")), "module");
        assert_eq!(read(&format!("{r}/cache/model.bin")), "weights");
        assert_eq!(read(&format!("{r}/.env")), "secret");
        assert_eq!(read(&format!("{}/passwd", self.outside)), "outside");
    }

    fn bring(&self) -> Bring<'_> {
        Bring {
            repo_path: &self.project.repo_path,
            worktrees_root: &self.project.worktrees_root,
            copy_files: &self.project.copy_files,
            link_folders: &self.project.link_folders,
        }
    }
}

const COPY: &str =
    ".env\n# a comment\nbuild/out.txt\nleak\nnotes.txt\nREADME\nmissing.txt\n../escape\n";
const LINK: &str = "node_modules\n./cache/\nmissing-dir\n.env\nout-dir\nREADME\n/etc\n";

#[tokio::test(flavor = "multi_thread")]
async fn copies_ignored_files_and_links_ignored_folders_before_the_setup_script() {
    // The settings' checks would refuse `../escape` and `/etc`: stored as they are, to see bring_in leave them out.
    let mut f = fixture(COPY, LINK);
    f.project = f.b.update_project(&f.project.id, |p| {
        p.setup_script = "cat .env node_modules/pkg/index.js > seen".into()
    });
    let (t, wt) = f.new_task("Do it").await;
    let repo = f.repo.clone();
    // The setup script sees them.
    assert_eq!(read(&format!("{wt}/seen")), "secretmodule");
    std::fs::remove_file(format!("{wt}/seen")).unwrap();
    // Ignored files matching the patterns, at any depth unless anchored, and from .worktreeinclude.
    assert_eq!(read(&format!("{wt}/.env")), "secret");
    assert_eq!(read(&format!("{wt}/sub/.env")), "sub secret");
    assert_eq!(read(&format!("{wt}/build/out.txt")), "built");
    assert_eq!(read(&format!("{wt}/config/dev.local.json")), "dev");
    // Not tracked files (the branch's own is kept), not untracked ones git doesn't ignore, and nothing from outside.
    assert_eq!(read(&format!("{wt}/config/app.local.json")), "tracked");
    for not in ["notes.txt", "leak", "out-dir", "missing.txt", "missing-dir"] {
        assert!(!there(&format!("{wt}/{not}")), "{not}");
    }
    // The folders are links to the repository's.
    assert_eq!(
        read_link(&format!("{wt}/node_modules")),
        format!("{repo}/node_modules")
    );
    assert_eq!(read_link(&format!("{wt}/cache")), format!("{repo}/cache"));
    assert_eq!(read(&format!("{wt}/cache/model.bin")), "weights");
    // None of it is a change to commit: the links are excluded, since `node_modules/` doesn't ignore a symlink.
    assert_eq!(
        git(&wt, &["status", "--porcelain", "--untracked-files=all"]),
        ""
    );
    assert!(read(&format!("{repo}/.git/info/exclude")).contains("\n/node_modules\n/cache\n"));

    let evs = f.b.notices_of(&t.id);
    let e = evs
        .iter()
        .find(|x| x.text.contains("from the repository"))
        .unwrap();
    assert_eq!(
        (e.level, e.text.as_str()),
        (
            "warning",
            "Copied 4 files and linked 2 folders from the repository (10 left out)"
        )
    );
    let detail: Vec<&str> = e.detail.as_deref().unwrap().split('\n').collect();
    let linked = format!("linked node_modules -> {repo}/node_modules");
    for line in [
        "Read .worktreeinclude",
        "copied .env",
        "copied sub/.env",
        "copied config/dev.local.json",
        &linked,
        "left out: leak: a symbolic link",
        "left out: 1 matching file git doesn't ignore (only ignored files are copied): notes.txt",
        "left out: README: tracked by git, not copied",
        "left out: missing.txt: not in the repository",
        "left out: ../escape: patterns are relative to the repository, without ..",
        "left out: missing-dir: not in the repository",
        "left out: .env: not a folder",
        "left out: out-dir: a symbolic link",
        "left out: README: not a folder",
        "left out: /etc: folders are relative to the repository",
    ] {
        assert!(detail.contains(&line), "{line} in {detail:#?}");
    }
    // Before the setup script ran.
    let at = |text: &str| evs.iter().position(|x| x.text.starts_with(text)).unwrap();
    assert!(at("Copied") < at("Running setup script"));
    // Writing through a link changes the original (that's what linking is for).
    write(&format!("{wt}/node_modules/pkg/new.js"), "new");
    assert_eq!(read(&format!("{repo}/node_modules/pkg/new.js")), "new");
    // A second task adds no second exclude line.
    let (_, second) = f.new_task("Another").await;
    assert!(is_link(&format!("{second}/node_modules")));
    assert_eq!(
        read(&format!("{repo}/.git/info/exclude"))
            .matches("/node_modules\n")
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_worktree_removes_its_links_not_what_they_lead_to() {
    let f = fixture(".env\n", "node_modules\ncache\n");
    let w = &f.b.worktrees;
    // Plain teardown (git's own check, then `git worktree remove`).
    let (t, wt) = f.new_task("Plain").await;
    assert!(is_link(&format!("{wt}/node_modules")));
    w.teardown(&t.id, false, false, false).await.unwrap();
    assert!(!exists(&wt));
    f.originals_intact();
    // Forced teardown.
    let (t, wt) = f.new_task("Forced").await;
    write(&format!("{wt}/uncommitted"), "u");
    w.teardown(&t.id, false, true, true).await.unwrap();
    assert!(!exists(&wt));
    f.originals_intact();
    // Removed by hand when git won't (a locked worktree).
    let (t, wt) = f.new_task("Locked").await;
    git(&f.repo, &["worktree", "lock", &wt]);
    w.teardown(&t.id, false, true, false).await.unwrap();
    assert!(!exists(&wt));
    f.originals_intact();
    // Remove merged worktrees: copied files and links don't count as work that would be lost.
    let (t, wt) = f.new_task("Merged").await;
    write(&format!("{wt}/a"), "a");
    git(&wt, &["add", "a"]);
    git(&wt, &["commit", "-qm", "a"]);
    git(
        &f.repo,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            t.branch.as_deref().unwrap(),
        ],
    );
    f.b.set(&t.id, |t| {
        t.status = huntaway_store::rows::json::Status::Done
    });
    let results = w.remove_merged(&f.project.id).await.unwrap();
    assert_eq!(
        (results[0].removed, results[0].detail.as_str()),
        (true, "merged into master")
    );
    assert!(!exists(&wt));
    f.originals_intact();
    // And when merged on its own.
    let (t, wt) = f.new_task("Merged too").await;
    f.b.set(&t.id, |t| {
        t.status = huntaway_store::rows::json::Status::Done
    });
    assert_eq!(
        w.remove_if_merged(&t.id, false).await.unwrap(),
        huntaway_git::Removal::Removed {
            into: "master".into()
        }
    );
    assert!(!exists(&wt));
    f.originals_intact();
    assert!(!is_link(&format!("{}/node_modules", f.repo)));
}

#[tokio::test(flavor = "multi_thread")]
async fn never_overwrites_or_writes_through_a_symlink_in_the_worktree() {
    let f = fixture(".env\nbuild/\n", "node_modules\n");
    let (_, wt) = f.new_task("Do it").await;
    // Changed in the worktree, and the link replaced by a folder of its own.
    write(&format!("{wt}/.env"), "mine");
    std::fs::remove_file(format!("{wt}/node_modules")).unwrap();
    write(&format!("{wt}/node_modules/own.js"), "own");
    // A symlink in the worktree where a copy would go.
    std::fs::remove_dir_all(format!("{wt}/build")).unwrap();
    symlink(&f.outside, &format!("{wt}/build"));
    let report = bring_in(&f.b.git, &f.bring(), &wt).await.unwrap();
    assert_eq!(read(&format!("{wt}/.env")), "mine");
    assert!(!is_link(&format!("{wt}/node_modules")));
    assert!(!exists(&format!("{}/out.txt", f.outside)));
    assert_eq!((report.copied, report.linked), (vec![], vec![]));
    assert_eq!(
        report.existing,
        vec![".env", "config/dev.local.json", "sub/.env", "node_modules"]
    );
    assert_eq!(
        report.skipped,
        vec!["build/out.txt: build in the worktree isn't a folder"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_branch_that_doesnt_ignore_a_file_doesnt_get_it() {
    let f = fixture(".env\n", "");
    git(&f.repo, &["checkout", "-q", "-b", "old"]);
    write(&format!("{}/.gitignore", f.repo), "node_modules/\n");
    git(&f.repo, &["commit", "-qam", "unignore"]);
    git(&f.repo, &["checkout", "-q", "master"]);
    let t =
        f.b.task_with(&f.project, "Old", |t| t.base_branch = Some("old".into()));
    let wt = f.b.set_up(&t.id).await.unwrap().worktree_path.unwrap();
    assert!(!exists(&format!("{wt}/.env")));
    assert_eq!(git(&wt, &["status", "--porcelain"]), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_with_nothing_to_bring_in_logs_nothing() {
    let f = fixture("", "");
    std::fs::remove_file(format!("{}/{INCLUDE_FILE}", f.repo)).unwrap();
    let (t, _) = f.new_task("Do it").await;
    assert!(
        !f.b.notices(&t.id)
            .iter()
            .any(|n| n.contains("from the repository"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn relinks_folders_after_the_repository_moves() {
    let b = TestBoard::new();
    let root = b.temp_dir();
    let wt = format!("{root}/wt");
    std::fs::create_dir_all(format!("{wt}/a")).unwrap();
    symlink(&format!("{root}/old/models"), &format!("{wt}/models"));
    symlink(&format!("{root}/elsewhere"), &format!("{wt}/a/b"));
    let old = format!("{root}/old");
    let map = |p: &str| {
        (p == old || p.starts_with(&format!("{old}/")))
            .then(|| format!("{root}/new{}", &p[old.len()..]))
    };
    relink(&b.git, &wt, "models\na/b\n", map).await;
    assert_eq!(
        read_link(&format!("{wt}/models")),
        format!("{root}/new/models")
    );
    assert_eq!(read_link(&format!("{wt}/a/b")), format!("{root}/elsewhere"));
}

// HA-52 review: the git checks were of a symlink's own (ignored, untracked) path, while the copy or link led to
// tracked files or the repository's .git.
#[tokio::test(flavor = "multi_thread")]
async fn symlinks_in_the_repository_are_neither_copied_nor_linked() {
    let f = fixture(
        "alias-file\nvia/x.env\n",
        "alias-dir\ngit-alias\nvia/inner\n",
    );
    let r = f.repo.clone();
    write(&format!("{r}/src/app.txt"), "tracked app");
    write(&format!("{r}/src/inner/x.env"), "tracked env");
    write(&format!("{r}/src/x.env"), "tracked env");
    git(&r, &["add", "src"]);
    git(&r, &["commit", "-qm", "src"]);
    for (name, to) in [
        ("alias-file", "src/app.txt"),
        ("alias-dir", "src"),
        ("git-alias", ".git"),
        ("via", "src"),
    ] {
        symlink(&format!("{r}/{to}"), &format!("{r}/{name}"));
    }
    write(
        &format!("{r}/.git/info/exclude"),
        "alias-file\nalias-dir\ngit-alias\nvia\n",
    );
    let (t, wt) = f.new_task("Do it").await;
    for name in ["alias-file", "alias-dir", "git-alias", "via"] {
        assert!(!there(&format!("{wt}/{name}")), "{name}");
    }
    let notices = f.b.notices_of(&t.id);
    let detail: Vec<&str> = notices
        .iter()
        .find_map(|n| n.detail.as_deref().filter(|d| d.contains("left out")))
        .unwrap_or("")
        .split('\n')
        .collect();
    for line in [
        "left out: alias-file: a symbolic link",
        "left out: alias-dir: a symbolic link",
        "left out: git-alias: a symbolic link",
        "left out: via/inner: via is a symbolic link",
    ] {
        assert!(detail.contains(&line), "{line} in {detail:#?}");
    }
    assert_eq!(read(&format!("{r}/src/app.txt")), "tracked app");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktreeinclude_that_is_a_symlink_isnt_read() {
    let f = fixture("", "");
    write(&format!("{}/private", f.outside), "CANARY-SECRET\n");
    std::fs::remove_file(format!("{}/{INCLUDE_FILE}", f.repo)).unwrap();
    symlink(
        &format!("{}/private", f.outside),
        &format!("{}/{INCLUDE_FILE}", f.repo),
    );
    let (t, wt) = f.new_task("Do it").await;
    let evs: String =
        f.b.notices_of(&t.id)
            .iter()
            .map(|n| format!("{}\n{}", n.text, n.detail.as_deref().unwrap_or("")))
            .collect::<Vec<_>>()
            .join("\n");
    assert!(!evs.contains("CANARY"));
    assert!(evs.contains("left out: .worktreeinclude: a symbolic link, not read"));
    // Nor is it copied from the folder it leads to.
    assert!(!exists(&format!("{wt}/config/dev.local.json")));
}
