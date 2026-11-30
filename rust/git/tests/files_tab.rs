//! The cases of apps/server/src/git/FilesTab.test.ts (HE-79, the Code tab's reads), on real repositories in temp
//! folders with git with none of the machine's configuration. The parsing cases are `files_tab`'s own tests.

mod common;

use std::os::unix::fs::symlink;

use common::{TestBoard, git, write};
use huntaway_git::changes::ChangesError;
use huntaway_git::files_tab::{FilesTab, MAX_FILE};

/// Why a call failed: `Invalid`'s field and reason.
fn fails<T: std::fmt::Debug>(r: Result<T, ChangesError>) -> String {
    match r {
        Ok(v) => panic!("it succeeded: {v:?}"),
        Err(ChangesError::Invalid { field, reason }) => format!("{field}: {reason}"),
        Err(e) => e.to_string(),
    }
}

fn new_repo(dir: &str) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "master"]);
    git(dir, &["config", "user.name", "t"]);
    git(dir, &["config", "user.email", "t@t"]);
}

fn task_in(b: &TestBoard, repo: &str, use_worktree: bool) -> String {
    let project = b.project_on(repo, "X");
    b.task_with(&project, "Do it", |t| t.use_worktree = use_worktree)
        .id
}

const SOURCE: &str = "import { helper } from './util'\n\nexport function parse(text: string) {\n  return helper(text)\n}\n";
const UTIL: &str = "export const helper = (s: string) => s.trim()\n// helper is used by parse\n";

/// A task with a worktree of a repository with `src/parse.ts`, `src/util.ts`, an ignored `dist/` and `README.md`.
async fn task_repo(b: &TestBoard) -> (String, String) {
    let repo = format!("{}/repo", b.temp_dir());
    write(&format!("{repo}/src/parse.ts"), SOURCE);
    write(&format!("{repo}/src/util.ts"), UTIL);
    write(&format!("{repo}/README.md"), "# x\n");
    write(&format!("{repo}/.gitignore"), "dist/\n");
    new_repo(&repo);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let id = task_in(b, &repo, true);
    let task = b.set_up(&id).await.unwrap();
    (id, task.worktree_path.unwrap())
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

#[tokio::test]
async fn lists_the_working_trees_files_untracked_ones_but_not_ignored_or_deleted_ones() {
    let b = TestBoard::new();
    let c = FilesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;
    write(&format!("{wt}/src/new.ts"), "export const x = 1\n");
    write(&format!("{wt}/dist/out.js"), "built\n");
    std::fs::remove_file(format!("{wt}/README.md")).unwrap();
    assert_eq!(
        json(&c.files(&id, false, &[]).await.unwrap()),
        r#"{"available":true,"folder":null,"files":[".gitignore","src/new.ts","src/parse.ts","src/util.ts"],"truncated":false}"#
    );
}

#[tokio::test]
async fn lists_what_git_ignores_when_asked_an_ignored_folders_contents_once_its_opened() {
    let b = TestBoard::new();
    let c = FilesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;
    write(&format!("{wt}/.gitignore"), "dist/\n.env\nout\n");
    write(&format!("{wt}/.env"), "SECRET=1\n");
    write(&format!("{wt}/dist/out.js"), "built\n");
    write(&format!("{wt}/dist/sub/deep.js"), "deep\n");
    write(&format!("{wt}/dist/.git/config"), "not shown\n");
    let outside = b.temp_dir();
    write(&format!("{outside}/secret.txt"), "secret\n");
    symlink(&outside, format!("{wt}/out")).unwrap();
    let ignored = |open: &[&str]| {
        let open: Vec<String> = open.iter().map(|s| (*s).to_owned()).collect();
        let c = &c;
        let id = id.clone();
        async move { c.files(&id, true, &open).await.unwrap() }
    };
    let closed = ignored(&[]).await;
    assert_eq!(
        closed.files,
        [".gitignore", "README.md", "src/parse.ts", "src/util.ts"]
    );
    assert_eq!(closed.ignored.unwrap(), [".env", "dist/", "out"]);
    // Open: its files and folders, one level; a folder git doesn't ignore, or a link out, adds nothing.
    assert_eq!(
        ignored(&["dist", "src", "out", "../x"])
            .await
            .ignored
            .unwrap(),
        [".env", "dist/", "dist/out.js", "dist/sub/", "out"]
    );
    assert_eq!(
        ignored(&["dist", "dist/sub"]).await.ignored.unwrap(),
        [
            ".env",
            "dist/",
            "dist/out.js",
            "dist/sub/",
            "dist/sub/deep.js",
            "out"
        ]
    );
    // Not asked: as before.
    assert!(c.files(&id, false, &[]).await.unwrap().ignored.is_none());
}

#[tokio::test]
async fn reads_a_file_but_nothing_outside_the_working_tree_in_git_or_through_a_link_out() {
    let b = TestBoard::new();
    let c = FilesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;
    assert_eq!(
        json(&c.read(&id, "src/util.ts").await.unwrap()),
        json(&serde_json::json!({ "path": "src/util.ts", "size": UTIL.len(), "text": UTIL }))
    );
    // Binary, too large, not UTF-8.
    std::fs::write(format!("{wt}/bin.dat"), [1, 2, 0, 3]).unwrap();
    assert_eq!(
        json(&c.read(&id, "bin.dat").await.unwrap()),
        r#"{"path":"bin.dat","size":4,"binary":true}"#
    );
    write(&format!("{wt}/big.txt"), &"x".repeat(MAX_FILE as usize + 1));
    assert_eq!(
        json(&c.read(&id, "big.txt").await.unwrap()),
        format!(
            r#"{{"path":"big.txt","size":{},"too_large":true}}"#,
            MAX_FILE + 1
        )
    );
    std::fs::write(format!("{wt}/latin1.txt"), [0x63, 0x61, 0x66, 0xe9]).unwrap();
    let latin = c.read(&id, "latin1.txt").await.unwrap();
    assert_eq!(
        (latin.text.as_deref(), latin.not_utf8),
        (Some("caf\u{fffd}"), Some(true))
    );
    // A link in the repository is followed; one out of it isn't.
    let outside = format!("{}/secret.txt", b.temp_dir());
    write(&outside, "secret\n");
    symlink(&outside, format!("{wt}/out.txt")).unwrap();
    symlink("src/util.ts", format!("{wt}/in.ts")).unwrap();
    assert_eq!(
        c.read(&id, "in.ts").await.unwrap().text.as_deref(),
        Some(UTIL)
    );
    assert_eq!(
        fails(c.read(&id, "out.txt").await),
        "path: out.txt is a link out of the repository"
    );
    // Nor through a link into the repository's own .git (its config may hold a remote's token).
    git(
        &wt,
        &[
            "config",
            "remote.origin.url",
            "https://token@example.com/x.git",
        ],
    );
    let git_dir = git(
        &wt,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    symlink(format!("{git_dir}/config"), format!("{wt}/cfg")).unwrap();
    assert!(fails(c.read(&id, "cfg").await).starts_with("path: cfg is a link out of the "));
    for bad in [
        "../x",
        "/etc/passwd",
        "",
        ".git/config",
        "src/.git/x",
        ".GIT/config",
        "src/.Git/x",
    ] {
        assert!(
            fails(c.read(&id, bad).await).starts_with("path: not a "),
            "{bad}"
        );
    }
    assert_eq!(fails(c.read(&id, "src").await), "path: src isn't a file");
    assert_eq!(
        fails(c.read(&id, "nope.ts").await),
        "path: no such file: nope.ts"
    );
}

#[tokio::test]
async fn finds_where_a_symbol_is_defined_and_used_untracked_files_too() {
    let b = TestBoard::new();
    let c = FilesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;
    write(
        &format!("{wt}/src/more.ts"),
        "helper('x')\nconst helpers = 1\n",
    );
    let found = c.symbol(&id, "helper", Some("src/parse.ts")).await.unwrap();
    assert_eq!(
        found
            .hits
            .iter()
            .map(|h| (h.path.as_str(), h.line, h.column, h.definition))
            .collect::<Vec<_>>(),
        [
            ("src/util.ts", 1, 13, true),
            ("src/parse.ts", 1, 9, false),
            ("src/parse.ts", 4, 9, false),
            ("src/more.ts", 1, 0, false),
            ("src/util.ts", 2, 3, false),
        ]
    );
    assert!(!found.truncated);
    assert!(
        c.symbol(&id, "nowhere", None)
            .await
            .unwrap()
            .hits
            .is_empty()
    );
    // Not as the user's settings would have it: `submodule.recurse` refuses `--untracked`, `grep.column` adds a field.
    git(&wt, &["config", "submodule.recurse", "true"]);
    git(&wt, &["config", "grep.column", "true"]);
    let configured = c.symbol(&id, "helper", Some("src/parse.ts")).await.unwrap();
    assert_eq!(configured, found);
    git(&wt, &["config", "--unset", "submodule.recurse"]);
    git(&wt, &["config", "--unset", "grep.column"]);
    let long = "x".repeat(201);
    for bad in ["-e", "a b", "1x", long.as_str()] {
        assert!(
            fails(c.symbol(&id, bad, None).await).starts_with("name: not a symbol's name"),
            "{bad}"
        );
    }
    // A keyword in some language is a name in another (`Option.match`, a field `type`): looked up all the same.
    write(
        &format!("{wt}/src/opt.ts"),
        "export const match = 1\nOption.match(x)\n",
    );
    assert_eq!(
        c.symbol(&id, "match", None)
            .await
            .unwrap()
            .hits
            .iter()
            .map(|h| (h.line, h.definition))
            .collect::<Vec<_>>(),
        [(1, true), (2, false)]
    );
}

#[tokio::test]
async fn in_a_folder_inside_a_bigger_repository_only_the_folders_files() {
    let b = TestBoard::new();
    let c = FilesTab::new(b.base.clone());
    let home = format!("{}/home", b.temp_dir());
    write(&format!("{home}/.bashrc"), "helper=1\n");
    write(&format!("{home}/proj/a.sh"), "helper() { :; }\n");
    new_repo(&home);
    git(&home, &["add", "."]);
    git(&home, &["commit", "-qm", "dotfiles"]);
    let id = task_in(&b, &format!("{home}/proj"), false);
    assert_eq!(
        json(&c.files(&id, false, &[]).await.unwrap()),
        r#"{"available":true,"folder":"proj/","files":["proj/a.sh"],"truncated":false}"#
    );
    assert_eq!(
        c.read(&id, "proj/a.sh").await.unwrap().text.as_deref(),
        Some("helper() { :; }\n")
    );
    assert_eq!(
        fails(c.read(&id, ".bashrc").await),
        "path: .bashrc isn't in the project's folder (proj/)"
    );
    // Nor through a link: out of the folder, or into .git.
    symlink("../.bashrc", format!("{home}/proj/rc")).unwrap();
    symlink("../.git", format!("{home}/proj/g")).unwrap();
    assert_eq!(
        fails(c.read(&id, "proj/rc").await),
        "path: proj/rc is a link out of the project's files"
    );
    assert_eq!(
        fails(c.read(&id, "proj/g/config").await),
        "path: proj/g/config is a link out of the project's files"
    );
    assert_eq!(
        c.symbol(&id, "helper", None)
            .await
            .unwrap()
            .hits
            .iter()
            .map(|h| h.path.as_str())
            .collect::<Vec<_>>(),
        ["proj/a.sh"]
    );
}

#[tokio::test]
async fn leaves_out_a_submodule_and_an_untracked_repository_of_its_own_which_arent_files() {
    let b = TestBoard::new();
    let c = FilesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;
    let lib = format!("{}/lib", b.temp_dir());
    write(&format!("{lib}/lib.ts"), "export const x = 1\n");
    new_repo(&lib);
    git(&lib, &["add", "."]);
    git(&lib, &["commit", "-qm", "lib"]);
    git(
        &wt,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &lib,
            "lib",
        ],
    );
    let nested = format!("{wt}/nested");
    write(&format!("{nested}/n.ts"), "n\n");
    new_repo(&nested);
    assert_eq!(
        c.files(&id, false, &[]).await.unwrap().files,
        [
            ".gitignore",
            ".gitmodules",
            "README.md",
            "src/parse.ts",
            "src/util.ts"
        ]
    );
}

#[tokio::test]
async fn a_folder_that_isnt_a_repository() {
    let b = TestBoard::new();
    let c = FilesTab::new(b.base.clone());
    let dir = format!("{}/plain", b.temp_dir());
    write(&format!("{dir}/a.txt"), "a\n");
    let id = task_in(&b, &dir, false);
    assert_eq!(
        json(&c.files(&id, false, &[]).await.unwrap()),
        r#"{"available":false,"reason":"not a git repository","files":[],"truncated":false}"#
    );
    assert_eq!(
        fails(c.read(&id, "a.txt").await),
        "repository: not a git repository"
    );
}
